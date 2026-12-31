<p align="center">
  <img src="docs/screenshots/banner.png?v=3" alt="SimpleClip, instant replay for Windows. Why go extra, when you can go simple." width="100%">
</p>

<p align="center">
  <a href="https://github.com/whoevenisxeno/simpleclip-windows/releases/latest"><img src="https://img.shields.io/github/v/release/whoevenisxeno/simpleclip-windows?label=download&color=1f6bff&style=for-the-badge" alt="Download the latest release"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-101013?style=for-the-badge" alt="Windows 10 and 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-101013?style=for-the-badge" alt="MIT licence"></a>
</p>

<p align="center">
  SimpleClip keeps the last moments of your screen in memory.<br>
  Something good happens, you press <kbd>Alt</kbd> + <kbd>F10</kbd>, and it is an MP4.<br>
  No record button, no account, nothing uploaded.
</p>

<p align="center">
  <a href="#install"><b>Install</b></a> &nbsp;·&nbsp;
  <a href="#what-you-get"><b>Features</b></a> &nbsp;·&nbsp;
  <a href="#add-ons"><b>Add-ons</b></a> &nbsp;·&nbsp;
  <a href="#build-from-source"><b>Build</b></a> &nbsp;·&nbsp;
  <a href="CHANGELOG.md"><b>Changelog</b></a>
</p>

<br>

<p align="center"><img src="docs/screenshots/home.png" alt="Home: how full the buffer is, the save button and recent clips" width="860"></p>

## How it works

| 1. It runs quietly | 2. Something happens | 3. You have the clip |
|---|---|---|
| A small service holds the last 15 seconds to 5 minutes of your screen and sound, encoded on the GPU, in RAM. | Press <kbd>Alt</kbd> + <kbd>F10</kbd> in any game. Nothing had to be started first. | An MP4 named after the game lands in your clips folder, and a card tells you it worked. |

<p align="center"><img src="docs/screenshots/save-card.png" alt="The save card: detailed, minimal, and the one for a failed save" width="860"></p>

The mint tick means saved. The red cross means it did not work, and the card says why and what to do. The card can go in any corner or the center, be one line, or be off. The save
sound is a camera shutter, SimpleClip's own three rising notes, or your own WAV file.

## What you get

### A library that sorts itself

Clips are grouped by game, date, folder or the bookmarks you make, with previews, lengths and
search. Rename, move, bookmark and add notes without leaving the app.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/clips.png" alt="Clips grouped by game"></td>
    <td width="50%"><img src="docs/screenshots/details.png" alt="Details panel beside the gallery"></td>
  </tr>
  <tr>
    <td align="center">Every clip, grouped by game</td>
    <td align="center">Details open beside the gallery</td>
  </tr>
</table>

### A real editor, built in

Split at the playhead, delete any piece, drag the edges, undo as far back as you like. Give each
piece its own speed from 0.25x to 4x with the pitch kept, change volume, fade in and out, crop to
16:9, 9:16, 1:1, 4:5, 21:9 or any shape, rotate and flip. The preview plays every change as you
make it. Put text on the picture for as long as you like, save any frame as a picture, and see the
sound on the timeline so you can find the moment.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/editor.png" alt="Editor with a split timeline and speed controls"></td>
    <td width="50%"><img src="docs/screenshots/crop.png" alt="Editor cropping a clip to a square"></td>
  </tr>
  <tr>
    <td align="center">Cut, split, speed up, slow down</td>
    <td align="center">Reframe for any shape</td>
  </tr>
</table>

Save as a new clip, or replace the original (which goes to the Recycle Bin). Edits are re-encoded
so cuts are frame accurate. A plain trim can also be done as an instant lossless cut.

### Made to be shared

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/compress.png" alt="Compress for Discord dialog"></td>
    <td width="50%" valign="middle">
      <b>Compress for Discord</b> makes a copy that fits 8, 10, 20, 25, 50, 100 or 500 MB, or any
      size from 1 to 500 MB, scaling down only as far as it must. Cap the resolution or frame rate,
      or drop the sound, and see what you will get before you start.<br><br>
      <b>Copy file</b> puts the clip on the clipboard, so pasting into a chat attaches it.<br><br>
      Compressed and edited copies get their own sections, so they never clutter your clips.
    </td>
  </tr>
</table>

### Yours to colour

Black by default, with **Auto** (follows Windows light and dark) and ten more themes. Add any
accent colour on top: the buttons, the sidebar and the C in the logo follow it.

<p align="center"><img src="docs/screenshots/themes.png" alt="SimpleClip in black, light, a pink accent and the Sand theme" width="860"></p>

### Set it once

<table>
  <tr>
    <td width="33%"><img src="docs/screenshots/setup.png" alt="Setup guide"></td>
    <td width="33%"><img src="docs/screenshots/hotkeys.png" alt="Hotkey settings"></td>
    <td width="33%"><img src="docs/screenshots/bookmarks.png" alt="Bookmark manager"></td>
  </tr>
  <tr>
    <td align="center">A short setup guide</td>
    <td align="center">Up to 12 shortcuts of your own</td>
    <td align="center">Bookmarks you name and colour</td>
  </tr>
</table>

### Everything else

| | |
|---|---|
| **Hardware encoding** | NVENC, AMF or QuickSync, then Media Foundation. The first that works. Software x264 is only in a GPL build you make yourself. |
| **Light on your PC** | On AMD and NVIDIA cards the picture never leaves the graphics card. HEVC makes clips smaller still. A still screen is barely encoded, and it can record only while a game is open. |
| **Audio** | Game and app sound plus an optional microphone, mixed or on its own track, with a sound timing control. |
| **Hotkeys** | <kbd>Alt</kbd>+<kbd>F10</kbd> save, <kbd>Alt</kbd>+<kbd>F9</kbd> screenshot, <kbd>Alt</kbd>+<kbd>F8</kbd> open or minimise. Any key works, the backtick included. |
| **Frame rates** | 30, 60, 120, 144, 165 and 240. |
| **Presets** | Balanced, Light, Sharp and your own. |
| **Your stats** | Clips saved, space used, day streak, last 14 days and top games, counted on your PC. |
| **Storage warning** | Home tells you when your clips pass the size you choose. It never deletes anything. |
| **Duplicate cleanup** | Finds extra versions of a clip and shows exactly what stays before anything moves to the Recycle Bin. |
| **More clip folders** | Add as many extra folders to your library as you like. |
| **Discord status** | While you are in a game, your profile can show "Clipping <game> with SimpleClip", with the game's picture. Only games, through the Discord app on your PC, and you can turn it off. |
| **Updates** | The app checks GitHub, shows the changelog, and updates in place. You can turn the check off. |
| **Tray, autostart, `sc`** | A tray icon, start with Windows, and a command line tool. Optional at install. |

## Add-ons

Optional extras from Settings > Add-ons. None of them are in the installer, nothing is installed
until you choose it, each download is checked against its checksum, and they update on their own.

<table>
  <tr>
    <td width="46%"><img src="docs/screenshots/addons.png" alt="Add-on settings with the key overlay"></td>
    <td valign="top">
      <b>Clip that</b><br>Say "simple clip that", or your own phrase, and it saves. Works offline with Windows speech recognition.<br><br>
      <b>Key overlay</b><br>Adds the keys and mouse buttons you press to your clips, without putting anything on your screen. Keys on the layout you pick show in the clip, passwords included, so choose a small layout. Nothing is sent.<br><br>
      <b>Game events</b> (experimental)<br>Saves a clip on a multi-kill in Rainbow Six Siege, Counter-Strike 2, Dota 2 or League of Legends.<br><br>
      <b>Clip sharing</b><br>Send clips straight to a friend, or keep them in a vault on your own server. It connects your PC to others, so read <a href="addons/share/SECURITY.md">its security notes</a> first.<br><br>
      <b>Meme captions</b><br>Big top and bottom text on a copy of a clip.<br><br>
      <b>Clip roulette</b><br>One button, one random old clip.
    </td>
  </tr>
</table>

Transcripts, which writes down what is said in your clips on your own PC, is not in that list: it is
only here as source, and you [build it yourself](addons/transcribe/README.md) with a speech model you download.

You can write your own: see [docs/ADDONS.md](docs/ADDONS.md).

## Install

1. Download `SimpleClip-<version>-Setup.exe` from the [latest release](https://github.com/whoevenisxeno/simpleclip-windows/releases/latest).
2. Run it. It installs for your user only and does not ask for administrator rights.
3. Follow the setup guide, then press <kbd>Alt</kbd> + <kbd>F10</kbd> whenever something is worth keeping.

SimpleClip is not code signed, so Windows SmartScreen may warn you the first time. There is also a
plain zip if you would rather not install anything: unpack it and run `scd.exe` (the background
service), then `sc-gui.exe` (the app). Uninstall from Windows Settings, Apps: your clips stay.

| What | Where |
|---|---|
| Clips | `Videos\SimpleClip`, a folder per day. Settings can make it per game, or one folder |
| Settings | `%APPDATA%\SimpleClip\config\config.toml` |
| Bookmarks and notes | `%APPDATA%\SimpleClip\data\library.json` |
| Logs | `%LOCALAPPDATA%\SimpleClip\data\logs` |

## Reference

<details>
<summary><b>The command line</b></summary>

The `sc` command talks to the running service. Example output:

```
> sc status
state:     Active
buffer:    30s (98% full)
monitor:   captured display (1920x1080)
encoder:   Amf
daemon:    v9.0.0

> sc save
saved C:\Users\you\Videos\SimpleClip\2026-10-19\sc-rainbowsix-20261019-182103.mp4 (11.9s)

> sc screenshot
saved C:\Users\you\Videos\SimpleClip\2026-10-19\sc-rainbowsix-20261019.png (0.0s)

> sc trim <clip> --start 2 --end 6
saved ...\sc-rainbowsix-20261019-182103-trim.mp4 (4.0s)

> sc compress <clip> --mb 4
saved ...\sample-4mb.mp4 (15.9s)
```

`sc compress` also takes `--height 720`, `--fps 30` and `--mute`. Other commands: `pause`,
`resume`, `quit`, `monitors`, `audio-devices`, `thumbnail`, `test-notification`.

</details>

<details>
<summary><b>Default config</b></summary>

What a fresh install writes, printed by the code itself. Comments added by hand.

```toml
[capture]
monitor-id = ""
show-cursor = true
target-fps = 60
fullscreen-fallback = "auto"   # off on NVIDIA cards. Or on, off

[audio]
desktop-enabled = true
desktop-device = ""
mic-enabled = true
tracks = "mixed"
desktop-volume = 100          # percent, 0 to 200
mic-volume = 100
sync-offset-ms = 0            # moves the sound later (plus) or earlier (minus), up to 2000

[buffer]
replay-duration-secs = 30
ram-cap-mb = 2048

[encode]
codec = "h264"
bitrate-kbps = 8000
gop-frames = 120
gpu-convert = true

[save]
library-folders = []
filename-template = "sc-{app}-{date}"
folder-policy = "per-day"
warn-at-gb = 50

[hotkeys]
save = "ALT+F10"
screenshot = "ALT+F9"
open = "ALT+F8"                # empty turns it off
extra = []                     # [[hotkeys.extra]] keys, action, secs

[general]
update-check = true
save-sound = true
update-sound = true
save-sound-style = "shutter"   # or "stack"
# save-sound-file = 'C:\path\to\your.wav'
popup-style = "detailed"       # or "minimal"
popup-position = "top-right"   # top-left, bottom-right, bottom-left, center
popup-animation = true
star-prompt-done = false
theme = "system"               # SimpleClip black. Or auto, midnight, graphite, ember, forest,
                               # violet, rose, ocean, daylight, sand, mint
# accent = "#8b5cf6"           # optional accent colour over any theme
share-prompt = true
discord-presence = true
notify = true
games-only = false             # record only while a game is open
extra-games = []
autostart = true
setup-complete = false
debug-logging = false

[events]                       # the optional game events add-on
enabled = false
cs2 = true
league = true
r6 = true
dota2 = true
min-kills = 2                  # 1 to 5
save-secs = 20
test-mode = false

[addons]
auto-update = true
```

</details>

<details>
<summary><b>Typical numbers</b></summary>

At the defaults (1920x1080, 60 fps, 8 Mbps H.264) a 30 second buffer fills in 30 seconds, a save
takes about a tenth of a second, and a clip is about 60 MB per minute of video. With HEVC it is
about 40 MB or less.

Recording cost on one AMD test PC, 1280x800 at 60 fps, measured on the background service:

| | One processor core | Memory |
|---|---|---|
| 8.0.1, H.264 | 28.5% | 192 MB |
| 8.1.0, H.264 | 1.5% | 148 MB |
| 8.1.0, HEVC | 1.6% | 97 MB |

The video encoder on the graphics card does the same work in all three (about 8%).

While the screen is not changing it is encoded only twice a second, so on a still desktop the
video encoder is close to idle. With **Record only while a game is open** (Settings, Capture)
it rests entirely until a game starts.

</details>

## Things that are not finished

Being straight about this so you don't hit it by surprise:

- **MP4 with H.264 or HEVC only.** Edited and compressed copies are always H.264.
- **Quick trims and `sc trim` cut on keyframes.** With the default 2 second keyframe spacing at
  60 fps, cuts can land up to about 2 seconds early. The editor avoids this because it re-encodes.
- **Several audio tracks are mixed into one when you save an edit.**
- **Games in true exclusive fullscreen** can freeze Windows Graphics Capture. SimpleClip notices
  after about a second and records through Desktop Duplication until the game lets go. A pointer
  drawn by Windows is not in that picture (a game's own pointer is). Tested with a test program at
  30 fps, not yet with a real game. It is off by default on NVIDIA cards, where it can hide the
  game's cursor; turn it on in Settings, Capture.
- **Only the AMD (AMF) encoder path has been tested.** The NVENC and QuickSync paths are written
  but have not been run on real hardware. QuickSync does not record on the card; it takes the
  older route through memory.
- **No code signing**, as above.

## Build from source

You need Rust (stable), the Visual Studio Build Tools with the C++ workload, LLVM (for bindgen),
and a shared FFmpeg 8.1 development build (`bin`, `lib`, `include`). The build script can fetch
what is missing:

```powershell
git clone https://github.com/whoevenisxeno/simpleclip-windows
cd simpleclip-windows
.\packaging\windows\build.ps1 -InstallDeps
```

That produces `dist\SimpleClip` (portable folder), a zip, and `Setup.exe` if Inno Setup is
installed. The default build links an LGPL FFmpeg. If you already have FFmpeg, set `FFMPEG_DIR` to
it. More detail is in [packaging/windows](packaging/windows/README.md).

```powershell
cargo clippy --workspace --all-targets
cargo test --workspace
```

| Crate | What it is |
|---|---|
| `sc-core` | config, the IPC messages, the ring buffer, the logo |
| `sc-capture` | Windows Graphics Capture video and WASAPI audio |
| `sc-ffmpeg` | encoders, muxing, edit rendering, trim, thumbnails |
| `scd` | the background service: pipeline, tray, hotkeys, save card, IPC server |
| `sc` | the command line client |
| `sc-gui` | the app (egui) |
| `sc-events` | the Game events add-on |
| `sc-voice` | the Clip that add-on |
| `sc-roulette` | the Clip roulette add-on |
| `sc-meme` | the Meme captions add-on |
| `sc-keys` | the Key overlay add-on |

Clip sharing, transcripts and the starter add-on are workspaces of their own in `addons`.

The service and the clients talk over a named pipe using one JSON message per line. Design notes
are in [ARCHITECTURE.md](ARCHITECTURE.md) and [docs/DECISIONS.md](docs/DECISIONS.md).

## Credits and licence

SimpleClip began as a fork of my own Linux version. This one is Windows only. MIT licence, see [LICENSE](LICENSE). FFmpeg is a separate project
under its own licence, and the installer ships its licence text next to the binaries. The Geist
typeface is under the SIL Open Font License.

<sub>Screenshots come from the app's own screenshot mode, with drawn stand-in footage and made-up
clip names.</sub>
