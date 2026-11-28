<p align="center"><img src="assets/icon-256.png" alt="SimpleClip" width="112"></p>

# SimpleClip for Windows

SimpleClip keeps the last 30 seconds (or 15 s, 45 s, 1 min, 2 min, 5 min) of your screen in memory. When
something good happens you press a hotkey and those seconds are written to an MP4. There is no
record button and nothing to start before you play.

I started this as a Linux tool and then wanted the same thing on Windows, so this repo is
the Windows version: a background service, a small app for browsing and editing clips, and an
installer. I'm not trying to replace ShadowPlay or Medal. I wanted something small that does one
job and does not need an account.


## What it does

- **Always-on replay buffer.** Windows Graphics Capture for video, WASAPI for sound, encoded on the
  GPU the whole time and kept in RAM.
- **Hotkeys.** `Alt+F10` saves a clip, `Alt+F9` saves a screenshot, `Alt+F8` brings the SimpleClip window up (press it again to minimise it). All three can be changed in Settings, and any key can be used, the backtick included. Settings > Hotkeys also lets you add up to 12 shortcuts of your own, each doing something you pick: save the last 10 seconds to 5 minutes, take a screenshot, pause or resume, open SimpleClip, or open the clips folder.
- **Hardware encoding.** It tries NVENC (NVIDIA), AMF (AMD), QuickSync (Intel), then software x264,
  then Media Foundation, and uses the first one that works.
- **Audio.** Game and app sound, plus an optional microphone. The mic can be mixed into one track
  or kept on its own track so you can edit your voice separately. Sound and picture are kept on the
  same clock, and Settings > Sound > Sound timing moves the sound earlier or later if your setup
  needs it. In the editor, Sound timing fixes a clip that was already saved out of sync.
- **Save card.** A small card slides in when a clip is saved, with its size, resolution, frame rate
  and encoder, or a minimal one-line version if you prefer. You choose the corner (or the center),
  whether it slides, and the sound (a camera shutter by default, or your own WAV file, or none).
- **Discord status.** While SimpleClip is recording and you are in a game, your Discord profile shows
  the game and how long you have been playing and clipping. Only games: a browser, the desktop or any
  other program shows nothing. A game is recognised by its store folder (Steam, Epic, GOG, Riot,
  Ubisoft, Xbox, EA, Rockstar), by being a well-known title, or by running in exclusive full screen.
  It goes through the Discord app on your PC, not over the network from SimpleClip, and it is on by
  default. Turn it off in Settings > System.
- **Clip gallery.** Previews, search, and grouping by game, date, folder or bookmark.
- **Your stats.** Scroll down on Home for clips saved, screenshots, space used, your day streak, a
  chart of the last 14 days, your top games, your busiest day and the time you usually clip. Its
  heading peeks in at the bottom of the window. Everything is counted from the files in your clips
  folder, on your PC.
- **Rename, folders, bookmarks, notes.** All inside the app. Bookmarks are labels you create and
  colour yourself. Nothing is ever bookmarked automatically.
- **Edit with a live player and a timeline.** Open a clip and cut it exactly where you want. Split
  it at the playhead, delete any piece (so you can remove a section from the middle), drag the edges
  of a piece, and undo or redo as far back as you like. A strip of pictures shows the whole clip, and
  the player skips the parts you cut. Then add what you need: a speed for each piece from 0.25x to
  4x (slow motion on just the highlight, with the pitch kept), volume or mute, fade in and fade out,
  crop to any shape or to 16:9, 9:16, 1:1, 4:5 or 21:9, and turn or flip the picture. The preview
  plays every change as you make it. Press Save (or Ctrl+S) to save it as a new clip, or replace the
  original (it goes to the Recycle Bin, not deleted for good). Edits are re-encoded so cuts are frame
  accurate. A plain trim can still be done as an instant lossless cut, which snaps to the nearest
  earlier keyframe.
- **Edited clips stay separate.** They get their own view and a small badge, and they are left out
  of the normal clip list and the Recent row on Home. You can also send them to a folder of your
  choice.
- **Share a clip.** "Copy file" puts the clip on the clipboard, so pasting into Discord or a
  chat attaches it. "Compress for Discord" makes a smaller copy that fits 8, 10, 20, 25, 50, 100 or 500
  MB, or any size from 1 to 500 MB, scaling the picture down only as far as it must. You can also
  cap the resolution (1080p down to 360p), cap the frame rate (60, 30 or 24) and leave the sound out,
  and the dialog says what the result will be before you start. The original stays. Right after you
  save an edit, a
  prompt offers both, and once a clip is compressed it offers to copy that file. Compressed copies
  get their own Compressed section next to Edited, so they never clutter your clips.
- **Presets.** Three built in (Balanced, Light, Sharp) and your own. A preset holds the frame rate,
  quality, sound and replay length, and nothing about your displays, devices, folders or theme.
- **Themes.** Ten colour themes plus the default, which follows Windows light and dark. You pick one
  in the setup guide and can change it, and add an accent colour, in Settings.
- **Frame rates** of 30, 60, 120, 144, 165 and 240.
- **Settings in tabs.** Capture, Sound, Quality, Storage, Hotkeys, Save card, Look and System, with a search box that finds any setting and a badge that shows when your changes are saved.
- **Screen picker.** Choose which display to record from live pictures of your screens, in Settings and in the setup guide.
- **Last opened ring.** The clip you opened last gets a soft ring, so you do not lose your place in a long list.
- **Duplicate cleanup.** One button in Settings > Storage finds the extra versions of a clip (original, trimmed, compressed), shows you exactly what stays and what goes and how much space it frees, and only then moves the rest to the Recycle Bin.
- **More clip folders.** Settings > Storage > Other clip folders adds as many extra folders as you like to your library. Their clips show up in Clips, on Home and in your stats, but new clips always save to your own clips folder.
- **Tray icon, start with Windows, `sc` on your PATH.** All optional at install time.
- **Add-ons.** Optional extras in Settings > Add-ons, a small shop that is separate from SimpleClip itself. Nothing is installed until you choose it, and none of it is in the installer. Add-ons have their own versions and update on their own, without a SimpleClip update (you can turn that off). Each download is checked against its checksum before it is installed. Add-ons can have their own settings and their own buttons on Home, in Clips or on a clip, and can ask you for a bit of text first.
- **Add-on pages and your own add-ons.** An add-on can have its own page under Clips and ask the app to do things. See [docs/ADDONS.md](docs/ADDONS.md).
- **Clip sharing (add-on).** Send clips straight to a friend, or keep them in a vault on your own server. It connects your PC to others, so read [its security notes](addons/share/SECURITY.md) first.
- **Clip that (add-on).** Say "simple clip that", or a phrase you pick yourself in its settings (with "hey", "okay" or "yo" in front if you like), and it saves a clip. It beeps and shows a "Saving clip" card first, then saves 2 seconds later, so the clip ends with you calling it. It uses Windows speech recognition, so it works offline. Settings for the phrase, the clip length, the card, the beep, and how strict it listens. Clips it saves get a small "Clip that" tag in Clips.
- **Clip roulette (add-on).** A big, colourful button that floats in the corner of Clips. It picks a random clip, old ones more often, scrolls to it and makes it glow. Nostalgia or trauma.
- **Meme captions (add-on).** Open a clip, press Meme captions, type the top and bottom text, and it makes a copy of the clip with big white Impact text and a black outline, like a classic meme. The copy is saved next to the clip as `<name>-meme.mp4` and plays right away.
- **Key overlay (add-on).** Adds the keys and mouse buttons you press to your clips, right after each one is saved, without putting anything on your screen. WASD, arrows or a full keyboard, in a dark, light or neon look, with size and opacity. You place it by dragging its preview on a mini screen in Settings > Add-ons. By default it only counts keys pressed while a game is open, and it can also show live on screen if you want. It only remembers the keys on its layout for the last 30 minutes, in memory: nothing you type is saved, logged or sent anywhere.
- **Game events (add-on).** Off by default and not installed with SimpleClip. In Settings > Add-ons, Turn on asks first, then downloads it, verifies it and runs it in the background. It saves a clip by itself on a multi-kill in Rainbow Six Siege, Counter-Strike 2, Dota 2 or League of Legends, with a switch per game, the smallest streak and the clip length, and a test mode that only shows a notification instead of saving. Rainbow Six Siege is read from the kill feed on screen (Windows text recognition, looking only for your own kills), the others use the games' own feeds. Experimental. Remove deletes it again.
- **Update alerts.** Every 6 minutes it checks for a new version and, as long as one is waiting, shows a card each time. The chime plays once per version. A small refresh button next to the version in the bottom left corner checks right away.
- **Updates from inside the app.** SimpleClip checks GitHub for a newer release. When there is one,
  an "Update available" button appears at the top right, shows the changelog, and updates in place
  when you click Update now: it downloads a small package, checks it, and swaps only the changed
  files, with no reinstall. You can turn the check off in Settings. See
  [CHANGELOG.md](CHANGELOG.md) for what changed in each version.

## Screenshots

<details>
<summary><b>Show screenshots</b></summary>

![Home screen](docs/screenshots/home-dark.png)

These screenshots come from the app's own test mode, using a throwaway library of sample footage
that I renamed to look like different games. The footage is from one game, the names are made up.

### Clips

Grouped by game (the default):

![Clips grouped by game](docs/screenshots/clips-dark.png)

Grouped by bookmark. The bookmark chip is small on purpose:

![Clips grouped by bookmark](docs/screenshots/clips-bookmarks-dark.png)

Grouped by folder:

![Clips grouped by folder](docs/screenshots/clips-folders-dark.png)

Edited clips only:

![Edited clips view](docs/screenshots/clips-trimmed-dark.png)

### Sharing

After saving an edit, SimpleClip asks what you want to do with it. You can turn the prompt off in
Settings.

![Share prompt after an edit](docs/screenshots/share-prompt.png)

Compressed copies are listed apart from your clips, next to the Edited ones:

![Compressed clips](docs/screenshots/clips-compressed.png)

### Themes

The default follows Windows. Pick another in the setup guide or in Settings:

![Choose a look in the setup guide](docs/screenshots/setup-look.png)

![Appearance settings](docs/screenshots/settings-appearance.png)

![Ember theme](docs/screenshots/home-ember.png)

![Sand theme](docs/screenshots/clips-sand.png)

### Clip details

Rename, move to a folder, add bookmarks, write a note:

![Clip details](docs/screenshots/details-actions.png)

The buttons on the left include Copy file and Compress for Discord.

Create and recolour bookmarks:

![Bookmark manager](docs/screenshots/bookmarks-dark.png)

### Edit

![Editor](docs/screenshots/editor-dark.png)

### Settings

![Settings](docs/screenshots/settings-dark.png)

### Save card

The detailed card (the default), and the minimal one:

![Save card](docs/screenshots/save-popup.png)

![Minimal save card](docs/screenshots/save-popup-minimal.png)

Text on the detailed card from a real save:

```
Clip saved
sc-rainbowsix-20261019-182103.mp4
rainbowsix • 12s • 13.9 MB
1920x1080 @ 60 fps • AMD AMF • 9.8 Mbps
Saved in 0.1s • \rainbowsix
```

### First run

A short setup guide appears the first time you open the app.

![Setup guide](docs/screenshots/wizard1-dark.png)

There is also a light theme. It follows your Windows setting.

![Home, light theme](docs/screenshots/home-light.png)


</details>

## Install

Download `SimpleClip-<version>-Setup.exe` from the Releases page and run it. It installs for your
user only, so it does not ask for administrator rights. The installer offers two optional tasks:

- start SimpleClip when you sign in to Windows
- add the `sc` command to your PATH

Uninstalling is done from Windows Settings, Apps. Your clips are never touched by the uninstaller.

There is also a plain zip if you would rather not install anything: unpack it and run `scd.exe`
(the background service), then `sc-gui.exe` (the app).

Clips go to `Videos\SimpleClip`, in a folder per game and then per day by default. Settings are in
`%APPDATA%\SimpleClip\config\config.toml`, the clip library (bookmarks, notes) is in
`%APPDATA%\SimpleClip\data\library.json`, and logs are in `%LOCALAPPDATA%\SimpleClip\data\logs`.

## The command line

The `sc` command talks to the running service. Example output:

```
> sc status
state:     Active
recording: false
buffer:    30s (98% full)
monitor:   captured display (1920x1080)
encoder:   Amf
drift:     0.0 ms
daemon:    v4.0.0

> sc save
saved C:\Users\you\Videos\SimpleClip\rainbowsix\sc-rainbowsix-20261019-182103.mp4 (11.9s)

> sc screenshot
saved C:\Users\you\Videos\SimpleClip\rainbowsix\sc-rainbowsix-20261019.png (0.0s)

> sc trim <clip> --start 2 --end 6
saved ...\sc-rainbowsix-20261019-182103-trim.mp4 (4.0s)

> sc compress <clip> --mb 4
saved ...\sample-4mb.mp4 (15.9s)
```

A 15.5 MB clip compressed with `--mb 4` came out at 3.3 MB, scaled from 1080p to 540p, with its
sound and length unchanged. `sc compress` also takes `--height 720`, `--fps 30` and `--mute`.

Other commands: `pause`, `resume`, `quit`, `monitors`, `audio-devices`, `thumbnail`, `test-notification`.

## Default config

This is what a fresh install writes (printed by the code itself, not typed by hand):

```toml
[capture]
monitor-id = ""
show-cursor = true
target-fps = 60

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
gpu-convert = false

[save]
filename-template = "sc-{app}-{date}"
folder-policy = "per-day"
container = "mp4"
warn-at-gb = 50

[hotkeys]
save = "ALT+F10"
screenshot = "ALT+F9"
open = "ALT+F8"                # brings the SimpleClip window up; empty turns it off

[[hotkeys.extra]]               # optional, repeat for more shortcuts
keys = "CTRL+F1"
action = "save-last"            # or screenshot, toggle-pause, open-app, open-folder
secs = 15                       # only used by save-last

[events]                        # the optional game events add-on
enabled = false
cs2 = true
dota2 = true
r6 = true
league = true
min-kills = 2                   # 1 to 5
test-mode = false               # true shows a notification instead of saving a clip
save-secs = 20

[general]
autostart = true
setup-complete = false
# Notifications (these are the defaults)
popup-style = "detailed"      # or "minimal"
popup-position = "top-right"  # top-left, bottom-right, bottom-left, center
popup-animation = true
theme = "system"           # or midnight, graphite, ember, forest, violet, rose, ocean, daylight, sand, mint
# accent = "#8b5cf6"           # optional accent colour over any theme
save-sound = true
discord-presence = true    # show the game and clipping time on your Discord profile
# save-sound-file = 'C:\path\to\your.wav'
```

## Typical numbers

At the defaults (1920x1080, 60 fps, 8 Mbps H.264) a 30 second buffer fills in 30 seconds, a save takes about a tenth of a second, and a clip is about 60 MB per minute of video. I have not benchmarked CPU or GPU overhead, so I won't put a number on it.

## Things that are not finished

Being straight about this so you don't hit it by surprise:

- **Only H.264 in MP4.** The config has `container` and `codec` fields, but MKV, HEVC and AV1 are
  not implemented yet.
- **`warn-at-gb` and `post_save_hook` are in the config but do nothing.**
- **`ram-cap-mb` is only used to estimate and validate the buffer size**, it is not a hard limit.
- **Quick trims and `sc trim` cut on keyframes.** That is the price of not re-encoding. With the
  default 2 second keyframe spacing at 60 fps, cuts can land up to about 2 seconds early. The editor
  avoids this by default because it re-encodes.
- **In the editor preview, a speed change also changes the pitch of the sound.** The saved clip keeps
  the pitch. Fades, volume, crop, turns and flips show in the preview. Several audio tracks are mixed
  into one when you save an edit.
- **Exclusive-fullscreen games** can capture as black with Windows Graphics Capture. Borderless
  or windowed fullscreen works. This is a Windows limitation, not something I can fix here.
- **Only the AMD (AMF) encoder path has been tested.** The NVENC and QuickSync paths are written
  but have not been run on real hardware.
- **No code signing**, so Windows SmartScreen may warn you the first time you run the installer.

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

Checks:

```powershell
cargo clippy --workspace --all-targets
cargo test --workspace
```

## How it is put together

```
sc-core     config, the IPC messages, the ring buffer
sc-capture  Windows Graphics Capture video and WASAPI audio
sc-ffmpeg   encoders, muxing, edit rendering, trim, thumbnails (FFmpeg through ffmpeg-next)
scd         the background service: pipeline, tray, hotkeys, popup, IPC server
sc          the command line client
sc-gui      the app (egui)
```

The service and the clients talk over a named pipe, `simpleclip.sock`, using one JSON message per
line. The app asks the service for previews, because the service is the one that owns FFmpeg.
Editing runs inside the app itself, so it works even when the service is stopped. Design notes and the reasoning behind choices are in [docs/DECISIONS.md](docs/DECISIONS.md).

## Origin and licence

This began as a fork of my own Linux-first SimpleClip. The Linux code paths are still in the tree
but I have not tested them as part of this work. Licensed under the MIT licence, see
[LICENSE](LICENSE). FFmpeg is a separate project under its own licence, and the installer ships
its licence text next to the binaries.
