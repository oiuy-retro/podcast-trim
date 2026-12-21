//! The text the user copies into an AI of their choice.
//!
//! Every prompt gives the AI the short audio hash of each episode (the
//! first 12 hex digits of the SHA-256 of the original download) and asks it
//! to start the episode's part of the reply with `hash: <that hash>`. Check
//! cuts refuses a reply whose hash doesn't match, so cuts meant for one
//! episode can't be applied to another.

pub const DEFAULT_RULES: &str = "\
Find every advertisement, sponsor read, promo for another show, and \
listener-support or subscription appeal. Every paid sponsor read or inserted \
ad counts, whatever the product (retail, fragrance, apps, banks, and so on). \
An ad break often holds several ads back to back, so keep going until the \
show itself resumes. Do not mark the show's own content, \
intro music, or outro as an ad unless it contains an ad. Start each range \
right after the last non-ad word before the ad, not at the first word of the \
ad: use the end timestamp of the last non-ad word's transcript line and add a \
tiny buffer of 0.2 seconds (200 milliseconds) so that word is not clipped. If \
the ad starts at the very beginning of the episode, start the range at \
00:00:00.000 instead. End each range at the end of the last line of the ad, \
using the timestamps from the transcript. Also include, as extra ranges in the same format, long silences of more than about one to two seconds that come right after an ad you marked, and any dead air at the very start or the very end of the episode. Use the gaps between transcript timestamps to find them. Do not mark ordinary pauses in the middle of conversation. Some ads are inserted dynamically and may be in another language: if the speech suddenly switches to another language, or the transcript shows [SPEAKING SPANISH] or a similar note, that part is almost certainly an ad, so mark it as one.";

pub const TEMPLATE: &str = "\
You are helping me remove advertising from a podcast episode.

Below is a transcript of the episode \"{title}\" from the show \"{show}\". \
The episode is {duration} long. Its audio hash is {hash}. Each line starts \
with [START-END] timestamps in HH:MM:SS.mmm format.

{rules}

Reply with ONLY the following, in exactly this format and nothing else. \
The first line must be exactly:
hash: {hash}
Then the ad ranges, one per line:
HH:MM:SS.mmm-HH:MM:SS.mmm

Example reply, for an episode whose hash is 0123456789ab:
hash: 0123456789ab
00:00:00.000-00:00:42.500
00:23:10.120-00:25:01.900

If there are no ads, reply with the hash line and then the single word NONE \
on the next line. Do not write notes, commands, explanations, or code.

Transcript:
{transcript}";

/// The single-episode prompt, using `rules` (see [`effective_rules`]) as its
/// instructions.
pub fn build(
    rules: &str,
    show: &str,
    title: &str,
    duration: &str,
    hash: &str,
    transcript: &str,
) -> String {
    TEMPLATE
        .replace("{rules}", rules)
        .replace("{show}", show)
        .replace("{title}", title)
        .replace("{duration}", duration)
        .replace("{hash}", hash)
        .replace("{transcript}", transcript)
}

/// Line breaks as stored and sent: `\r\n` and lone `\r` become `\n`.
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Line breaks as a Win32 multiline edit control shows them: `\r\n`.
pub fn to_edit_newlines(text: &str) -> String {
    normalize_newlines(text).replace('\n', "\r\n")
}

/// The instructions to put into prompts: the saved custom text, or
/// [`DEFAULT_RULES`] when nothing custom is saved or it is only whitespace.
pub fn effective_rules(custom: Option<&str>) -> String {
    match custom.map(normalize_newlines) {
        Some(c) if !c.trim().is_empty() => c.trim().to_string(),
        _ => DEFAULT_RULES.to_string(),
    }
}

/// What to save for edited instructions: None (use the default, so later
/// versions' default applies) when the text is blank or the default itself.
pub fn custom_to_store(edited: &str) -> Option<String> {
    let n = normalize_newlines(edited);
    let t = n.trim();
    if t.is_empty() || t == DEFAULT_RULES {
        None
    } else {
        Some(t.to_string())
    }
}

/// One episode in a bulk prompt.
pub struct Item<'a> {
    pub show: &'a str,
    pub title: &'a str,
    pub duration: String,
    pub hash: &'a str,
    pub transcript: &'a str,
}

const BULK_HEAD: &str = "\
You are helping me remove advertising from {count} podcast episodes.

Below are their transcripts. Each episode starts with a header line \
\"hash: <12 hex digits>\", which is that episode's audio hash, then its \
title, show, and length, then its transcript. Each transcript line starts \
with [START-END] timestamps in HH:MM:SS.mmm format, counted from the start \
of that episode. Treat every episode separately.

{rules}

Reply with ONLY the following, in exactly this format and nothing else. \
For each episode, in the same order as below: one line with its hash \
exactly as given (hash: <12 hex digits>), then that episode's ad ranges, \
one per line, as HH:MM:SS.mmm-HH:MM:SS.mmm. If an episode has no ads, put \
the single word NONE under its hash line instead. Give every episode its \
hash line, even with no ads, and never put one episode's ranges under \
another episode's hash.

Example reply, for two episodes whose hashes are 0123456789ab and \
ba9876543210 (use the real hashes given below):
hash: 0123456789ab
00:00:00.000-00:00:42.500
00:23:10.120-00:25:01.900
hash: ba9876543210
NONE

Do not write notes, commands, explanations, or code.
";

/// One combined prompt for several episodes, using `rules` (see
/// [`effective_rules`]) as its instructions.
pub fn build_bulk(rules: &str, items: &[Item]) -> String {
    let mut out = BULK_HEAD
        .replace("{rules}", rules)
        .replace("{count}", &items.len().to_string());
    for it in items {
        out.push_str(&format!(
            "\n==========\nhash: {}\nEpisode: \"{}\"\nShow: \"{}\"\nLength: {}\nTranscript:\n{}",
            it.hash, it.title, it.show, it.duration, it.transcript
        ));
        if !it.transcript.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutlist::parse_sections;

    #[test]
    fn fills() {
        let p = build(
            DEFAULT_RULES,
            "S",
            "T",
            "01:00:00.000",
            "0123456789ab",
            "[00:00:00.000-00:00:01.000] hi\n",
        );
        assert!(p.contains("\"T\" from the show \"S\""));
        assert!(p.ends_with("hi\n"));
        assert!(!p.contains('{'));
        assert!(p.contains("several ads back to back"));
        assert!(p.contains("long silences of more than about one to two seconds"));
        assert!(p.contains("dead air at the very start or the very end"));
        assert!(p.contains("suddenly switches to another language"));
        assert!(p.contains("almost certainly an ad"));
        assert!(p.contains("[SPEAKING SPANISH]"));
        assert!(p.contains("Do not write notes"));
        assert!(p.contains("The first line must be exactly:\nhash: 0123456789ab\n"));
        // The example reply parses, but with a placeholder hash, so an AI
        // that copies it is caught by Check cuts.
        let ex = p
            .split("hash is 0123456789ab:\n")
            .nth(1)
            .unwrap()
            .split("\n\n")
            .next()
            .unwrap();
        assert_eq!(parse_sections(ex).unwrap()[0].hash, "0123456789ab");
        let p2 = build(DEFAULT_RULES, "S", "T", "01:00:00.000", "ffffffffffff", "");
        assert!(
            p2.contains("exactly:\nhash: ffffffffffff\n")
                && p2.matches("ffffffffffff").count() == 2
        );
    }

    #[test]
    fn bulk() {
        let items = [
            Item {
                show: "S",
                title: "One",
                duration: "00:10:00.000".into(),
                hash: "aaaaaaaaaaaa",
                transcript: "[00:00:00.000-00:00:01.000] one\n",
            },
            Item {
                show: "S",
                title: "Two",
                duration: "00:20:00.000".into(),
                hash: "bbbbbbbbbbbb",
                transcript: "[00:00:00.000-00:00:01.000] two",
            },
        ];
        let p = build_bulk(DEFAULT_RULES, &items);
        assert!(p.starts_with("You are helping me remove advertising from 2 podcast episodes."));
        assert!(!p.contains('{'));
        assert!(p.contains("\n==========\nhash: aaaaaaaaaaaa\nEpisode: \"One\"\n"));
        assert!(p.contains("\n==========\nhash: bbbbbbbbbbbb\nEpisode: \"Two\"\n"));
        assert!(p.ends_with("two\n"));
        let ex = p
            .split("given below):\n")
            .nth(1)
            .unwrap()
            .split("Do not")
            .next()
            .unwrap();
        let s = parse_sections(ex).unwrap();
        assert_eq!((s[0].hash.as_str(), s[0].cuts.len()), ("0123456789ab", 2));
        assert_eq!((s[1].hash.as_str(), s[1].cuts.len()), ("ba9876543210", 0));
        assert_eq!(p.matches("aaaaaaaaaaaa").count(), 1);
    }

    #[test]
    fn default_rules_start_after_last_non_ad_word() {
        let r = DEFAULT_RULES;
        assert!(r.contains("right after the last non-ad word before the ad"));
        assert!(r.contains("not at the first word of the ad"));
        assert!(r.contains("tiny buffer of 0.2 seconds"));
        assert!(r.contains("so that word is not clipped"));
        assert!(!r.contains("Start each range at the first line of the ad"));
        // The other rules are still there.
        assert!(r.contains("End each range at the end of the last line of the ad"));
        assert!(r.contains("long silences of more than about one to two seconds"));
        assert!(r.contains("suddenly switches to another language"));
    }

    #[test]
    fn custom_rules_replace_default_in_single_and_bulk_prompts() {
        let custom = effective_rules(Some("Only mark cat food ads.\r\nBe brief."));
        assert_eq!(custom, "Only mark cat food ads.\nBe brief.");
        let p = build(
            &custom,
            "S",
            "T",
            "01:00:00.000",
            "0123456789ab",
            "[a] hi\n",
        );
        assert!(p.contains("\n\nOnly mark cat food ads.\nBe brief.\n\nReply with ONLY"));
        assert!(!p.contains("Find every advertisement"));
        assert!(p.contains("hash: 0123456789ab"));
        assert!(p.ends_with("Transcript:\n[a] hi\n"));
        let items = [Item {
            show: "S",
            title: "One",
            duration: "00:10:00.000".into(),
            hash: "aaaaaaaaaaaa",
            transcript: "[a] one\n",
        }];
        let b = build_bulk(&custom, &items);
        assert!(b.contains("Only mark cat food ads.\nBe brief."));
        assert!(!b.contains("Find every advertisement"));
        assert!(b.contains("\n==========\nhash: aaaaaaaaaaaa\n"));
        // Default rules still assemble the same way.
        let d = build(DEFAULT_RULES, "S", "T", "1", "0123456789ab", "");
        assert!(d.contains(DEFAULT_RULES));
    }

    #[test]
    fn missing_or_blank_custom_rules_fall_back_to_default() {
        assert_eq!(effective_rules(None), DEFAULT_RULES);
        assert_eq!(effective_rules(Some("")), DEFAULT_RULES);
        assert_eq!(effective_rules(Some("  \r\n \t")), DEFAULT_RULES);
        assert_eq!(effective_rules(Some("Mine")), "Mine");
    }

    #[test]
    fn storing_default_or_blank_text_means_default() {
        assert_eq!(custom_to_store(""), None);
        assert_eq!(custom_to_store(" \r\n"), None);
        assert_eq!(custom_to_store(DEFAULT_RULES), None);
        assert_eq!(custom_to_store(&to_edit_newlines(DEFAULT_RULES)), None);
        assert_eq!(custom_to_store(&format!("{}\r\n", DEFAULT_RULES)), None);
        assert_eq!(
            custom_to_store("Line one\r\nLine two\r\n"),
            Some("Line one\nLine two".to_string())
        );
    }

    #[test]
    fn newline_normalization() {
        assert_eq!(normalize_newlines("a\r\nb\rc\nd"), "a\nb\nc\nd");
        assert_eq!(to_edit_newlines("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
        // Round trip keeps the text.
        let t = "one\ntwo\n\nthree";
        assert_eq!(normalize_newlines(&to_edit_newlines(t)), t);
        assert!(!DEFAULT_RULES.contains('\r'));
    }
}
