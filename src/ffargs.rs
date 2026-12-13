//! Builds argument arrays for ffmpeg, ffprobe and whisper.cpp.
//! Arguments are passed straight to the process (no shell), and the only
//! values that come from the AI reply are validated numbers.

use crate::cutlist::{keep_segments, Cut};
use std::path::Path;

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn num(x: f64) -> String {
    format!("{x:.3}")
}

/// One skip-notification beep, in seconds: two 100 ms tones.
pub const SKIP_BEEP_SECS: f64 = 0.2;

/// SponsorBlock plays its skip sound at `video.volume * 0.1`. The same
/// linear gain is applied here so the beep stays quiet against the programme.
pub const SKIP_BEEP_GAIN: f64 = 0.1;

/// Measured from SponsorBlock's `public/icons/beep.oga` (decoded 24 kHz PCM).
/// Two phase-0 sines, 100 ms each, with a shared linear decay from 0.8014
/// to 0.29955: 1027.47 Hz then 685.76 Hz (a descending fifth). The Vorbis
/// file decodes to 202.667 ms; the last 2.667 ms is codec padding and is
/// not synthesised. The original file is not shipped.
const BEEP_F1: f64 = 1027.47;
const BEEP_F2: f64 = 685.76;
const BEEP_AMP0: f64 = 0.8014;
const BEEP_AMP1: f64 = 0.29955;
const BEEP_TONE: f64 = 0.1;

/// How many skip beeps a cut list produces: one at each join in the output
/// whose removed interval overlaps an ad cut. Same 50 ms sliver rule as
/// [`keep_segments`]. Dead-air-only trims do not get a beep. No cuts means
/// no beeps.
fn removed_is_ad(cuts: &[Cut], start: f64, end: f64) -> bool {
    cuts.iter()
        .any(|c| c.is_ad && c.start < end && c.end > start)
}

pub fn skip_beep_count(cuts: &[Cut], duration: f64) -> usize {
    let keep = keep_segments(cuts, duration);
    if keep.is_empty() {
        return 0;
    }
    let mut n = 0;
    if keep[0].start > 0.05 && removed_is_ad(cuts, 0.0, keep[0].start) {
        n += 1;
    }
    for w in keep.windows(2) {
        if removed_is_ad(cuts, w[0].end, w[1].start) {
            n += 1;
        }
    }
    let last = keep.last().map(|k| k.end).unwrap_or(duration);
    if duration - last > 0.05 && removed_is_ad(cuts, last, duration) {
        n += 1;
    }
    n
}

/// Length of the trimmed file, including skip beeps when they are on.
pub fn output_duration(cuts: &[Cut], duration: f64, beep: bool) -> f64 {
    let kept: f64 = keep_segments(cuts, duration)
        .iter()
        .map(|k| k.end - k.start)
        .sum();
    if beep {
        kept + skip_beep_count(cuts, duration) as f64 * SKIP_BEEP_SECS
    } else {
        kept
    }
}

/// An aevalsrc graph that synthesises one skip beep, already at 48 kHz and
/// the output channel layout, at SponsorBlock's playback level.
fn skip_beep_src(mono: bool) -> String {
    let layout = if mono { "mono" } else { "stereo" };
    // amp(t) = AMP0 + (AMP1-AMP0)*t/0.1 over each 100 ms tone, phase 0.
    let expr = format!(
        "if(lt(t,{tone}),({a0}+({a1}-{a0})*t/{tone})*sin(2*PI*{f1}*t),({a0}+({a1}-{a0})*(t-{tone})/{tone})*sin(2*PI*{f2}*(t-{tone})))",
        tone = BEEP_TONE,
        a0 = BEEP_AMP0,
        a1 = BEEP_AMP1,
        f1 = BEEP_F1,
        f2 = BEEP_F2,
    );
    // Repeat the expression on both stereo channels. an aformat upmix from mono
    // would apply a -3 dB pan law and make the beep quieter than intended.
    let exprs = if mono { expr } else { format!("{expr}|{expr}") };
    format!(
        "aevalsrc=exprs='{exprs}':duration={dur}:sample_rate=48000:channel_layout={layout},aformat=sample_fmts=fltp:channel_layouts={layout},volume={gain}",
        dur = SKIP_BEEP_SECS,
        gain = SKIP_BEEP_GAIN,
    )
}

/// ffmpeg args that keep everything except `cuts` (already validated) and
/// encode Ogg Opus (`.opus`), which is efficient for speech.
///
/// When `beep` is set, a short synthesized skip tone (matching SponsorBlock's
/// notification, not their file) is inserted at each cut join, including a
/// cut at the start or the end of the episode. The kept audio and the beep
/// are formatted to 48 kHz and the output channel layout so concat can
/// join them. With no cuts, or with `beep` off, the filter is unchanged.
pub fn cut_args(
    input: &Path,
    output: &Path,
    cuts: &[Cut],
    duration: f64,
    bitrate_k: u32,
    mono: bool,
    beep: bool,
) -> Vec<String> {
    let keep = keep_segments(cuts, duration);
    let n_beep = if beep {
        skip_beep_count(cuts, duration)
    } else {
        0
    };
    let mut filter = String::new();
    if n_beep == 0 {
        for (i, k) in keep.iter().enumerate() {
            filter.push_str(&format!(
                "[0:a]atrim=start={}:end={},asetpts=PTS-STARTPTS[k{i}];",
                num(k.start),
                num(k.end)
            ));
        }
        for i in 0..keep.len() {
            filter.push_str(&format!("[k{i}]"));
        }
        filter.push_str(&format!("concat=n={}:v=0:a=1[out]", keep.len()));
    } else {
        let layout = if mono { "mono" } else { "stereo" };
        filter.push_str(&skip_beep_src(mono));
        if n_beep == 1 {
            filter.push_str("[b0];");
        } else {
            filter.push_str(&format!(",asplit={n_beep}"));
            for i in 0..n_beep {
                filter.push_str(&format!("[b{i}]"));
            }
            filter.push(';');
        }
        for (i, k) in keep.iter().enumerate() {
            filter.push_str(&format!(
                "[0:a]atrim=start={}:end={},asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts={layout}[k{i}];",
                num(k.start),
                num(k.end)
            ));
        }
        let leading = keep[0].start > 0.05;
        let trailing = duration - keep.last().map(|k| k.end).unwrap_or(duration) > 0.05;
        let mut pieces = Vec::new();
        let mut bi = 0;
        if leading {
            pieces.push(format!("[b{bi}]"));
            bi += 1;
        }
        for i in 0..keep.len() {
            pieces.push(format!("[k{i}]"));
            let last = i + 1 == keep.len();
            if !last || trailing {
                pieces.push(format!("[b{bi}]"));
                bi += 1;
            }
        }
        debug_assert_eq!(bi, n_beep);
        filter.push_str(&pieces.concat());
        filter.push_str(&format!("concat=n={}:v=0:a=1[out]", pieces.len()));
    }
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        s(input),
        "-filter_complex".into(),
        filter,
        "-map".into(),
        "[out]".into(),
        "-map_metadata".into(),
        "0".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        format!("{bitrate_k}k"),
        "-vbr".into(),
        "on".into(),
        "-application".into(),
        "audio".into(),
    ];
    if mono {
        args.extend(["-ac".into(), "1".into()]);
    }
    args.extend(progress_args());
    args.extend(["-f".into(), "ogg".into(), s(output)]);
    args
}

/// 16 kHz mono PCM WAV, the input whisper.cpp expects.
pub fn wav_args(input: &Path, wav: &Path) -> Vec<String> {
    [
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        s(input),
        "-vn".into(),
        "-ar".into(),
        "16000".into(),
        "-ac".into(),
        "1".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
    ]
    .into_iter()
    .chain(progress_args())
    .chain([s(wav)])
    .collect()
}

/// Quick fake-stereo check: three 10 s samples (at 15%, 50% and 85%) are
/// joined, then the RMS level of the side (L-R) and mid (L+R) signals is
/// measured with astats. Fast seeking keeps this to about 30 s of decoding.
pub fn stereo_check_args(input: &Path, duration: f64) -> Vec<String> {
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into()];
    let starts: Vec<f64> = if duration > 40.0 {
        [0.15, 0.5, 0.85]
            .iter()
            .map(|f| duration * f - 5.0)
            .collect()
    } else {
        vec![0.0]
    };
    for st in &starts {
        args.extend([
            "-ss".into(),
            num(st.max(0.0)),
            "-t".into(),
            "10".into(),
            "-i".into(),
            s(input),
        ]);
    }
    let n = starts.len();
    let ins: String = (0..n).map(|i| format!("[{i}:a]")).collect();
    let stats = "astats=measure_perchannel=none:measure_overall=RMS_level";
    args.extend([
        "-filter_complex".into(),
        format!(
            "{ins}concat=n={n}:v=0:a=1,asplit[x][y];\
             [x]pan=mono|c0=0.5*c0-0.5*c1,{stats}[side];\
             [y]pan=mono|c0=0.5*c0+0.5*c1,{stats}[mid]"
        ),
        "-map".into(),
        "[side]".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
        "-map".into(),
        "[mid]".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);
    args
}

/// Machine-readable progress on stdout (`out_time_us=...`), no stats on stderr.
fn progress_args() -> [String; 3] {
    ["-progress".into(), "pipe:1".into(), "-nostats".into()]
}

pub fn probe_args(input: &Path) -> Vec<String> {
    vec![
        "-v".into(),
        "error".into(),
        "-select_streams".into(),
        "a:0".into(),
        "-show_entries".into(),
        "stream=codec_name,bit_rate,channels:format=duration,bit_rate".into(),
        s(input),
    ]
}

/// whisper.cpp CLI: writes `<out_base>.srt`.
///
/// Always `-l auto`, so whisper.cpp detects the spoken language instead of
/// assuming the Language setting (which defaults to `en`), and never
/// `--translate`, so speech in another language is written as spoken. A
/// sudden switch to another language is how a dynamically inserted foreign
/// ad shows up in the transcript. `language` is kept for the caller's
/// settings but no longer forces a language. English-only `.en` models
/// ignore the language option.
pub fn whisper_args(
    model: &Path,
    wav: &Path,
    out_base: &Path,
    threads: u32,
    language: &str,
) -> Vec<String> {
    let _ = language;
    vec![
        "-m".into(),
        s(model),
        "-f".into(),
        s(wav),
        "-t".into(),
        threads.max(1).to_string(),
        "-l".into(),
        "auto".into(),
        "-pp".into(),
        "-osrt".into(),
        "-of".into(),
        s(out_base),
    ]
}

/// Human-readable command line for the approval screen and the record.
pub fn display(program: &str, args: &[String]) -> String {
    let mut out = program.to_string();
    for a in args {
        out.push(' ');
        if a.is_empty() || a.contains([' ', '[', ']', ';', '"']) {
            out.push('"');
            out.push_str(&a.replace('"', "\\\""));
            out.push('"');
        } else {
            out.push_str(a);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn cut_filter() {
        let a = cut_args(
            &PathBuf::from("in file.mp3"),
            &PathBuf::from("out.opus"),
            &[Cut::ad(0.0, 30.0), Cut::ad(100.0, 130.5)],
            200.0,
            64,
            true,
            false,
        );
        assert_eq!(a[4], "in file.mp3");
        let f = &a[6];
        assert_eq!(
            f,
            "[0:a]atrim=start=30.000:end=100.000,asetpts=PTS-STARTPTS[k0];\
             [0:a]atrim=start=130.500:end=200.000,asetpts=PTS-STARTPTS[k1];[k0][k1]concat=n=2:v=0:a=1[out]"
        );
        assert_eq!(a.last().unwrap(), "out.opus");
        assert!(a.windows(2).any(|w| w[0] == "-c:a" && w[1] == "libopus"));
        assert!(a.windows(2).any(|w| w[0] == "-ac" && w[1] == "1"));
        assert!(a.windows(2).any(|w| w[0] == "-f" && w[1] == "ogg"));
        assert!(a.contains(&"64k".to_string()));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "-progress" && w[1] == "pipe:1"));
        let w = wav_args(&PathBuf::from("i"), &PathBuf::from("o.wav"));
        assert_eq!(w.last().unwrap(), "o.wav");
        assert!(w.contains(&"-nostats".to_string()));
    }

    #[test]
    fn no_cuts_is_one_segment() {
        let a = cut_args(
            &PathBuf::from("i"),
            &PathBuf::from("o"),
            &[],
            10.0,
            96,
            false,
            false,
        );
        assert!(a[6].ends_with("[k0]concat=n=1:v=0:a=1[out]"));
    }

    #[test]
    fn stereo_check() {
        let a = stereo_check_args(&PathBuf::from("x.mp3"), 1000.0);
        assert_eq!(a.iter().filter(|x| *x == "-i").count(), 3);
        assert!(a.contains(&"145.000".to_string()) && a.contains(&"845.000".to_string()));
        let g = &a[a.iter().position(|x| x == "-filter_complex").unwrap() + 1];
        assert!(g.starts_with("[0:a][1:a][2:a]concat=n=3"));
        assert_eq!(
            stereo_check_args(&PathBuf::from("x"), 20.0)
                .iter()
                .filter(|x| *x == "-i")
                .count(),
            1
        );
    }

    #[test]
    fn beep_count_and_duration() {
        let mid = [Cut::ad(10.0, 20.0)];
        assert_eq!(skip_beep_count(&mid, 60.0), 1);
        assert_eq!(output_duration(&mid, 60.0, false), 50.0);
        assert_eq!(output_duration(&mid, 60.0, true), 50.2);
        let ends = [Cut::ad(0.0, 10.0), Cut::ad(50.0, 60.0)];
        assert_eq!(skip_beep_count(&ends, 60.0), 2);
        assert_eq!(output_duration(&ends, 60.0, true), 40.4);
        let three = [Cut::ad(0.0, 5.0), Cut::ad(20.0, 25.0), Cut::ad(50.0, 60.0)];
        assert_eq!(skip_beep_count(&three, 60.0), 3);
        assert_eq!(skip_beep_count(&[], 60.0), 0);
        assert_eq!(output_duration(&[], 60.0, true), 60.0);
    }

    #[test]
    fn beep_skips_dead_air_only_joins() {
        let leading = [Cut::dead_air(0.0, 3.7)];
        assert_eq!(skip_beep_count(&leading, 60.0), 0);
        assert_eq!(output_duration(&leading, 60.0, true), 56.3);
        let ends = [Cut::dead_air(0.0, 3.7), Cut::dead_air(55.3, 60.0)];
        assert_eq!(skip_beep_count(&ends, 60.0), 0);
        let ad_and_air = [Cut::dead_air(0.0, 3.7), Cut::ad(10.0, 20.0)];
        assert_eq!(skip_beep_count(&ad_and_air, 60.0), 1);
        // An ad extended by following silence is still one beep.
        assert_eq!(skip_beep_count(&[Cut::ad(10.0, 23.7)], 60.0), 1);
        // A starting ad (possibly including leading silence) still beeps once.
        assert_eq!(skip_beep_count(&[Cut::ad(0.0, 20.0)], 60.0), 1);
    }

    #[test]
    fn cut_filter_inserts_beep_at_each_join() {
        let a = cut_args(
            &PathBuf::from("in.mp3"),
            &PathBuf::from("out.opus"),
            &[Cut::ad(0.0, 30.0), Cut::ad(100.0, 130.5)],
            200.0,
            64,
            true,
            true,
        );
        let f = &a[6];
        assert!(f.starts_with("aevalsrc=exprs='"), "{f}");
        assert!(f.contains("1027.47"), "{f}");
        assert!(f.contains("685.76"), "{f}");
        assert!(f.contains("volume=0.1"), "{f}");
        assert!(f.contains("asplit=2[b0][b1];"), "{f}");
        assert!(
            f.contains("channel_layouts=mono[k0];") && f.contains("channel_layouts=mono[k1];"),
            "{f}"
        );
        assert!(
            f.ends_with("[b0][k0][b1][k1]concat=n=4:v=0:a=1[out]"),
            "{f}"
        );
        // Mid-file cut only: one beep between the two kept segments, stereo.
        let mid = cut_args(
            &PathBuf::from("i"),
            &PathBuf::from("o"),
            &[Cut::ad(10.0, 20.0)],
            60.0,
            96,
            false,
            true,
        );
        let g = &mid[6];
        assert!(g.contains("[b0];"), "{g}");
        assert!(!g.contains("asplit"), "{g}");
        assert!(g.contains("channel_layouts=stereo[k0];"), "{g}");
        assert!(g.contains("channel_layouts=stereo[k1];"), "{g}");
        assert!(g.ends_with("[k0][b0][k1]concat=n=3:v=0:a=1[out]"), "{g}");
        // Beep off, even with cuts, keeps the old filter (no aevalsrc).
        let off = cut_args(
            &PathBuf::from("i"),
            &PathBuf::from("o"),
            &[Cut::ad(10.0, 20.0)],
            60.0,
            96,
            false,
            false,
        );
        assert!(!off[6].contains("aevalsrc"), "{}", off[6]);
        assert!(
            off[6].ends_with("[k0][k1]concat=n=2:v=0:a=1[out]"),
            "{}",
            off[6]
        );
        // No cuts: no beep even when the option is on.
        let none = cut_args(
            &PathBuf::from("i"),
            &PathBuf::from("o"),
            &[],
            10.0,
            96,
            false,
            true,
        );
        assert!(!none[6].contains("aevalsrc"), "{}", none[6]);
        assert!(
            none[6].ends_with("[k0]concat=n=1:v=0:a=1[out]"),
            "{}",
            none[6]
        );
        // Start and end cuts, no middle: beep, keep, beep.
        let ends = cut_args(
            &PathBuf::from("i"),
            &PathBuf::from("o"),
            &[Cut::ad(0.0, 10.0), Cut::ad(50.0, 60.0)],
            60.0,
            96,
            true,
            true,
        );
        assert!(
            ends[6].ends_with("[b0][k0][b1]concat=n=3:v=0:a=1[out]"),
            "{}",
            ends[6]
        );
    }

    #[test]
    fn whisper() {
        let a = whisper_args(
            &PathBuf::from("m.bin"),
            &PathBuf::from("a.wav"),
            &PathBuf::from("a"),
            0,
            "",
        );
        assert_eq!(
            a,
            ["-m", "m.bin", "-f", "a.wav", "-t", "1", "-l", "auto", "-pp", "-osrt", "-of", "a"]
        );
        assert!(display("ffmpeg", &["-i".into(), "a b".into()]).ends_with("\"a b\""));
    }

    #[test]
    fn whisper_always_auto_detects_and_never_translates() {
        for lang in ["", "en", "EN", "es", " auto "] {
            let a = whisper_args(
                &PathBuf::from("m.bin"),
                &PathBuf::from("a.wav"),
                &PathBuf::from("a"),
                4,
                lang,
            );
            let i = a.iter().position(|x| x == "-l").expect("-l");
            assert_eq!(a[i + 1], "auto", "{lang}");
            assert!(
                !a.iter().any(|x| x == "-tr" || x == "--translate"),
                "{lang}"
            );
        }
    }
}
