# Decisions

What was chosen and why, newest first.

## D-0010: Windows Graphics Capture, WASAPI and the hardware encoders
- **Video:** `windows-capture`. Windows only delivers a frame when the screen changes, so a pacer
  sends frames at the chosen rate, and far fewer while the screen is still.
- **On the card:** AMD and NVIDIA encoders take the picture straight from the graphics card.
  QuickSync and the software encoders get it through memory.
- **Fullscreen games:** Graphics Capture can freeze in true exclusive fullscreen, so Desktop
  Duplication takes over. Off by default on NVIDIA, where it can hide the game's cursor.
- **Sound:** `wasapi` loopback at 48 kHz stereo. It sends nothing while the PC is silent, so gaps
  are filled with silence to keep sound and picture together.
- **Encoders:** NVENC, AMF, QuickSync, then libx264 (GPL builds only), then Media Foundation. Each
  one is tried by really opening it. AMF ignores `gop_size`, so keyframes are forced.
- **Colour:** BT.709, limited range, and tagged as such, because swscale assumes 601.

## D-0008: `ffmpeg-next`, linked to a shared FFmpeg
Its major version follows FFmpeg's, and it gives access to the raw functions the hardware encoders
need. The FFmpeg libraries ship next to the programs.

## D-0007: IPC is one JSON message per line
Easy to read and to debug, and no schema compiler. Every message carries a version.

## D-0006: `interprocess` for the named pipe
`SC_SOCKET` changes the pipe's name, for tests and for a second copy side by side.

## D-0005: The buffer holds encoded packets and drops whole keyframe groups
Raw 1080p60 is hundreds of MB a second. The front of the buffer is always a keyframe, so a saved
clip starts cleanly. The price is that keyframes have to be close together (2 seconds by default).

## D-0004: One background program, thin clients
`scd` owns recording, the buffer, the hotkeys and the tray icon. `sc`, `sc-gui` and the add-ons only
talk to it, so a crash in one of them cannot stop recording.

## D-0003: egui for the app, no webview
Plain Rust and one program, with no browser engine to ship or keep in memory.

## D-0002: FFmpeg for encoding and MP4, LGPL by default
One dependency covers every hardware encoder, the software fallback and writing the file. Packages
ship an LGPL build. `build.ps1 -Variant gpl` adds libx264 and makes the FFmpeg libraries GPL.
`libobs` was rejected: it is GPL and would mean shipping OBS.

## D-0001: Rust, in one workspace
Memory safety for a program that runs all day, and single-file programs. The crates are listed in
[ARCHITECTURE.md](../ARCHITECTURE.md).
