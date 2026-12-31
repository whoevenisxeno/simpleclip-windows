# Architecture

SimpleClip runs on Windows 10 and 11. One background program does the recording, and everything
else is a small program that talks to it. If the app or the command line crashes, recording goes on.

```
  hotkeys, tray icon ─┐
                      ▼
  screen ─▶ encoder ─▶ replay buffer (RAM) ─▶ save ─▶ MP4        scd.exe
  sound ──▶ encoder ─▶ replay buffer (RAM) ───┘
                      ▲
                      │ named pipe, one JSON message per line
        sc.exe, sc-gui.exe, add-ons
```

## Crates

| Crate | What it is |
|-------|------------|
| `sc-core` | config, IPC messages, the replay buffer, folders, clip details, the logo |
| `sc-capture` | the screen (Windows Graphics Capture, Desktop Duplication) and the sound (WASAPI) |
| `sc-ffmpeg` | encoders, MP4 writing, edits, trim, compress, previews |
| `scd` | the background program: recording, hotkeys, tray icon, save card, IPC server, add-on starter |
| `sc` | the command line |
| `sc-gui` | the app: gallery, editor, settings, setup guide, add-ons, updates |
| `sc-events` | add-on: game events |
| `sc-voice` | add-on: Clip that |
| `sc-roulette` | add-on: Clip roulette |
| `sc-meme` | add-on: Meme captions |
| `sc-keys` | add-on: Key overlay |

`addons/hello` (a starter), `addons/share` and `addons/transcribe` are separate Cargo workspaces, so
their dependencies never reach the app. Every add-on is its own program, started by the app or by
`scd`. See [docs/ADDONS.md](docs/ADDONS.md).

## Recording

`crates/scd/src/pipeline.rs` ties it together. On AMD and NVIDIA the picture stays on the graphics
card from capture to encoder. Otherwise it is read into memory, converted and encoded on separate
threads. Each encoder is really opened before it is chosen.

The replay buffer (`crates/sc-core/src/buffer.rs`) holds encoded packets, one buffer per track. The
video buffer always starts at a keyframe, so old video leaves in whole keyframe groups. Saving
takes the packets it needs and writes the file while recording goes on.

`crates/scd/src/watchdog.rs` decides when recording starts, or starts over: a changed setting, a
capture that ended, or no new video for about six seconds. One thread does all the starting, with the
newest settings. While nothing can be recorded, `problem` in the status says why.

## IPC

The pipe is `simpleclip.sock`, or the name in `SC_SOCKET`. When another Windows user on the same PC
already has it, the service takes `simpleclip-<user>.sock` (`ipc::socket_name` finds it). Every message carries a version, a
number and a payload (`crates/sc-core/src/ipc.rs`). Older clients and add-ons keep working, so
messages and fields are only added, never renamed or taken away.

## Files

| What | Where |
|------|-------|
| Settings | `%APPDATA%\SimpleClip\config\config.toml` |
| Bookmarks and notes | `%APPDATA%\SimpleClip\data\library.json` |
| Logs, previews, add-ons | `%LOCALAPPDATA%\SimpleClip\data` |

Settings are reloaded when the file changes. A file that cannot be read is logged and the last good
settings stay in use. With `SC_HOME` set, all of this lives under that folder instead; tests use it.
