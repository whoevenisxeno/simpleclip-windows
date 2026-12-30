# SimpleClip vault

A private clip folder on your own server. Friends add it in Clip sharing and
use it like a folder of their own: make folders, upload, download, rename and
delete.

It can also show the clips on a [web page](#watch-in-a-browser), so people can watch
them without installing anything.

It is one Python file with no packages to install (Python 3.9 or newer, Linux).
`deploy.sh` runs the vault shut in, seeing only its own folder, where the
system supports it (systemd 257 or newer); see [SECURITY.md](../SECURITY.md).
If you use Cloudflare, also turn on "Always Use HTTPS" for the name.

An upload may arrive as up to four pieces at once, in any order. Members who
choose to can show the others that they are sharing. That is kept in memory
only.
If FFmpeg is installed, it also makes a preview for any clip that arrives
without one. To turn that off, set `"make_previews": false` in
`data/config.json` and restart.
Read [../SECURITY.md](../SECURITY.md) before you give anyone a key.

## What each person gets

- **Shared**: everyone with a key sees and downloads everything here.
- **My folder**: hidden from other members. The server owner can still read it
  on the disk. It is not end-to-end encrypted.

| Role | Shared | My folder |
|---|---|---|
| `viewer` | look and download | none |
| `member` | add anything, change only what they added | full |
| `admin` | change anything | full (their own only) |

A member cannot delete or rename a folder that holds someone else's clips.

## Watch in a browser (off by default)

The vault's own address can open a web page that looks like SimpleClip. People
sign in with their vault key, or with a name and password you give them, and see
what their key lets them see: Shared, their own
folder and other files. They can go through the folders, sort them, search, watch,
download and copy a link to a clip. Signed in with the key they can also tag the
clips they may change. Nothing else about clips or files can be changed there.

The key outranks the password. Signed in with the key, **Settings** lets people
set, change or remove their own password, see where they are signed in and sign
those out, and an admin allow other kinds of files. Signed in with a password
they can only watch. The app does the same under Setup, **Vault web page**.

```sh
$V web-page on      # or deploy with --web
$V web-page off
$V set-password alex            # asks for it, 8 characters or more
$V set-password alex --remove   # only the key works again
```

No restart is needed. A copied link opens only for someone with a key.
"Stay signed in" lasts 30 days, otherwise 12 hours or until the browser closes.
`remove-user` ends all of that person's sign-ins at once, and
`set-password` those made with the password. `new-key` ends every sign-in and
takes the password away, since whoever had the old key could have set it.
A password works on the web page only. The app needs the key.

On a phone it can be added to the home screen. Swipe a clip sideways for the
next one and down to close it. Phones use their own video player. When a clip won't play,
the page says why in the vault's log, with the kind of browser it was.

Clips play as they are, so it depends on the browser: H.264 works everywhere,
HEVC and AV1 not on every device. When a browser can't play one it says so and
offers the download.

The page is built into `server.py`. Its sources are in `web/`. After changing
them, run `python web/build.py`.

## Other kinds of files (off by default)

A vault holds clips and pictures (mp4, mkv, mov, webm, png, jpg). Anything else
is refused until you allow it. An admin can switch it on in Clip sharing, on the
Vault page under **Other files**, or on the server:

```sh
$V other-files on                 # everyone who can add files
$V other-files off
$V other-files on --user alex     # only alex, whatever the vault says
$V other-files default --user alex   # back to the vault's choice
```

No restart is needed. Viewers can never add files. Other files are shown in a
plain list, downloaded as attachments and never opened by the app, and they get
no preview. Turning it off later keeps what is already there. The server does
not look inside them, so people who download them should only open files from
people they trust.

## Install

From your own computer (Git Bash works on Windows):

```sh
./deploy.sh you@your-server --quota-gb 100          # waits for a tunnel
./deploy.sh you@your-server --quota-gb 100 --lan    # home network only
./deploy.sh you@your-server --lan-ip 192.168.1.50   # tunnel, plus a fast route at home
```

With `--lan-ip` the vault also answers on that one home network address.
Apps on the same network use it instead of the tunnel, which is many times
faster. It only answers plain HTTP there, so use it on a network you trust.
Before it sends its key there, an app checks that the machine really is your
vault. The vault takes part in that check only on the home network, never through
the tunnel.

It runs as a systemd user service in `~/sc-vault`, without root.

## Updates

Once a night the vault looks for a newer server. It installs one only if it is
signed with the release key and is newer than the one running. It first lets
the new server read a copy of the index, keeps the old program and index, and
puts both back if the vault does not start properly. It waits while someone is
uploading. Your clips are never touched by an update.

```sh
V="python3 $HOME/sc-vault/server.py --root $HOME/sc-vault/data"
$V update --check                                  # is there a newer one?
systemctl --user start sc-vault-update.service     # update now
journalctl --user -u sc-vault-update               # what happened
systemctl --user disable --now sc-vault-update.timer   # turn nightly updates off
```

A vault set up before updates existed needs `deploy.sh` run once more. Deploy
with `--no-auto-update` to start with nightly updates off.

## Give friends a key

On the server:

```sh
V="python3 $HOME/sc-vault/server.py --root $HOME/sc-vault/data"
$V add-user alex --url https://vault.example.com
$V add-user sam --role viewer --url https://vault.example.com
$V add-user kim --quota-gb 20 --url https://vault.example.com
```

Each command prints an `SCV1-...` vault key **once**. Send it privately. In
Clip sharing, the friend opens **Vault**, pastes it and agrees to the notice.

```sh
$V status            # space used per person
$V new-key alex      # lost or leaked key: it, the web password and sign-ins stop at once
$V remove-user alex  # shut someone out at once (their files stay)
$V set-quota 200     # then: systemctl --user restart sc-vault
$V empty-trash
journalctl --user -u sc-vault    # who did what
```

## Reaching it from outside your home

**Never forward the vault's port on your router.** It speaks plain HTTP, so
keys and clips would cross the internet unprotected, and it would expose your
home IP address.

Pick one:

1. **A VPN you already use** (Tailscale, Nebula, WireGuard). Deploy with
   `--lan` and use the server's VPN address if it is in a private range.
   The VPN does the encryption.

2. **Cloudflare Tunnel**, for HTTPS without opening any port. Deploy without
   `--lan`, then on the server:

   ```sh
   cloudflared tunnel create sc-vault
   cloudflared tunnel route dns sc-vault vault.example.com
   ```

   Create `~/.cloudflared/sc-vault.yml`:

   ```yaml
   tunnel: sc-vault
   credentials-file: /home/YOU/.cloudflared/TUNNEL-ID.json
   ingress:
     - hostname: vault.example.com
       service: http://127.0.0.1:8787
     - service: http_status:404
   ```

   Run `cloudflared tunnel --config ~/.cloudflared/sc-vault.yml run sc-vault`
   as a service. Uploads go in 8 MB pieces, under Cloudflare's request limit.
   Cloudflare ends the HTTPS connection, so it can see the traffic. Check that
   your plan's terms allow serving this much video.

A public address means anyone on the internet can knock. The vault answers
nothing without a key, and slows down addresses that keep guessing, but you are
now running a public service. Keep the server updated.

## Space, trash and backups

- The vault size (`--quota-gb`) counts the clips in it. Uploads in progress are
  reserved. It also always leaves 5 GB free on the disk (`reserve_gb` in
  `config.json`).
- Deleted items go to `data/trash`. They are removed after 7 days, or sooner
  once the trash passes about a tenth of the vault size (the latest deletion is
  kept). The trash uses disk space on top of the vault size. To restore, copy
  the file out and upload it again.
- Only files added through the app or API appear. Files copied into
  `data/files` by hand are ignored.
- **This is not a backup.** Back up `data/` if the clips matter.

## Remove

```sh
./deploy.sh you@your-server --remove           # keeps the clips
./deploy.sh you@your-server --remove --purge   # deletes everything
```

## Tests

```sh
python -m unittest test_server test_updater
```
