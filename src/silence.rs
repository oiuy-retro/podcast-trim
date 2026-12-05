//! Detect long silences in the original audio and fold them into the cut list.
//!
//! The AI is asked to mark post-ad silences and start/end dead air, but
//! transcript gaps are imprecise. A deterministic ffmpeg `silencedetect` pass
//! on the real file is the source of truth:
//!
//! - A silence that touches or immediately follows an ad cut is merged into
//!   that cut, leaving a short pad before the next speech.
//! - Dead air at the very start or end is trimmed, again leaving a short pad,
//!   and is not treated as an ad (so it does not get a skip beep on its own).
//! - Ordinary mid-conversation pauses are left alone.

use crate::cutlist::Cut;
use crate::pipeline::Env;
use std::path::Path;

/// ffmpeg `silencedetect` noise threshold.
pub const NOISE: &str = "-50dB";
/// Shortest silence, in seconds, that is considered dead air.
pub const MIN_DURATION: f64 = 1.5;
/// Room tone left at a content edge after a silence trim, in seconds.
pub const PAD: f64 = 0.3;
/// A silence may start this many seconds after a cut end (or end this many
/// seconds before a cut start) and still be merged into that cut.
pub const FOLLOW_TOL: f64 = 0.5;

/// A stretch of silence in the original file, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Silence {
    pub start: f64,
    pub end: f64,
}

impl Silence {
    pub fn duration(self) -> f64 {
        self.end - self.start
    }
}

/// ffmpeg args: decode to mono and print silence starts/ends on stderr.
pub fn detect_args(input: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-af".into(),
        format!("aformat=channel_layouts=mono,silencedetect=noise={NOISE}:d={MIN_DURATION}"),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]
}

/// Parse ffmpeg `silencedetect` log lines. A start with no end is taken to
/// run through `duration` (silence to the end of the file).
pub fn parse_log(log: &str, duration: f64) -> Vec<Silence> {
    let mut out = Vec::new();
    let mut start: Option<f64> = None;
    for raw in log.lines() {
        let line = raw.trim();
        if let Some(rest) = find_label(line, "silence_start:") {
            if let Some(open) = start.take() {
                // Two starts in a row: close the first at this start.
                push_silence(&mut out, open, rest.max(open));
            }
            start = Some(rest.max(0.0));
        } else if let Some(end) = find_label(line, "silence_end:") {
            if let Some(open) = start.take() {
                push_silence(&mut out, open, end);
            }
        }
    }
    if let Some(open) = start {
        push_silence(&mut out, open, duration.max(open));
    }
    merge_silences(out)
}

fn find_label(line: &str, label: &str) -> Option<f64> {
    let i = line.find(label)?;
    let rest = line[i + label.len()..].trim_start();
    let token = rest
        .split(|c: char| c.is_whitespace() || c == '|')
        .next()
        .unwrap_or("");
    token.parse::<f64>().ok().filter(|x| x.is_finite())
}

fn push_silence(out: &mut Vec<Silence>, start: f64, end: f64) {
    if end - start >= MIN_DURATION - 1e-6 {
        out.push(Silence {
            start: start.max(0.0),
            end,
        });
    }
}

fn merge_silences(mut v: Vec<Silence>) -> Vec<Silence> {
    v.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
    let mut out: Vec<Silence> = Vec::new();
    for s in v {
        if let Some(last) = out.last_mut() {
            if s.start <= last.end + 0.05 {
                last.end = last.end.max(s.end);
                continue;
            }
        }
        out.push(s);
    }
    out
}

/// Run silencedetect on `file` and parse the log.
pub fn detect(
    env: &dyn Env,
    ffmpeg: &str,
    file: &Path,
    duration: f64,
) -> Result<Vec<Silence>, String> {
    let mut log = String::new();
    env.run_watch(ffmpeg, &detect_args(file), &mut |l| {
        log.push_str(l);
        log.push('\n');
    })?;
    Ok(parse_log(&log, duration))
}

/// Fold detected silences into validated ad cuts. `ads` are the ranges the
/// AI (or the user) already accepted. Mid-file pauses that do not touch a
/// cut are ignored. The result is sorted and has overlapping ranges merged;
/// a merged range is an ad if any part of it was an ad.
pub fn extend_cuts(ads: &[Cut], silences: &[Silence], duration: f64) -> Vec<Cut> {
    let duration = duration.max(0.0);
    let mut cuts: Vec<Cut> = ads
        .iter()
        .map(|c| {
            let mut out = *c;
            out.start = c.start.max(0.0).min(duration);
            out.end = c.end.max(0.0).min(duration);
            out
        })
        .filter(|c| c.end - c.start > 0.05)
        .collect();

    for s in silences {
        if s.end - s.start < MIN_DURATION - 1e-6 {
            continue;
        }
        for c in &mut cuts {
            if !c.is_ad {
                continue;
            }
            if !touches(*c, *s) {
                continue;
            }
            grow_ad(c, *s, duration);
        }
    }

    if let Some(s) = leading(silences, duration) {
        if !covers_start(&cuts) {
            let end = (s.end - PAD).clamp(0.0, duration);
            if end > 0.05 {
                cuts.push(Cut::dead_air(0.0, end));
            }
        }
    }
    if let Some(s) = trailing(silences, duration) {
        if !covers_end(&cuts, duration) {
            let start = (s.start + PAD).clamp(0.0, duration);
            if duration - start > 0.05 {
                cuts.push(Cut::dead_air(start, duration));
            }
        }
    }

    merge_cuts(cuts, duration)
}

fn touches(ad: Cut, s: Silence) -> bool {
    s.end >= ad.start - FOLLOW_TOL && s.start <= ad.end + FOLLOW_TOL
}

fn grow_ad(ad: &mut Cut, s: Silence, duration: f64) {
    if s.start < ad.start {
        let new_start = if s.start <= 0.05 {
            0.0
        } else {
            (s.start + PAD).min(ad.start)
        };
        if new_start < ad.start {
            ad.start = new_start;
        }
    }
    if s.end > ad.end {
        let new_end = if s.end >= duration - 0.05 {
            duration
        } else {
            (s.end - PAD).max(ad.end)
        };
        if new_end > ad.end {
            ad.end = new_end;
        }
    }
}

fn leading(silences: &[Silence], _duration: f64) -> Option<Silence> {
    silences.iter().copied().find(|s| s.start <= 0.05)
}

fn trailing(silences: &[Silence], duration: f64) -> Option<Silence> {
    silences.iter().copied().find(|s| s.end >= duration - 0.05)
}

fn covers_start(cuts: &[Cut]) -> bool {
    cuts.iter().any(|c| c.start <= 0.05)
}

fn covers_end(cuts: &[Cut], duration: f64) -> bool {
    cuts.iter().any(|c| c.end >= duration - 0.05)
}

fn merge_cuts(mut cuts: Vec<Cut>, duration: f64) -> Vec<Cut> {
    cuts.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
    let mut out: Vec<Cut> = Vec::new();
    for mut c in cuts {
        c.start = c.start.max(0.0);
        c.end = c.end.min(duration);
        if c.end - c.start <= 0.05 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            if c.start <= last.end + 0.05 {
                last.end = last.end.max(c.end);
                last.is_ad = last.is_ad || c.is_ad;
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// True when at least one cut changed compared to `ads` (times or added ranges).
pub fn changed(ads: &[Cut], out: &[Cut]) -> bool {
    if ads.len() != out.len() {
        return true;
    }
    ads.iter()
        .zip(out)
        .any(|(a, b)| (a.start - b.start).abs() > 0.001 || (a.end - b.end).abs() > 0.001)
}

/// Detect silences on `file` and fold them into `ads`. On a tool error the
/// original ads are returned with `Err`, so Check cuts can still offer them.
pub fn refine(
    env: &dyn Env,
    ffmpeg: &str,
    file: &Path,
    duration: f64,
    ads: Vec<Cut>,
) -> Result<Vec<Cut>, String> {
    let silences = detect(env, ffmpeg, file, duration)?;
    Ok(extend_cuts(&ads, &silences, duration))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(start: f64, end: f64) -> Silence {
        Silence { start, end }
    }

    #[test]
    fn parse_silencedetect_log() {
        let log = "\
[silencedetect @ 0x1] silence_start: 0.000000
[silencedetect @ 0x1] silence_end: 3.200000 | silence_duration: 3.200000
[silencedetect @ 0x1] silence_start: 20.05
[silencedetect @ 0x1] silence_end: 23.0 | silence_duration: 2.95
[silencedetect @ 0x1] silence_start: 55.0
";
        let v = parse_log(log, 60.0);
        assert_eq!(v, vec![s(0.0, 3.2), s(20.05, 23.0), s(55.0, 60.0)]);
        // Adjacent reports are merged.
        let merged = parse_log(
            "silence_start: 1.0\nsilence_end: 3.0\nsilence_start: 3.02\nsilence_end: 5.5\n",
            10.0,
        );
        assert_eq!(merged, vec![s(1.0, 5.5)]);
        // Too short is dropped.
        assert!(parse_log("silence_start: 1.0\nsilence_end: 2.0\n", 10.0).is_empty());
        assert!(parse_log("", 10.0).is_empty());
        // Scientific notation and a negative start.
        let sci = parse_log("silence_start: -0.05\nsilence_end: 2.0e+00\n", 10.0);
        assert_eq!(sci, vec![s(0.0, 2.0)]);
    }

    #[test]
    fn extend_merges_silence_after_an_ad_and_leaves_a_pad() {
        let ads = [Cut::ad(10.0, 20.0)];
        let silences = [s(20.1, 24.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(10.0, 23.7)]);
    }

    #[test]
    fn extend_merges_silence_that_touches_before_an_ad() {
        let ads = [Cut::ad(10.0, 20.0)];
        let silences = [s(7.0, 10.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(7.3, 20.0)]);
    }

    #[test]
    fn leading_and_trailing_dead_air_are_trimmed_with_a_pad_and_are_not_ads() {
        let out = extend_cuts(&[], &[s(0.0, 4.0), s(55.0, 60.0)], 60.0);
        assert_eq!(
            out,
            vec![Cut::dead_air(0.0, 3.7), Cut::dead_air(55.3, 60.0)]
        );
        assert!(!out[0].is_ad && !out[1].is_ad);
    }

    #[test]
    fn mid_conversation_pauses_are_left_alone() {
        let ads = [Cut::ad(10.0, 20.0)];
        let silences = [s(30.0, 34.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(10.0, 20.0)]);
    }

    #[test]
    fn silence_just_beyond_the_follow_tolerance_is_not_merged() {
        let ads = [Cut::ad(10.0, 20.0)];
        // Starts 0.6 s after the cut; FOLLOW_TOL is 0.5.
        let silences = [s(20.6, 24.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(10.0, 20.0)]);
    }

    #[test]
    fn leading_silence_merged_into_a_starting_ad_stays_an_ad_and_has_no_start_pad() {
        let ads = [Cut::ad(5.0, 20.0)];
        let silences = [s(0.0, 5.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(0.0, 20.0)]);
        assert!(out[0].is_ad);
    }

    #[test]
    fn trailing_silence_merged_into_an_ending_ad_runs_to_the_end() {
        let ads = [Cut::ad(50.0, 56.0)];
        let silences = [s(56.0, 60.0)];
        let out = extend_cuts(&ads, &silences, 60.0);
        assert_eq!(out, vec![Cut::ad(50.0, 60.0)]);
    }

    #[test]
    fn a_grown_ad_is_not_shrunk_when_the_pad_would_eat_it() {
        // 1.6 s of silence after the ad: end-PAD is 21.3, which is still past 20.
        let ads = [Cut::ad(10.0, 20.0)];
        let out = extend_cuts(&ads, &[s(20.0, 21.6)], 60.0);
        assert_eq!(out, vec![Cut::ad(10.0, 21.3)]);
        // Already ends past the padded silence end: keep the current end.
        let ads = [Cut::ad(10.0, 21.4)];
        let out = extend_cuts(&ads, &[s(20.0, 21.6)], 60.0);
        assert_eq!(out, vec![Cut::ad(10.0, 21.4)]);
    }

    #[test]
    fn leading_dead_air_next_to_an_ad_merges_into_one_ad_cut() {
        let ads = [Cut::ad(4.0, 20.0)];
        let out = extend_cuts(&ads, &[s(0.0, 4.0), s(20.0, 23.0)], 60.0);
        assert_eq!(out, vec![Cut::ad(0.0, 22.7)]);
    }

    #[test]
    fn detect_args_use_the_chosen_defaults() {
        let a = detect_args(Path::new("in file.mp3"));
        assert_eq!(a[2], "-i");
        assert_eq!(a[3], "in file.mp3");
        assert_eq!(a[4], "-af");
        assert!(a[5].contains("noise=-50dB"));
        assert!(a[5].contains("d=1.5"));
        assert!(a[5].starts_with("aformat=channel_layouts=mono,silencedetect="));
        assert_eq!(a[a.len() - 2], "null");
        assert_eq!(a.last().unwrap(), "-");
    }
}
