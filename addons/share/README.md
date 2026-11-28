# Clip sharing (add-on)

Send clips straight to a friend, or keep them in a vault on your own server.

**Read [SECURITY.md](SECURITY.md) first.** This add-on connects your PC to
other computers.

It looks like SimpleClip and follows its theme and accent colour.

It is optional and separate. It has its own program, its own data folder and
its own Cargo workspace. It does not change SimpleClip's code, settings or
build.

## Where it is

On SimpleClip 7.7.0 and later, **Sharing** is in the sidebar under Clips, with
three tabs: **Vault**, **Friends** and **Setup**. On older versions it opens in
its own window from a button on Home.

## Send from your clips

In **Clips**, point at a clip and press the send button, or right-click and
choose **Send...**. Hold Ctrl or Shift to pick several. Choose a friend or a
vault folder, and you are back on your clips while they send. (Needs 7.7.0;
older versions have **Send...** in a clip's details.)

## Vault

Paste your vault key once. It then works like your own clip library and a file
manager: previews, search, grouping by game, date or bookmark, folders, drag
onto a folder, select several, grid or list. **Upload clips** shows your local
clips to tick. Clips are **compressed before they upload** (switch it off or pick a
quality in Setup), with the expected size and time shown first, then the speed
and time left. Click a clip to **watch it without downloading**: it loads into
memory, each part once, and nothing is saved. From there, or from its right-click
menu: Details, Trim and edit, Copy file, Compress for Discord and Download.
Those that need the whole file download it once into `Shared with me`, where it
is an ordinary clip. Previews, bookmarks, descriptions and game go with every
clip.

To run a vault, see [vault/README.md](vault/README.md).

## Friends

1. One presses **Invite a friend** and picks how they will be reached, then
   **Copy invite code** and sends it.
2. The other pastes it under **Join a friend**.
3. The host sees who is asking, with a safety code, and chooses.

If you aren't looking at Sharing when someone asks to connect or to send you a
clip, you get a popup, a sound and a flashing taskbar button, even with
SimpleClip minimised. Sharing has to be running, so don't quit SimpleClip.

| How | When |
|---|---|
| Same network or VPN | Together at home, or on Tailscale, Nebula or WireGuard. |
| Through Cloudflare | A [quick tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/trycloudflare/). No router setup. The first use downloads cloudflared. |
| Through my router | Direct. Needs UPnP and a public address. |

A friend's clips show their preview, bookmarks and description, and you
download the ones you want. Watching without downloading is for vaults only.

**Next time it's one click.** Friends you've connected with are listed with
**Reconnect**, and **Go online** shares the same way as before so they can reach
you. A Cloudflare tunnel changes address every time, so for that, turn on
**Let people on your vault join without a code** and they get a **Join** button.

You can also type an address. Then both of you compare the safety code before
anything is shared. Clips you receive go to `Shared with me` in your clips
folder.

## Install and remove

When it is published to the add-on shop: **Settings > Add-ons > Clip sharing >
Install**. To try it from source first:

```powershell
powershell -ExecutionPolicy Bypass -File addons\share\install-local.ps1
```

Remove it with the **Remove** button (close its window first). That deletes the
add-on and everything it stored. Received clips stay.

To delete it from the source tree, delete `addons/share`. Nothing else refers
to it.

## Develop

```powershell
cd addons\share
# set FFMPEG_DIR as for SimpleClip; Python and FFmpeg's bin must be on PATH
cargo test
cd vault; python -m unittest test_server
powershell -ExecutionPolicy Bypass -File ..\package.ps1
```

`package.ps1` writes `dist\share-addon`. To publish it to the shop, check it
and then run, from the repository root:

```powershell
.\packaging\addons\publish.ps1 -Dist dist\share-addon        # add -Push to publish
```

Screens can be checked without touching real data: set `SC_SHARE_SHOT` to a
folder and start the program. `SC_SHARE_DATA` moves its data folder.

| File | What it does |
|---|---|
| `src/wire.rs`, `src/invite.rs` | encrypted channel, invite codes |
| `src/p2p.rs` | who may connect, send and fetch |
| `src/tunnel.rs` | Cloudflare quick tunnel |
| `src/safe.rs` | checks on everything that comes from elsewhere |
| `src/media.rs` | your local clips, read as SimpleClip reads them |
| `src/net.rs` | local addresses, router port |
| `src/vault.rs` | vault client |
| `src/stream.rs` | the relay that lets the player watch a vault clip |
| `src/shrink.rs`, `src/speed.rs` | compressing before upload; speeds and time estimates |
| `src/app/watch.rs`, `src/app/player.rs` | the watch screen; SimpleClip's player, copied |
| `build.rs`, `ffmpeg-delay.ps1` | load SimpleClip's FFmpeg only when something plays |
| `src/app/library.rs` | the library view used everywhere |
| `src/app/` | the window; `hosted.rs` is the page inside SimpleClip |
| `src/look/` | theme and widgets copied from SimpleClip |
| `src/notice.rs` | every warning text |
| `vault/server.py` | the vault server |

`cargo test --test tunnel_live -- --ignored` sends a test clip through a real
quick tunnel.
