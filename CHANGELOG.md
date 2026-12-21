# Changelog

## 0.1.5

- The default AI prompt now starts each ad range right after the last non-ad word before the ad, instead of at the first word of the ad. It tells the AI to use the end timestamp of that last non-ad word's transcript line and add a tiny buffer of 0.2 seconds so the word is not clipped. If the ad starts at the very beginning of the episode, the range starts at 00:00:00.000.
- The AI prompt instructions are shown in a scrollable box on the Options tab and can be edited there. **Save** stores the edited text in `settings.json`. **Revert to default** puts the built-in instructions back and saves that. A blank box, or text equal to the default, uses the built-in default. The episode details, reply format and transcript are still added automatically, for single and bulk prompts. To make room, the Options rows are spaced a little closer and the note at the bottom is shorter.

## 0.1.4

- Each episode download now picks a user agent at random from a pool of current podcast-app user agents (AntennaPod, Apple Podcasts, Pocket Casts, Overcast, Podcast Addict, CastBox) and keeps it for that whole download, including redirects. Feed and artwork requests also pick one at random. Before, every request identified itself as `Podcast Trim`. The trace log records only which app was picked.
- whisper.cpp now always runs with automatic language detection (`-l auto`) and never translates, so ads in another language are transcribed as spoken. The Language setting no longer forces a language.
- The AI prompt says that a sudden switch to another language, or a note such as [SPEAKING SPANISH] in the transcript, is almost certainly a dynamically inserted ad.

## 0.1.3

- **Beep at each cut** in Options (off by default) inserts a short synthesized two-tone beep at every join where an ad was removed, including a cut at the start or the end of the episode. The tone matches SponsorBlock's skip notification; their sound file is not included.
- **Trim silence after cuts and at start/end** in Options (on by default, saved in `settings.json`) also removes long quiet stretches (about 1.5 seconds or more, below about -50 dB) that sit right after an ad cut, and dead air at the start or end of the episode, leaving a short natural pause (about 0.3 seconds). Mid-conversation pauses that are not next to a cut are left alone. The AI prompt asks for the same ranges from transcript gaps; Check cuts then confirms them on the real audio with ffmpeg `silencedetect`. Beeps still play only at ad-cut joins: a cut that grew to include silence gets one beep, and start or end dead-air trims alone get none.

## 0.1.2

- Auto Opus stays at 96 kbps for stereo and 64 kbps for mono (instead of halving a second time).
- Cut previews show the transcript words inside each cut.
- New shows list only their newest episode as NEW (set with **NEW on add** in Options or `[episodes] new-on-add` in `configuration.conf`). Older episodes are listed as OLD in dimmer text. Episodes found later by Check for new are NEW.
- SENT episodes count as seen and are drawn dimmed like OLD, keeping their SENT tag. Episodes sent before this version are marked seen once on upgrade.
- Right-click menu on the episode list: Mark as seen, Mark as unseen, Mark older as seen, Mark older as unseen.
- Libraries from 0.1.1 get the NEW rule once on first start; `library.json` is copied to `library-before-0.1.2.json` first. Older `library.json` files still load.
- The AI prompt includes the episode's audio hash and asks the AI to start its reply with `hash: <hash>`. Check cuts and Approve and cut apply a single-hash reply to the transcribed episode that hash names, even if another episode is selected. A reply is refused when the hash is missing or does not belong to a transcribed episode.
- **Bulk prompt...** copies one prompt for several transcribed episodes (at most **Bulk prompt size**, default 3, also `[prompt] bulk-size`). Check cuts matches each part of the reply to its episode by hash, and Approve and cut cuts them one after another.
- Queue NEW episodes: **Check for new + queue NEW** from the small arrow next to Check for new or from the show list's right-click menu, **Queue NEW in this show** on that menu, and a **Queue N NEW** link in the Episode list header while NEW episodes are waiting. **Queue NEW after Check for new** in Options (`[episodes] queue-after-refresh`, off by default) does it after every check. Only NEW episodes are queued.
- Show and episode artwork from the source RSS feed is downloaded at add/refresh, badged at the bottom with **TRIMMED** in the system Impact font, cached under the show's folder, and served by the local feed server.
- Corrupt or unreadable `settings.json`, `library.json`, or `queue.json` files are backed up / repaired on startup instead of crashing, and startup diagnostics write `podcast-trim-trace.log` and `crash.log` next to the exe if anything goes wrong.

## 0.1.1

- Check for new reads every show's feed at once.
- The window can be resized and maximized and remembers its place.
- A maximized window fills the monitor's work area.

## 0.1.0

- First release.
