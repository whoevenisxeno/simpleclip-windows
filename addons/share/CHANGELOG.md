# Clip sharing changelog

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
