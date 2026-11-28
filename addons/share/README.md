# Clip sharing (add-on)

Send clips straight to a friend, or keep them in a vault on your own server.

**Read [SECURITY.md](SECURITY.md) first.** This add-on connects your PC to
other computers.

It looks like SimpleClip and follows its theme and accent colour.

It is optional and separate. It has its own program, its own data folder and
its own Cargo workspace. It does not change SimpleClip's code, settings or
build.

## Where it is

On SimpleClip 7.7.0 and later, **Sharing** is in the sidebar under Clips. On
older versions it opens in its own window from a button on Home.

## Friend to friend

1. Both of you open **Sharing**.
2. One presses **Open a port...** and **Allow and open**, then sends the invite
   code to the other.
3. The other pastes it under **Or connect to a friend** and presses **Connect**.
4. The host sees who is asking, with a safety code, and chooses **Allow this
   time**, **Always allow**, **No** or **Block**.

Then either side can **Send clips...** (the other must accept), or put clips on
their **share list** for the other to download. On a clip in SimpleClip,
**Share with friend** brings it straight here.

You can also type an address (`192.168.0.20`) instead of a code. Then both of
you compare the safety code before anything is shared.

**Which connection works?**

| Where your friend is | What to do |
|---|---|
| Same home network | Open a port. Leave the router box off. |
| Same VPN (Tailscale, Nebula, WireGuard) | Same. |
| Somewhere else | Tick "Also open the port on my router". Needs UPnP and a public IP address. |
| UPnP off | Forward TCP 47813 in your router yourself, and give your friend `your-public-ip:47813`. |
| Your provider uses CGNAT | Direct connections can't work. Use a VPN or a vault. |

Both PCs need the window open. There is no relay server.

## Vault

A folder on a server, with a size limit you choose. Paste your vault key in the
**Vault** tab. Browse **Shared** and **My folder**, upload (or drag clips in),
download, make folders, rename and delete. **Send to vault** on a clip in
SimpleClip brings it here.

To run one, see [vault/README.md](vault/README.md).

Clips you receive or download go to `Shared with me` inside your clips folder,
so they show up in SimpleClip.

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
cargo test                                  # needs Python on PATH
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
| `src/safe.rs` | checks on everything that comes from elsewhere |
| `src/net.rs` | local addresses, router port |
| `src/vault.rs` | vault client |
| `src/app/` | the window |
| `src/app/hosted.rs` | the page inside SimpleClip |
| `src/look/` | theme and widgets copied from SimpleClip |
| `src/notice.rs` | every warning text |
| `vault/server.py` | the vault server |
