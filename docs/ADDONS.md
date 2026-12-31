# Making a SimpleClip add-on

An add-on is a folder with a `manifest.json` and a Windows program. It can be
written in any language that builds an `.exe`. SimpleClip does not need to
change or be released again for a new add-on.

Start by copying [`addons/hello`](../addons/hello).

> An add-on is an ordinary program. It runs with the same access to the PC as
> the person using it. There is no sandbox. Only publish and install add-ons
> whose code you trust.

## The manifest

```json
{
  "name": "hello",
  "version": "1.0.0",
  "title": "Hello",
  "about": "One line shown in Settings > Add-ons.",
  "exe": "sc-hello.exe",
  "min_app": "7.2.0",
  "background": false,
  "buttons": [{ "id": "greet", "label": "Say hello", "place": "clip", "icon": "text" }],
  "settings": []
}
```

`name` is 1 to 32 of `a-z 0-9 -`, the same as the folder's name. `exe` is a bare
file name ending in `.exe`. Fields and setting
kinds that an app does not know are ignored, so a newer add-on still loads in an
older app. Set `min_app` when you really need something newer: Settings > Add-ons
then won't install or update it in an older app.

## What you can plug into

| Place | Where it shows | Since |
|---|---|---|
| `home` | a button on Home | 7.0.0 |
| `clips` | a floating button in Clips | 7.1.0 |
| `clip` | a button on a clip | 7.2.0 |
| `sidebar` | an entry under Clips, with a page of your own | 7.7.0 |
| `edited` | a button on the prompt after a clip is edited | 8.8.0 |

Plus:

- `"background": true` runs your program with `--parent <pid> --dir <folder>`
  while SimpleClip's service runs. Exit when that process ends. Switching the
  add-on off, updating or removing it ends your program without warning.
- `settings` draws controls in your card: `toggle`, `choice`, `number`, `text`
  and `place`. Read the values from `settings.json` in your folder.
- `ask` on a button asks for text first.
- `--uninstall` is run before your folder is deleted. Remove anything you made
  elsewhere, within 20 seconds.
- An update replaces your folder and keeps only `settings.json`. Store anything
  else somewhere else.

## Buttons

SimpleClip runs your program with:

```
--button <id> [--clip <path>] [--clips <folder>] [--also <folder>]... [--set key=value]...
```

A `clip` button with `"multi": true` and no `ask` also works on several clips
picked in Clips: each arrives as its own `--clip`, up to 80.

Print one line of JSON and exit: `{"toast":"text"}`, `{"error":"text"}`,
`{"open":"path to a clip"}` or `{}`. `"wait"` on the button gives it longer than
15 seconds, up to 900.

SimpleClip reads your output until it closes. If you start another process that
stays running, first stop it inheriting your output handle, or the button hangs.

An `edited` button is only shown if you want it. After an edit, SimpleClip runs
your program with `--button <id> --ask`: print `{"offer":true}` to show it, or
`{}` not to. Answer within 5 seconds and don't open anything. When it is pressed
it runs like a `clip` button.

## What SimpleClip tells you

Set for every button and page (7.7.0 and later):

| Variable | Value |
|---|---|
| `SC_ADDON_API` | `2` |
| `SC_APP_VERSION` | such as `7.7.0` |
| `SC_CLIPS` | the clip folders, separated by `;` |
| `SC_THEME` | JSON colours as `#rrggbb`: `dark` (true or false), `bg`, `sidebar`, `card`, `card_hi`, `line`, `text`, `text_2`, `text_3`, `accent`, `green`, `red`, `orange` |

SimpleClip's own folder is added to `PATH`, so `sc.exe` and the FFmpeg DLLs are
available.

## What you can ask SimpleClip to do

Write a file into the `host` folder inside your add-on's folder (create it).
Write to a `.tmp` name first, then rename to `.json`, so a half written file is
never read.

| Request | Does |
|---|---|
| `{"do":"toast","text":"Done","warn":false}` | shows a message |
| `{"do":"play","path":"C:\\...\\clip.mp4"}` | plays a clip or screenshot |
| `{"do":"rescan"}` | looks for new clips |
| `{"do":"edit","path":"..."}` | opens a clip in the editor |
| `{"do":"details","path":"..."}` | opens a clip's details |
| `{"do":"compress","path":"..."}` | opens Compress for Discord |
| `{"do":"annotate","path":"...","note":"...","tags":[{"name":"Clutch","color":[48,209,88]}],"game":"Valorant","from":"Marco"}` | gives a clip a note, bookmarks and a game, if nothing is noted on it yet, and where it came from (shown as "From Marco" in its details), if that is not set |
| `{"do":"open-page"}` | opens your sidebar page |
| `{"do":"back"}` | returns to the screen the person was on before your page opened |

The app reads these while it is open. Requests older than 30 seconds are
dropped, unknown ones and those over 16 KB are ignored, a toast is cut at 200
characters and a note at 2000.

To show a status line in your card, and a short badge beside your sidebar entry,
write `status.json`: `{"line":"Open","updated":<unix seconds>}`. Refresh it at
least every 8 seconds or it disappears. The badge shows the first 8 characters.

### Other things you can use

- **The service:** `sc.exe save`, `sc.exe screenshot`, `sc.exe status` and the
  rest, or the named pipe `simpleclip.sock` with one JSON message per line. If
  the `SC_SOCKET` environment variable is set, that is the pipe's name instead:
  a second person signed in to the same PC gets their own.
- **New clips:** `saves.json` in the add-ons folder lists the latest saves.
- **Tags on clips:** write a JSON file `{"path":"...","tag":"..."}` into the
  `clip-tags` folder beside the add-on folders.

## A page of your own

Add a button with `"place": "sidebar"`. When someone opens it, SimpleClip runs:

```
<your exe> --button <id> [--clips <folder>] [--also <folder>]... --host <window handle>
```

Make a window without a title bar, then make it a child of the handle you were
given: set `WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN` and
`WS_EX_NOPARENTNOTIFY`, then call `SetParent`, all within 15 seconds. Draw
whatever you like, with any toolkit. SimpleClip sizes and moves it.

Rules for a good page:

- Keep running when your page is not on screen. SimpleClip moves it out of
  sight, so connections and jobs carry on.
- Take keyboard focus when clicked (`SetFocus`).
- On `WM_CLOSE`, tidy up and exit within 8 seconds.
- If the host window disappears, tidy up and exit.
- Use `SC_THEME` so the page matches.

While your add-on has a page, its `home` button is hidden, and its other buttons
are run with `--hosted`: hand the work to your page and don't open a window.
SimpleClip then switches to the page. Older apps ignore `sidebar` and show your
`home` button, so open a normal window for that.

[`addons/share`](../addons/share) is a full example (`src/app/hosted.rs`).

## What still needs a change to SimpleClip

Drawing inside the built-in screens (Home, Clips, the editor, Settings) beyond
the places above, and changing how recording works.

## Packaging and publishing

The package is a zip with `manifest.json` and the program at its top level. The
shop lists what is in `catalog.json` on this repository's `addons` branch, and
checks each download's SHA-256. See `packaging/addons/build.ps1` and
`publish.ps1`, or `addons/share/package.ps1` for an add-on with its own
workspace.

To try one without publishing, unpack it into
`%LOCALAPPDATA%\SimpleClip\data\addons\<name>\`.
