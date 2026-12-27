# Transcripts

Writes down what is said in every clip, on your own PC. Nothing is sent anywhere.

- New clips are picked up on their own. Older ones are done in the background, newest first.
- It works on one clip at a time at the lowest priority, and stops while a game or anything full screen is in front. It carries on a minute after that.
- The speech model is only in memory (about 1 GB) while there is work.
- Clips longer than 10 minutes and the `ai-edited` folder are skipped.
- **Copy transcript** on a clip copies its text.

## Where the text is

`%LOCALAPPDATA%\SimpleClip\data\transcripts\<folder in the library>\<clip file name>.json`, so `waterfox\a.mp4` becomes `waterfox\a.mp4.json`. Clips in an extra library folder are under that folder's name.

```json
{
  "clip": "C:/Users/me/Videos/SimpleClip/waterfox/a.mp4",
  "bytes": 3182447,
  "seconds": 45.9,
  "model": "parakeet-tdt-0.6b-v3-int8",
  "text": "the whole text",
  "lines": [{ "from": 0.4, "to": 3.1, "text": "in quale", "words": [[0.4, "in"], [0.6, "quale"]] }]
}
```

Times are seconds from the start of the clip. A clip without speech has no `lines`. When a clip's size no longer matches `bytes` it is done again. Clips that could not be read are listed in `problems.json` in the add-on's folder, and are tried three times.

Transcripts stay when a clip or the add-on is removed.

## Install it from this folder

Set `FFMPEG_DIR` and `LIBCLANG_PATH` as for SimpleClip itself, then:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File install-local.ps1 -Model <folder of sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8>
```

The model is linked or copied into the add-on's folder. It is not part of this repository.
