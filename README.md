# Podcast Trim

Windows app that cuts ads out of podcast episodes using a local Whisper transcript and an ad list from an AI you choose, then serves the trimmed episodes to your podcast app as one RSS feed per show.

A built copy is [`Podcast.Trim.exe`](https://github.com/oiuy-retro/podcast-trim/releases/latest/download/Podcast.Trim.exe) on the [latest release](https://github.com/oiuy-retro/podcast-trim/releases/latest).

## What it does

1. You add a show by pasting its RSS link. Podcast Trim reads the feed and lists its episodes. **Check for new** reads every show's feed (up to four at a time) and adds new episodes. A show whose feed can't be read is skipped, and the status line says, for example, `Lateral: 2 new episodes. Show B: no new episodes. Show C: couldn't check (feeds.example.com returned HTTP 404).` With more than three shows it gives a total instead.
2. **Download + transcribe** downloads an episode, records the SHA-256 hash of the file, and transcribes it on the CPU with [whisper.cpp](https://github.com/ggml-org/whisper.cpp). Every transcript line has start and end times. You can Shift-click or Ctrl-click several episodes and press the button once; they are queued and done one after another. Waiting episodes are marked `[QUEUED]` in the list, and the status line shows for example `Queue 2 of 5: Episode title — transcribing 35%`. A leftover queue is saved and offered again the next time the app starts. A progress bar at the bottom of the window follows the download, the transcription, and the cutting, and Cancel stops the running step (and the rest of the queue) and its ffmpeg or whisper.cpp process.
3. **Copy AI prompt** copies a ready-made prompt plus the transcript to the clipboard. Paste it into any AI chat. No AI service is built in and nothing is sent anywhere by the app.
4. Paste the AI's reply into the reply box and press **Check cuts**. The reply must be a list of ad time ranges (format below). Podcast Trim never runs commands from the reply. It checks that every range is inside the episode, ends after it starts, and does not overlap another range, then shows each range with the transcript words inside it (so you can see the cut is an ad) and the exact ffmpeg command it will run.
5. **Approve and cut** runs ffmpeg itself (as an argument list, without a shell) and writes an Ogg Opus file (`.opus`) without the ads. The original download is deleted. Tick **Beep at each cut** in Options (off by default, saved in `settings.json`) to insert a short two-tone beep at every join where an ad was removed, including a cut at the start or the end of the episode. The tone is synthesized to match [SponsorBlock](https://github.com/ajayyy/SponsorBlock)'s skip notification; their sound file is not included. It is quiet (the same 10% level SponsorBlock uses) and adds 0.2 seconds per cut to the file. The feed lists the file's actual size as the enclosure length, so the longer file is what podcast apps see. **Trim silence after cuts and at start/end** (on by default, also in `settings.json`) also removes long quiet stretches right after a cut, and dead air at the start or end of the episode, leaving a short pause. The AI prompt asks for those ranges from transcript gaps; Check cuts confirms them on the real audio. Mid-conversation pauses are left alone. Beeps play only at ad-cut joins, not for start or end dead-air trims alone.
6. The trimmed episode appears in that show's feed at `http://<this-pc>:8737/feed/<show-id>.xml`. The link uses this PC's detected network address unless **PC address for phone** is set in Options. Subscribe to that link in AntennaPod or another podcast app.
7. Once a client has downloaded every byte of a trimmed file, the file is deleted and the episode is marked SENT. The app keeps the hash, the transcript, the cut list, and the ffmpeg arguments.
8. **Regenerate** on a SENT episode downloads the original again, checks that its hash matches, and rebuilds the trimmed file from the saved cuts without transcribing again or asking the AI again. If the publisher has changed the file (for example, new ads were inserted), the hash will not match, the old cuts are discarded, and the episode goes back to the transcribe step.

**Export Opus...** asks for a folder (it starts in the last one used, saved in `configuration.conf`) and copies the trimmed episode there, for use without the feed.

### NEW and OLD episodes

When you add a show, only its newest episode is listed as `[NEW ]`. Every older episode that hasn't been downloaded is listed as `[OLD ]` in dimmer text, because you have usually heard those already in another app. Episodes that turn up later with **Check for new** are always NEW. How many of a new show's newest episodes count as NEW is **NEW on add** in Options (`[episodes] new-on-add` in `configuration.conf`, default 1, 0 lists them all as OLD). OLD episodes can still be downloaded and trimmed like any other.

Episodes your podcast app has already downloaded (SENT) count as seen too. They keep their `[SENT ]` tag and are drawn in the same dimmer text. Mark as unseen on a SENT episode shows it at full brightness again.

Right-click an episode for:

- **Mark as seen** and **Mark as unseen**: the selected episode (every selected episode when several are selected).
- **Mark older as seen** and **Mark older as unseen**: every episode below the one you clicked, that is, older than it.

Libraries from version 0.1.1 and earlier have no seen marks. The first time 0.1.2 starts, it applies the same rule once to every show already in the list: the newest episode of each (or **NEW on add** of them) stays NEW and the older not-downloaded ones become OLD. Before that it copies `library.json` to `library-before-0.1.2.json` in the same folder. Episodes that were already SENT are marked seen at the same time. Nothing else in the library changes, and the status line says how many episodes were marked. To undo it for a show, right-click its newest episode and pick **Mark older as unseen**.

### Queueing NEW episodes

Three ways put NEW episodes into the download + transcribe queue without picking them one by one:

- The small arrow next to **Check for new** opens a menu with **Check for new** and **Check for new + queue NEW**. The second checks every show and then queues every NEW episode from all shows.
- Right-click a show for **Queue NEW in this show** and **Check for new + queue NEW**.
- While NEW episodes are waiting, the Episode list header shows **Queue N NEW** on its right. Click it to queue all of them, from every show. It is blank when there is nothing to queue.

To queue NEW episodes after every Check for new, tick **Queue NEW after Check for new** in Options (`[episodes] queue-after-refresh = on` in `configuration.conf`, off by default).

Only NEW episodes are queued: OLD and SENT episodes, episodes already downloaded, transcribed or further along, and episodes already queued or running are left out. A failed or cancelled job counts as waiting again. The queue starts by itself once anything is added.


### Bulk AI prompt

**Bulk prompt...** opens a list of every transcribed episode that is waiting for cuts, from all shows. Tick up to three (**Bulk prompt size** in Options, `[prompt] bulk-size` in `configuration.conf`, 1 to 20) and press **Copy prompt**. The prompt holds every ticked episode's transcript, each under its own `hash:` header line. Paste it into your AI, paste the AI's whole reply into the reply box, and press **Check cuts**: each episode's ranges are matched to it by hash and checked against its own length, and Details lists them. **Approve and cut** then cuts them one after another. Keep the number small; AIs get less careful with very long prompts.

## AI reply format

The reply starts with the episode's audio hash, then one ad per line, start and end separated by a hyphen:

```
hash: 1a2b3c4d5e6f
00:00:00.000-00:00:42.500
00:23:10.120-00:25:01.900
```

The audio hash is the first 12 hex digits of the SHA-256 of the episode's original download, shown in Details. The prompt gives it to the AI. **Check cuts** and **Approve and cut** apply a reply with one `hash:` line to the transcribed episode that hash names, even if a different episode is selected, or none is. Details and the status line then say `Cuts are for: <show> - <episode>`, and that episode is selected in the list. The reply is refused only when the hash is missing or does not belong to a transcribed episode in the library. There is no override; if you are sure, edit the hash line in the reply box.

A reply to a bulk prompt has one `hash:` line per episode, each followed by that episode's ranges or `NONE`:

```
hash: 1a2b3c4d5e6f
00:00:00.000-00:00:42.500
hash: 0f9e8d7c6b5a
NONE
```

If any hash in it doesn't belong to a transcribed episode, or any episode's ranges don't fit it, the whole reply is refused and nothing is cut. A reply with one hash line is matched the same way, whether or not an episode is selected.

`MM:SS.mmm` and plain seconds (`12.5-40`) are also accepted, as is a line `NONE` for no ads. Blank lines, lines starting with `#`, and Markdown code fences are ignored. JSON is also accepted:

```
{"ads":[{"start":"00:00:00.000","end":"00:00:42.500"}]}
```

Anything else is rejected with the line number of the problem.

## Feed server and access

- The server listens on `0.0.0.0:8737` by default, so phones on the same network can reach it. Set the listen address to `127.0.0.1` in Options to allow only this PC. Changes take effect after restarting the app.
- With **Require feed token** on (the default), each show has its own random token, and the feed and episode links only work with `?token=...` at the end. The link shown under **Feed link for your podcast app** already includes it. Treat that link like a password.
- Set **PC address for phone** in Options (for example `192.168.1.20`) so the displayed feed link is ready to paste. The links inside a feed use whatever address your podcast app used to reach it.
- The server speaks plain HTTP. To reach it from outside your home network, use a private VPN such as Tailscale instead of opening a port on your router.
- Windows Firewall will ask whether to allow Podcast Trim on the network the first time it starts. Allow it on private networks.

### Artwork

Each show's feed carries the artwork of the source feed, stamped at the bottom with **TRIMMED** in Impact (white with a black border) so trimmed feeds stand out in your podcast app.

- Show artwork is read from the source feed's `<itunes:image href="...">`, or from its RSS 2.0 `<image><url>` when there is no `itunes:image`.
- Episode artwork is read from each item's `<itunes:image href="...">`, then `<media:thumbnail url="...">`, then an image `<media:content url="...">` (with `medium="image"` or an `image/...` type). Episodes without their own picture inherit the show's badged cover.
- When you add a show or run **Check for new** (and when an episode finishes cutting), Podcast Trim downloads the cover, draws the badge with Windows' own `impact.ttf` (no font file is bundled; if Impact or a source cover is missing, it falls back to the unbadged URL), caches the result in `shows/<id>/art/`, and serves it from `/art/<show-id>/<hash>.jpg`. Episodes whose URL matches the show cover reuse the show's cached file.
- Shows added before this version get their badged cover the next time **Check for new** runs. Refresh the feed in AntennaPod afterwards; AntennaPod may keep showing an earlier cached cover until its image cache updates.

## Audio format

Trimmed episodes are Ogg Opus (`.opus`, encoded with libopus, variable bitrate). With **Opus bitrate** and **Channels** set to Auto (the defaults), both are picked from the original with ffprobe.

**Channels.** A mono source is encoded mono. For a stereo source, three 10-second samples (at 15%, 50% and 85% of the episode) are checked: if the difference between the channels (L-R) is at least 30 dB quieter than their sum (L+R), the two channels are the same and the episode is encoded mono. Real stereo is usually only 6 to 20 dB quieter; mono saved as stereo is 40 dB or more. Channels can also be set to Mono or Stereo.

**Bitrate.** Auto follows the source, then stays at or above 96 kbps stereo and 64 kbps mono. Those floors are there so the file still sounds all right when a podcast app plays it at 2× or faster. Above 128 kbps the rate steps up with the source.

| Source | Stereo Opus bitrate |
| --- | --- |
| MP3/WMA | ≤128 → 96k, 129–192 → 128k, 193–256 → 160k, 257+ → 192k |
| AAC/Vorbis | ≤128 → 96k, 129–192 → 128k, 193+ → 160k |
| AC-3 | ≤192 → 128k, 193–384 → 160k, 385+ → 192k |
| Lossless, DTS | 192k |
| Opus | its own bitrate, rounded up to the next tier and then up to the floor (cutting always re-encodes, so it can't be copied) |

When the channels match, the file is mono at about 60% of the stereo rate, and never under 64k:

| Stereo | 96k | 128k | 160k | 192k |
| --- | --- | --- | --- | --- |
| Mono | 64k | 80k | 96k | 128k |

Details shows the result, for example `Source mp3 55 kbps stereo (identical channels) → Opus 64 kbps mono (Auto)`. A fixed bitrate (6 to 256 kbit/s) can be entered instead of Auto. A typed number is used as entered, including one under the floor. Settings from older versions with the **Mono** checkbox ticked become Channels: Mono. Feeds list them with the MIME type `audio/ogg`, the registered type for Ogg Opus files (RFC 7845). AntennaPod plays them through its built-in player (ExoPlayer) on Android 5 and later.

## Run

Podcast Trim needs these programs. It finds them the way `configuration.conf` says (below), so they can sit next to `Podcast Trim.exe`, in a folder inside it, on PATH, or anywhere else you point to.

| File | From |
| --- | --- |
| `ffmpeg.exe`, `ffprobe.exe` | FFmpeg, for example a [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) build. Its unzipped folder can be dropped in as is, since `auto` also looks in `bin`. |
| `whisper-cli.exe`, `whisper.dll`, `ggml.dll`, `ggml-base.dll`, `ggml-cpu-*.dll` | the `Release` folder of `whisper-bin-x64.zip` from the [whisper.cpp releases](https://github.com/ggml-org/whisper.cpp/releases). The DLLs must stay in the same folder as `whisper-cli.exe`. |
| one or more `ggml-*.bin` models | [whisper.cpp models](https://huggingface.co/ggerganov/whisper.cpp/tree/main), for example `ggml-base.en.bin` |

For example:

```
Podcast Trim.exe
configuration.conf
ffmpeg-9.0.2-essentials_build\bin\ffmpeg.exe, ffprobe.exe
whisper\whisper-cli.exe and its DLLs
models\ggml-base.en.bin
```

1. Put `Podcast Trim.exe` in a folder and the programs above next to it or in folders inside it.
2. Start `Podcast Trim.exe`. If anything can't be found, the status line says so and Details lists each missing file with the `configuration.conf` line it came from. Transcribing and cutting stay unavailable until it is fixed.
3. If more than one model is found, press **Options**, open the **Whisper model** list and pick one, and press **Save**. Larger models are more accurate and slower on the CPU. `base.en` or `small.en` is a reasonable start for English shows.

### configuration.conf

On first start Podcast Trim writes `configuration.conf` next to `Podcast Trim.exe`, with comments explaining each line. Edit it with any text editor while the app is closed. The layout is the same in all oiuy-retro Windows apps.

```
[tools]
ffmpeg = auto
ffprobe = path
whisper-cli = D:\Apps\whisper\whisper-cli.exe
whisper-model = auto

[folders]
export = E:\Podcasts

[episodes]
new-on-add = 1
queue-after-refresh = off

[prompt]
bulk-size = 3
```

- `auto` looks next to `Podcast Trim.exe`, then in each folder directly inside it, then in a `bin` folder inside each of those, then on PATH. A missing line means `auto`.
- `path` looks only on PATH.
- Anything else is a file, or a folder holding it. Relative paths start from the folder `Podcast Trim.exe` is in, and `%VARIABLES%` such as `%USERPROFILE%` are expanded. If the file isn't there, the app says which line to fix instead of looking elsewhere.
- `whisper-model = auto` lists every `ggml-*.bin` found the `auto` way in Options. A file path uses that model only.
- `[folders]` holds the folder each folder picker last used. The app rewrites only that line, so your comments and other edits stay. A remembered folder that no longer exists (for example an unplugged drive) opens at its nearest parent that still exists.
- `[window]` holds the window's position, size and whether it was maximized (`x`, `y`, `width`, `height` in screen pixels, `maximized = yes` or `no`). The app writes it when it closes, after reading the file again so edits made while it was open stay. Delete the section to open centred at the default size. A saved position that is off every screen (for example on a monitor that is no longer connected) is moved back onto the nearest one.
- `[episodes] new-on-add` is how many of a newly added show's newest episodes are listed as NEW (default 1). `[prompt] bulk-size` is the most episodes one bulk AI prompt holds (default 3, 1 to 20). `[episodes] queue-after-refresh = on` queues every NEW episode after each Check for new (default `off`; `on`, `yes`, `true` and `1` mean on). A missing or invalid value means the default. All three can also be set in Options.
- If the folder `Podcast Trim.exe` is in can't be written to (for example under Program Files), the file is read from there and changes are saved to `%AppData%\Podcast Trim\configuration.conf` instead.
- Unknown lines and sections are ignored.

Settings, the show list, and episode records are stored in `%AppData%\Podcast Trim`. Set the `PODCAST_TRIM_DATA` environment variable to use another folder.

Tested with FFmpeg `9.0.2-essentials_build` (Gyan) and whisper.cpp `b5454` (`whisper-bin-x64.zip`) with the `ggml-tiny.en.bin` model, under Wine, both with everything next to the exe and with the folder layout shown above.

## Build

The crate builds for `x86_64-pc-windows-gnu` by default (`.cargo/config.toml`). From Linux this needs the MinGW-w64 toolchain (`x86_64-w64-mingw32-gcc` and `x86_64-w64-mingw32-windres`).

```
cargo build --release
cp target/x86_64-pc-windows-gnu/release/podcast-trim.exe "dist/Podcast Trim.exe"
```

Release builds link the C runtime statically:

```
RUSTFLAGS="-C target-feature=+crt-static" cargo build --release
```

Tests run the Windows build under Wine (the runner set in `.cargo/config.toml`), or natively on Linux:

```
cargo test
cargo test --target x86_64-unknown-linux-gnu --lib
cargo clippy --all-targets
```

`tests/e2e.rs` runs the whole download, transcribe, cut, deliver, and regenerate cycle with the real tools when `PT_TOOLS_DIR` (a folder laid out like the app folder, found the `auto` way) and `PT_SAMPLE` (a short audio file, such as whisper.cpp's `samples/jfk.mp3`) are set. Otherwise it is skipped.

## Look

The window copies the general look of late-1990s game dialogs: olive panels, light text with khaki for the active tab and checked options, a mustard selection bar, 1-pixel light and dark bevels, and the app's own caption bar, tabs, buttons, and scroll bars. It is drawn with plain Win32 and GDI. Text uses Tahoma, which ships with Windows, at 13 pixels without smoothing. The progress bar copies the segmented bar of the game's loading dialog. The window can be resized from any edge or the grip in its bottom-right corner, down to 900 by 600 pixels, and maximized with the caption button or by double-clicking the caption. The lists and text boxes grow with it and the buttons stay with their boxes. No game assets are included.

## License

[MIT](LICENSE) for this program. Companion tools keep their own licenses; see [THIRD_PARTY.md](THIRD_PARTY.md).
