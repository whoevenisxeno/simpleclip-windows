# Clip sharing changelog

## 2.14.0 (2026-12-31)

### Changed
- Joining someone new from your vault's "sharing now" list waits for you to confirm the safety code before anything is shared. People you already know reconnect as before.
- The tunnel and the clip player wait for data instead of looking for it hundreds of times a second, so they use less processor.
- Your vault key goes to the vault's home network address only after that machine has just proved it is your vault, also after your PC moved to another network.
- "Always allow" is called the same everywhere, and more kinds of files that run code are marked.
- Damaged settings or a damaged sharing key are kept next to the new file as `NAME.bad`, and the page says so. If the file can't be read for the moment, sharing doesn't start, instead of replacing it.

### Fixed
- An upload survives a lost connection. It keeps trying for a minute and a half and goes on from where it was, also with older vaults.
- Sharing keeps working while SimpleClip is minimised or hidden: requests come in, the 2 hour limit counts and the vault still hears from you. A minimised SimpleClip no longer keeps a processor core busy on the Sharing page.
- Two files with the same name that finish downloading together are both kept.
- Turning sharing off and on again quickly no longer leaves the router port closed or left behind.
- A file preview that failed to load is tried again when you open it again.
- An encrypted PDF is no longer always called password protected. Many open without one.
- Small grey text, coloured labels and file tiles can be read in every theme.
- Sharing through your router keeps working after the PC sleeps, and the invite code follows when the PC gets another network address.
- Turning sharing off no longer closes a router port that another PC on your network has taken. If the port is taken, the page says so.
- A router rule without an end is made only when the router refuses a time limit, not when it is slow to answer.
- Removing the add-on deletes its data even when the router doesn't answer.
- Someone who knows your tunnel's address can no longer make SimpleClip hold large messages in memory before you let them in.
- More invisible characters are removed from the names other people send.

## Vault server 1.9.1

### Fixed
- A sign-in made with a password could count as one made with the key for a moment after it ended, and so change settings.
- Requests that a proxy could read differently are refused.
- A broken mp4 no longer stops previews and clip lengths for everyone.
- An error halfway through sending a clip ends the connection instead of adding text to the clip.
- A settings file that can't be written, such as on a full disk, leaves nothing behind, and the server and an owner command can save at the same time.
- The nightly update no longer writes through a link left in the vault's folder.
- `new-key` also takes away the web page password and ends every sign-in. Before, someone with a leaked key could keep a way in through the web page.
- The proof that a machine is your vault is given only on the home network, never through a tunnel or proxy, so another machine can't pass it on to get your key.
- A piece of an upload that is sent again after a lost connection is recognised instead of refused.
- Copying a big clip no longer makes everyone else wait.
- The nightly update puts the index back only from a complete backup.
- The hourly tidy-up goes on when a file disappears while it runs, and a damaged preview is no longer made again and again.
- The web page no longer tells people who can only watch to add clips to an empty folder.

## 2.13.0

### Added
- Bookmarks while you watch: click one under the clip, or press 1 to 9, to put it on or take it off. "New" makes one on the spot, and "Funny" is always there.
- Chips above the clips show everything with one bookmark, from this folder and the ones below.

### Changed
- The vault opens on its folders, like a file manager. Inside any folder, sort by date, name, size, game or person, either way round.
- Folders show a picture of their newest clip and how much they hold.
- Vault clips start sooner, previews load more at a time, and switching between Shared and My folder shows the last list at once.

### Fixed
- Sound and picture stay together. The picture could fall behind on 1080p60 HEVC clips, so the sound finished first, because only one processor core was decoding. It now uses several. While a clip was loading, the player also counted the wait as sound already played, so the sound ran late and went on after the picture.
- Playing a vault clip again after it ended works. Before, it stopped at once.
- Two quick changes to a clip's bookmarks no longer undo each other.

## 2.12.0

### Added
- Setup has a **Vault web page** section when your vault's web page is on: set, change or remove your password for it, open the page, and sign out every browser at once. The app always uses your key, which can do more than the password. Needs vault server 1.9.0.

## Vault server 1.9.0

### Added
- A web page for the vault, at the vault's own address. Sign in with your vault key and watch, search, download and link to the clips from any browser or phone, in SimpleClip's look. It shows what your key lets you see. Off by default: the owner turns it on with `server.py web-page on` or `deploy.sh --web`. See the server notes and SECURITY.md.
- The owner can give someone a password for the web page with `server.py set-password NAME`. They sign in with their name and that password, for when they don't have the full key at hand.
- Settings on the web page: choose whether a clip stops, repeats or goes on to the next one. Signed in with the key you can also set, change or remove your own password, see and sign out your other devices and, as an admin, allow other kinds of files. A password only lets you watch.
- Tags on the web page: signed in with the key, tap one under a clip you may change to put it on or take it off, or make a new one. Keys 1 to 9 do the same.
- The page opens on the folders. Sort them and the clips by date, name, size, game or person, either way round, or show every clip with one tag.
- The page is made for phones too: menu at the bottom, the phone's own video player, swipe between clips, and it can be added to the home screen.
- The clip list says how long each mp4 and mov runs.

### Fixed
- Running an owner's command such as `status` or `add-user` threw away uploads that were still coming in.

## 2.11.0

### Added
- After you edit a clip, SimpleClip's "Clip saved" prompt offers "Send to vault" when you have a vault. It opens the send sheet with the clip on it. Needs SimpleClip 8.8.0.

### Changed
- A clip that is already compressed is not offered compression again, and is uploaded as it is.

## 2.10.0

### Added
- Clips and files that someone else added since you last looked are tagged "New". The tag goes away once the card has been on your screen for about 3 seconds, without opening it. Folders say how many new things they hold, and so does the switch between Clips and Other files. Your own uploads are never tagged, and what is already in the vault when you update counts as seen. Which ones you have seen is remembered on this PC.
- Drag files and folders onto a folder on the Other files page to move them into it, or onto the path at the top ("Other files > docs") to move them up, like clips. The folder you drop on is outlined first. Dropping a folder on itself or inside itself does nothing.
- A shortcut over your home network. When you are at home, on the same network as the vault, the app talks to the vault directly instead of going out through the tunnel and back, which is many times faster (about 75 MB/s up and 100 MB/s down on a gigabit network, against the tunnel's few MB/s). The vault page shows "Home network, fast" while it is in use. Away from home nothing changes, and it goes back to the tunnel on its own. Before the key is sent to a home-network address, that address has to prove it is your vault. Needs vault server 1.8.0 on the vault's machine and an address for it, see the server notes.
- Uploads use four parts at once, up from three.
- Away from home, downloads of larger clips come in several parts at once.

### Vault server 1.8.0
- `serve --bind 127.0.0.1,192.168.1.50` listens on more than one address, such as the loopback for a tunnel and the machine's home network address. A private address given there is offered to apps as the shortcut above. `deploy.sh --lan-ip 192.168.1.50` sets it up. Over plain HTTP the key and clips can be read by others on that network, so use it on a network you trust.
- The vault has an id and answers a question that only someone who knows the id can answer (`/v1/hello`), so an app can tell it from another machine at the same address before sending its key.
- Faster transfers: the file goes out through the kernel (`sendfile`) and comes in with larger reads.
- A part of a clip carries the checksum and size of the whole, so a download in parts can be checked.

## 2.9.1

### Fixed
- Deleting a folder on the Other files page also deleted the clips inside it, because clips and other files shared the same folders. They are now kept apart: other files live in their own "Other files" folder in the vault (in Shared and in My folder), the Clips page never shows that folder, and the Other files page only shows what is inside it. Files that were put among the clips before this stay listed at the top of the Other files page.
- Clips and other files go to their own pages: dropping or picking something that is not a clip on the Clips page is refused with a pointer to Other files. The Send sheet only offers the folders that belong to what is being sent.
- Deleting a folder now says what goes with it ("Everything in it goes too: 3 clips, 2 folders"), and a clip folder that still holds an older stray file cannot be deleted from the Clips page.
- "Other files" is a reserved folder name on the Clips page.


## 2.9.0

### Added
- Folders in the vault's Other files page. Open a folder, see where you are at the top, make a new one, rename or delete it, and save everything in it to your PC with one button. Each folder says how many files and clips are inside.
- Upload a whole folder (the Upload folder button, or drag a folder onto the page). The folders are made again in the vault, with the same layout. Shortcuts and system files such as desktop.ini are left out, and it says how many files were skipped.
- Far more previews. Pictures (PNG, JPEG, GIF, WebP, BMP, icons) are shown in the page. Music shows its title, artist, album, length and cover (MP3, FLAC, WAV). PDFs show their title, author and page count. Word, Excel and PowerPoint files and OpenDocument files show their title, author, dates, sheets or slides, and the first paragraphs of a Word document. Zips, tars and .gz files list what is inside. CSV files show as a table and JSON is laid out. Programs show their type, when they were built and whether a signature is in the file, without running anything. Anything else shows a dump of its first bytes.
- A warning when the name and the content disagree, such as a program called holiday.txt.
- Other pictures show their small preview on their card.

### Changed
- A picture that SimpleClip did not name (not `sc` or `sc-...`) is no longer taken as a clip. It is an ordinary file: it goes to Other files, is not compressed or checked as a video, and needs the vault to allow other files. Videos are still clips whatever they are called.
- Text previews keep their indentation and read UTF-16 files such as Windows logs.


## 2.8.1

### Fixed
- Clip sharing could use a whole CPU core while it waited to put its page into SimpleClip, which slowed the whole PC. It now checks a few times a second.

## 2.8.0

### Added
- Previews for other files in a vault: a tile for each kind, the start of a text file, and the list of what is inside a zip. Programs are marked "Runs code when opened". Other files can be searched and refreshed.
- Clips on the Send sheet show their picture.

### Changed
- A new Send sheet. Your clips and files come first with a box to rename each one (leave it empty to keep the name), then where they go, with who can see what said plainly. The Upload button stays in view and works without typing a name. Compress only shows when a clip is among them.
- The Vault page starts with a card for the vault (name, who you are, space used), and Clips and Other files sit next to Shared and My folder.
- A fresher look for the Friends cards, the first-run page, the invite choices and the connection request.
- The clip picker is shorter: names, folder and size are asked on the Send sheet.

### Fixed
- Downloading a file that is not a clip was refused as "not really a video or picture" and deleted. It now saves.
- An admin was told "the vault owner can allow them" on an empty Other files page. It now says how to turn them on.
- "Uploaded 3 clips" is no longer said for files.
- "Browse other files" in the picker now allows any file when the vault does.
- The first-run text no longer says only clips are accepted.

## 2.7.0

### Added
- Other files in a vault, for when a vault owner wants to share more than clips. It is off until an admin switches it on, on the Vault page under Other files (or with `other-files on` on the server). Then members can upload any file to the vault from a plain list there, and download, rename and delete them like clips. They are saved to the PC and never opened by the app. Clips stay the default view.

### Vault server 1.7.0
- `other-files on|off [--user NAME]`, no restart needed. Files that are not clips get no preview and always download as attachments. Clips are still checked to be real clips.

## 2.6.1

### Changed
- The chosen tab follows your accent colour instead of white.

## 2.6.0

### Changed
- Matches SimpleClip 8: black by default, white for what is selected, Geist type, and the new blue.

## 2.5.0

### Added
- One send sheet for Send, drag and drop and Upload clips: name each clip (spaces become "-"), pick the folder, or press Use default name. Shared is chosen first.
- Dates show the year.
- A vault admin is told when the server is older than this add-on.

### Fixed
- Watching a vault clip no longer waits far too long after a pause or a skip, or for ever when only what is coming is loaded.
- The summary after uploading is no longer lost when the last upload fails or a download is waiting, and the time estimate for what is queued follows the chosen quality.

### Vault server 1.6.0
- Run deploy.sh once more. From then on the vault updates itself each night from signed releases, unless you deploy with --no-auto-update. See SECURITY.md.
- The index is backed up before its format changes, and the server stops promptly when asked.
- A name that is taken is numbered as "name-2".

## 2.4.1

### Fixed
- Security: addresses in the vault's "sharing now" list that can't be a friend's PC are ignored, and joining someone new that way asks you to compare the safety code.
- A warning appears while sharing on your network or through your router if Windows counts the network as Public.
- Updated libraries with published security notices.

### Vault server 1.5.0
- Run deploy.sh again. The server now runs shut in: it sees only its own folder, cannot use sudo or Docker, and FFmpeg gets no network while it makes previews. On a system that can't do this, server previews are switched off.
- Requests that came through a tunnel over plain HTTP are refused.

## 2.4.0

### Added
- Getting back to friends is one click. Everyone you've connected with is listed on the Friends tab with Reconnect, which needs no code and no safety code, because it only accepts the computer holding their key.
- Go online shares the same way as last time, so friends can reconnect to you.
- Through a vault: switch on "Let people on your vault join without a code" while sharing, and they see you're sharing with a Join button, even through a Cloudflare tunnel. Off unless you turn it on.
- Each saved friend can be let in without asking, or forgotten. A request from someone you've connected with before says so.

### Compatibility
- Reconnect uses the address from last time, so it works when that hasn't changed and they're sharing. A tunnel gets a new address each time: use the vault for those, or send a new code.
- Seeing who is sharing needs the vault server 1.4.0 (run deploy.sh again; clips and keys are kept).

## 2.3.0

### Added
- Notifications when a friend wants to connect or to send you a clip and you aren't looking at Sharing, also when SimpleClip is minimised: SimpleClip's popup card, which shows over most games, the Windows notification sound and a flashing taskbar button. You are also told when someone on your Always allow list connects. The popup needs SimpleClip's recorder running. Switch the popup or the sound off in Setup, where you can also send a test.

## 2.2.0

### Added
- Clips are compressed before they go to a vault, so they take less space and load much faster for others. Your own clips don't change. Choose Small, Balanced or High and a frame rate limit in Setup, or switch it off there or for one upload. A compressed copy has one sound track with all of yours mixed.
- Right-click a vault clip and choose Rename to change just its name.
- Before uploading you see the size now, about what it will be, and about how long it will take, from what your PC and connection managed before.
- While uploading, downloading and compressing: how much is done, the speed and the time left, and the time for everything still waiting.
- More settings: send bookmarks and descriptions or keep them to yourself, what clicking a vault clip does, play by itself or wait, load the whole clip or only what is coming, and when sharing with friends turns itself off. The volume is remembered.
- A clip from a vault or a friend says where it came from, and who added it, in its details in SimpleClip (needs SimpleClip 7.8.0).

### Fixed
- Text boxes on the Sharing page inside SimpleClip showed no typing cursor.
- The right-click menu had very tall rows that ran off the window, and submenus didn't line up.
- Watching downloaded every clip twice, once for the picture and once for the sound. Now each part is fetched once.
- On a slow connection a clip skipped and stuttered. It now stops to load, with enough to carry on, and the bar shows what is loaded.
- Uploads use more of your connection, by sending several pieces at once, and progress moves all the time instead of in big jumps. While one clip uploads, the next is already being compressed.

### Compatibility
- Parallel uploads need the vault server 1.3.0 (run deploy.sh again; clips and keys are kept). With an older server, uploads work as before.

## 2.1.0

### Added
- Watch a vault clip without downloading it, in SimpleClip's own player: click it, or choose Watch. Play, pause, seek and volume, with its bookmarks and description under the video. Download, Trim and edit, Compress for Discord and Copy file are one click away. Only the parts you watch are fetched. Friends' clips are downloaded, not streamed.
- Previews, bookmarks, descriptions and game now travel both ways. A friend's list and the accept question show them, and a clip you receive keeps them in your clips.

### Fixed
- Vault clips show their bookmarks and their description together.
- A clip you already had on this PC gets its bookmarks and description too.
- A preview too big to send is made smaller instead of being left out, and a failed one is tried again. The vault server makes any that are still missing.
- The Join box empties after you connect to a typed address.

### Compatibility
- Both friends need Clip sharing 2.1.0. Older versions can't connect to it.
- Watching needs the vault server updated to 1.2.0 (run deploy.sh again; clips and keys are kept). The server makes previews only if it has FFmpeg.

## 2.0.0

### Changed
- Sharing is rebuilt to be simpler: three tabs (Vault, Friends and Setup), and the vault opens first once you have one.
- The vault looks and works like your Clips library: previews, grouping by game, date or bookmark, search, bookmarks and notes. It also works like a file manager: folders with a path you can click, selecting several, dragging onto folders, grid or list, and keyboard shortcuts (Ctrl+A, Delete, F2, Backspace).
- Play, Trim and edit, Compress for Discord and Copy file work on vault clips. The clip is downloaded once and opens in SimpleClip's own player and tools.
- Choosing clips to upload or send shows your own library to tick, instead of a Windows file window.
- Friends starts with two cards, Invite and Join. Pasting an invite code joins straight away.
- One "Send" button on clips replaces "Share with friend" and "Send to vault". After you pick where they go, you are back on your clips and they send in the background.

### Added
- Invite through a Cloudflare quick tunnel, for when your router can't open a port. cloudflared is downloaded once from its official release, checked against its checksum, and ends when sharing does.
- Uploaded clips keep their note, bookmarks, game, date and preview.
- Copy someone else's shared clip to My folder.

### Compatibility
- The vault server needs updating to 1.1.0 (run deploy.sh again; clips and keys are kept). Friends need Clip sharing 2.0.0 to use a tunnel invite.

## 1.1.0

### Added
- On SimpleClip 7.7.0 and later, Clip sharing is a page of its own under Clips, with tabs for Friends, Vault, Setup & help and Safety. A label beside the sidebar entry shows when your port is open or someone is waiting.
- Setup & help: step by step guides, which connection will work, a router check, the port number, your addresses, firewall help, running your own vault and common problems.

### Fixed
- Safety codes can no longer be forged by someone in the middle of a connection made by address. Both sides need this version.
- A vault key holder could interfere with other members' requests through a tunnel.
- A friend could change an offered clip after you saw it.
- A very long name uploaded twice could not be deleted.
- A waiting request could appear with Allow already usable.

## 1.0.0

### Added
- Friend to friend sharing over an encrypted connection, with invite codes or a typed address, a yes or no for every new person, safety codes, a share list and send with accept or decline.
- A port that opens only when you allow it, with an optional router port (UPnP), closed again when you are done.
- Vaults: a clip folder on your own server with a size limit, a shared area and a folder for each person, and keys you can revoke.
- "Share with friend" and "Send to vault" buttons on a clip.
- Safety notices before first use and before each risky step.
