# Transcripts

Writes down what is said in every clip, on your own PC. Nothing is sent anywhere.

- It finds new clips by itself, and works through the older ones newest first.
- It does one clip at a time at the lowest priority. It pauses while a game or anything full screen is in front, and carries on a minute later.
- The speech model takes about 1 GB of memory, only while there are clips to do.
- It skips clips longer than 10 minutes and the `ai-edited` folder.
- The Copy transcript button on a clip copies its text.

## Where the text is

`%LOCALAPPDATA%\SimpleClip\data\transcripts\<folder in the library>\<clip file name>.json`, so `waterfox\a.mp4` becomes `waterfox\a.mp4.json`. Clips in an extra library folder are under that folder's name. Of two clips that end up at the same place, only one is written down.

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

Times are seconds from the start of the clip. A clip without speech has no `lines`. When a clip's size no longer matches `bytes`, the add-on does it again. It tries a clip it can't read three times, and lists it in `problems.json` in its own folder.

Deleting, renaming or moving a clip deletes its old transcript. If a whole library folder is missing, such as on an unplugged drive, its transcripts stay. Removing the add-on deletes them all.

## Install it from this folder

Set `FFMPEG_DIR` and `LIBCLANG_PATH` as for SimpleClip itself, then:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File install-local.ps1 -Model <folder of sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8>
```

The script links or copies the model into the add-on's folder. This repository does not include it: it is [sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2](https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2).
