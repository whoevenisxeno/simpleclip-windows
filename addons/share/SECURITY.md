# Clip sharing: security and disclaimers

**Read this before using the add-on or running a vault.**

## No warranty

Clip sharing is free software under the MIT licence, provided "as is", without
warranty of any kind. It has **not** had an independent security audit. It
opens network connections, so it can contain bugs that put your files or your
PC at risk. You use it at your own risk. The authors are not liable for lost,
damaged or leaked data, for anything other people send or do with your clips,
or for any other damage.

## Your responsibilities

- **Look at a clip before you share it.** It may show chats, notifications,
  e-mail addresses, passwords, access tokens, stream keys, your real name,
  address or location, other windows, or keys you typed (Key overlay add-on).
- **Other people are in your clips.** Voice chat records them. Many places have
  laws about recording and sharing people without consent. Get permission.
- **Share only what you may share.** Copyright, game terms of service and the
  law still apply. Never share illegal content. A vault owner is hosting what
  members upload and may be responsible for it.
- **Copies cannot be recalled.** Deleting a clip does not delete downloads.
- **Check your rules.** Opening ports or hosting a service may break the terms
  of your internet provider, school, workplace or landlord's network.
- **Age.** If you are a minor, ask a parent or guardian before connecting to
  others or hosting anything. Don't connect with strangers.

## Friend to friend

### What protects you
- Connections use the Noise protocol (`Noise_XX_25519_ChaChaPoly_BLAKE2s`, via
  the `snow` library). Traffic is encrypted and each PC has its own key.
- An invite code carries the host's public key. Another computer cannot pose as
  the host.
- Typing an address has no such pin. Both sides show a **safety code**. The
  person connecting shares nothing until they confirm it. **Compare it over a
  channel you already trust** (a voice call with someone you recognise). If the
  codes differ, disconnect.
- The host approves each new person. "Always allow" remembers that key.
- **Friends you connect with are remembered** (name, key and last known address)
  until you press Forget. Reconnect accepts only the computer holding that key.
- **"Let people on your vault join without a code"** (off by default) gives your
  invite code to **everyone with a key to your vault** while you share, including
  people you don't know well. The code holds your network or tunnel address. The
  server keeps it in memory only, for 90 seconds after it was last repeated, and
  does not log it. You still approve anyone not on your Always allow list. The
  vault's owner can see it, and a dishonest owner could list a false code. So when
  you join someone new this way, nothing is shared until you confirm that the
  safety codes match.
- Notifications show the other person's name, which they typed themselves, on
  your screen, and it may appear on a stream or screen share. Anyone with your
  invite code can cause one. They are limited to a few a minute, and you can
  switch them off in Setup.
- A friend can fetch only files on your share list, chosen by number. They
  cannot browse your PC. The list starts empty every time.
- For a clip on your share list, or one you offer, a friend also gets its
  **preview picture, bookmarks, description, game and date**, before they
  download it. **Check your descriptions before you share.**
- A friend's preview is a small PNG that must be asked for first. Its size and
  number are limited, and their text is cleaned before it is shown.
- Nothing is saved unless you asked for it or accepted it.
- Only `.mp4 .mkv .mov .webm .png .jpg .jpeg` are accepted. File names are
  cleaned, nothing is overwritten, the first bytes must match the type, the
  size and SHA-256 must match, and files are marked as coming from the internet.
- The port is open only after you allow it, and closes when you press Turn off,
  close SimpleClip or its window, or after 2 hours with nobody connected.
- On SimpleClip 7.7.0 and later the page keeps running while you use other
  screens, **so an open port stays open**. The sidebar shows "Open" while it is.

### What does not protect you
- **Your IP address is visible** to anyone you connect with. An invite code
  contains your network addresses (and your public one if you open the router).
  It can reveal your rough location. Post it nowhere public.
- **A friend you approve is trusted with your share list.** Their name is
  whatever they typed.
- **An invite code is not a password.** Anyone who has it and can reach you can
  ask to connect. Say no to anyone you don't expect.
- **Files are not scanned for malware.** Checking the first bytes does not stop
  a video crafted to exploit a bug in a decoder or player.
- **Opening a port exposes your PC** to anyone who can reach it, including
  automated scanners. Someone can flood it and stop your friend getting in.
- **UPnP** lets programs on your network change your router. Many people keep
  it off for that reason. If this add-on crashes, a router rule normally expires
  within 2 hours, but some routers ignore time limits. Check your router.
- **Windows Firewall** may prompt you. Prefer "Private networks". Don't turn
  the firewall off. A rule it creates stays after the add-on is removed, so
  delete it in Windows Security if you don't want it.
- Behind carrier-grade NAT (CGNAT), friends on the internet cannot reach you.

## Cloudflare quick tunnels
- The Noise encryption runs inside the tunnel, so **Cloudflare cannot read your
  clips or messages**. It does see that you are connected, when, how much, and
  both IP addresses. Its terms and privacy policy apply.
- The invite code then holds only your key and the tunnel's address, not your
  IP addresses. Only `trycloudflare.com` addresses are accepted from a code.
- The tunnel is public: anyone who learns its address can knock. You still
  approve each person. Behind a tunnel every guest looks like the same address,
  so after a "no" all new requests wait a minute.
- Your PC listens only to itself in this mode.
- `cloudflared` is Cloudflare's program, not ours. It is downloaded once from
  its official GitHub release over HTTPS and checked against the SHA-256 that
  GitHub publishes, or a copy already on your PATH is used. It runs as you. It
  is ended when sharing is turned off, and by Windows if the app crashes.
- Quick tunnels are offered by Cloudflare for testing, with no uptime promise.

## Vault

- **The server owner can see, copy, change and delete everything**, including
  "My folder". Nothing is end-to-end encrypted. Clips are stored unencrypted on
  the server's disk, so anyone who gets into the server gets them.
- Everyone with a key can download everything in "Shared".
- The owner's log records who connected, from which address, and what they did.
  Tell your members, and follow privacy law where you live.
- **A vault key is a password.** It contains the address and a secret token.
  The server stores only a hash of the token. The app stores the token encrypted
  with Windows DPAPI.
- **Plain HTTP is unencrypted.** The app allows it only for private network
  addresses (including the range VPNs such as Tailscale use). On an untrusted
  Wi-Fi, a private address is **not** safe: others can read your key and clips.
- Never forward the vault port on a router. Use HTTPS or a VPN.
- A vault may offer an address on your home network. Before the app sends its key
  there, the machine has to prove it is your vault. The vault gives that proof only
  on the home network, not through the tunnel, so another machine with the same
  address somewhere else can't pass it on. While the address is in use the app asks
  for the proof again every few seconds, so after you move to another network a
  stranger there does not get your key. It recognises a tunnel by the headers
  Cloudflare and other proxies add. A proxy that adds none is not noticed.
- If HTTPS is provided by a third party such as Cloudflare, it can see your
  traffic.
- The vault limits file types, sizes, quotas, path names and wrong-key guesses.
  It is a small server for a few friends. It is not built to survive a
  determined denial-of-service attack.
- Clips carry their note, bookmarks, game, date and a preview picture to the
  vault, where the same people who can see the clip can see them. **Check your
  notes before uploading.**
- Clips are compressed on your PC before uploading, in a folder inside the
  add-on's data folder. The copy is deleted when the upload ends, or the next
  time sharing starts if the PC lost power.
- A clip you receive is labelled with the friend's name, or the vault and who
  added it. A friend chooses their own name, so the label is not proof of who
  sent it.
- **Watching** a vault clip streams it without saving a file. What has loaded
  is held in memory, up to 384 MB, until you close it. The server's
  owner can still see what you watch. The player reads it through a relay that
  answers only on your own PC, at a random address, while you watch. The vault
  key is not given to the video decoder.
- Editing, compressing or copying a vault clip downloads it to your PC, where it
  stays.
- Watching a clip runs it through FFmpeg, as playing a downloaded one does. A
  stream is checked to start like the kind of file it claims to be, but it
  cannot be checksummed before you see it. Use vaults you trust.
- **The server also runs FFmpeg** on uploads, to make missing previews. A
  specially made file could attack a bug in it, and members choose what is
  uploaded. It runs one at a time, with limits on time, memory and output, at low
  priority, without network, and is told to read only that file in the format
  the name claims.
- `deploy.sh` shuts the whole vault in (systemd 257 or newer, no administrator
  needed): it sees only its own folder, cannot use `sudo` or Docker even if the
  account running it can, and cannot see other programs. It can still use the
  network, and a flaw in FFmpeg could still reach the vault's own clips. Where
  this isn't available, `deploy.sh` switches server previews off. If you run
  `server.py` some other way, you get none of this: use a separate account with
  no `sudo` or Docker, or set `"make_previews": false`. Keep FFmpeg updated.
- **A vault is not a backup.** Data can be lost.

### The vault's web page

Off unless the vault's owner turns it on (`web-page on`).

- **Type your key only on your vault's own address**, and only over HTTPS. On a
  home network address the page is plain HTTP, like the app there: others on
  that network could read the key, the sign-in and the clips.
- Signing in swaps the key for a sign-in secret kept in a cookie that scripts
  can't read and other sites can't use. The browser may offer to save the key
  itself: say no on a shared computer. The server stores only a hash of the
  secret.
- The owner can give someone a password for the page. A password is easier to
  guess than a key, so use a long one that is used nowhere else. The server keeps
  only a slow, salted hash (scrypt), and slows down guessing both per address and
  per name. Someone guessing at your name can make you wait a few minutes to use
  your password. Your key still works meanwhile.
- A sign-in can look and download. It can't upload, rename, move or delete, even
  for an admin. Made with the key, it can also tag the clips that person may
  change, change their own password, end their own sign-ins and, for an admin,
  allow other kinds of files.
- A password is worth less than the key on purpose. A sign-in made with it can
  only watch, so whoever guesses it can't change it, lock you out, see your other
  sign-ins or change the vault. They can still watch everything you can,
  including your own folder. From the app, or signed in with the key, you can
  change the password, which ends every sign-in made with the old one.
- A browser left signed in with the key is enough to set a new password. Settings
  lists every sign-in, to end any you don't know.
- It lasts 30 days with "Stay signed in", otherwise 12 hours at most. Signing
  out, changing the key or password it was made with, or removing the person
  ends it. On a shared computer, switch
  that off and sign out: previews and watched clips stay in the browser's cache until then.
- The page loads nothing from anywhere else, and the browser is told to refuse
  it. Only clips and pictures are shown. Other files are only downloaded.
- With the page on, anyone who opens the address can see that it is a SimpleClip
  vault. Nothing about its contents or members is shown without a key.
- Clips are played by the browser, straight from the vault. When one won't play,
  the page tells the vault, whose log then holds the clip's name, the reason and
  the browser's description of itself.

### Vault updates

A vault installs newer server code by itself, once a night, unless its owner
turns that off. It accepts only a release signed with the SimpleClip release
key and newer than what it runs. This means that whoever holds that key and can
publish a release can run code on every vault with updates on. The key is
protected by a password and is not kept on GitHub, but if you would rather
decide each time, deploy with `--no-auto-update`.

The signature covers the server only. The app and add-on downloads are not
signed yet.

## What is stored on your PC

In `%LOCALAPPDATA%\SimpleClip\data\share-data`: your sharing name, your sharing
key and vault token (encrypted for your Windows account), the friends you have
connected with and their last known addresses, your always-allowed and blocked
friends, and settings. A damaged file is kept beside the new one, with `.bad`
added to its name. No account, no analytics, no telemetry.
Malware or another person using your Windows account can still use these.

## Removing it

1. On SimpleClip older than 7.7.0, close the Clip sharing window first.
2. SimpleClip > Settings > Add-ons > Clip sharing > Remove.

This deletes the add-on and the folder above, and tries to remove any router
rule it left. Clips you received stay in your clips folder. SimpleClip itself
is not changed by installing or removing the add-on. Also delete the Windows
Firewall rule if one was made. For a server, see [vault/README.md](vault/README.md).

## If something goes wrong

- Press **Turn off** on the Friends page: this closes the port and drops every
  connection.
- Leaked vault key: the owner runs `new-key NAME`. The old key, the web page
  password and every sign-in on the web page stop working at once. A clip made or
  changed with the old key stays. Lost trust: `remove-user NAME`.
- Check your router's port forwarding list for "SimpleClip sharing".
- Report a security problem privately to the maintainer through GitHub's
  private vulnerability reporting, not in a public issue.
