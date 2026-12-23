#!/usr/bin/env bash
# Puts the vault on a Linux server over SSH, as your own user. No root.
#
#   ./deploy.sh user@server [--key FILE] [--quota-gb 100] [--port 8787] [--lan | --lan-ip ADDR] [--web] [--no-auto-update]
#   ./deploy.sh user@server [--key FILE] --remove            keeps the clips
#   ./deploy.sh user@server [--key FILE] --remove --purge    deletes them too
#
# Without --lan the vault only answers the server itself, ready for a tunnel.
# With --lan it answers your home network over plain HTTP, on every address.
# With --lan-ip 192.168.1.50 it answers the server itself (for a tunnel) and that
# one home network address. The app then uses that address when you are at
# home, which is much faster than going out through the tunnel and back.
# With --web the vault's address also opens a page for watching clips in a browser.
# Each night the vault installs a newer server if one is out and signed with the
# release key. --no-auto-update turns that off.
set -euo pipefail

[ $# -ge 1 ] || { sed -n '2,15p' "$0"; exit 2; }
host=$1; shift
ssh_args=()
quota=100
port=8787
bind=127.0.0.1
remove=0
purge=0
auto=1
web=0
while [ $# -gt 0 ]; do
  case $1 in
    --key) ssh_args=(-i "$2"); shift 2 ;;
    --quota-gb) quota=$2; shift 2 ;;
    --port) port=$2; shift 2 ;;
    --lan) bind=0.0.0.0; shift ;;
    --lan-ip)
      [[ ${2:-} =~ ^[0-9]{1,3}(\.[0-9]{1,3}){3}$ ]] || { echo "--lan-ip needs an address like 192.168.1.50" >&2; exit 2; }
      bind=127.0.0.1,$2; shift 2 ;;
    --web) web=1; shift ;;
    --no-auto-update) auto=0; shift ;;
    --remove) remove=1; shift ;;
    --purge) purge=1; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[[ $quota =~ ^[0-9]+$ && $port =~ ^[0-9]+$ ]] || { echo "quota and port must be whole numbers" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
run() { ssh "${ssh_args[@]}" "$host" "$@"; }

if [ $remove -eq 1 ]; then
  run "systemctl --user disable --now sc-vault-update.timer sc-vault.service 2>/dev/null; \
       rm -f ~/.config/systemd/user/sc-vault.service ~/.config/systemd/user/sc-vault-update.service \
             ~/.config/systemd/user/sc-vault-update.timer ~/sc-vault/server.py ~/sc-vault/updater.py; \
       rm -rf ~/sc-vault/previous; \
       systemctl --user daemon-reload"
  if [ $purge -eq 1 ]; then
    run 'rm -rf ~/sc-vault'
    echo "Vault service and all its clips removed."
  else
    echo "Vault service removed. Clips are still in ~/sc-vault/data on the server."
  fi
  exit 0
fi

run 'python3 -c "import sys; sys.exit(sys.version_info < (3, 9))"' \
  || { echo "the server needs Python 3.9 or newer" >&2; exit 1; }
run 'mkdir -p ~/sc-vault ~/.config/systemd/user && chmod 700 ~/sc-vault'
# tr strips Windows line endings in case the files were checked out there.
run 'tr -d "\r" > ~/sc-vault/server.py' < "$here/server.py"
run 'tr -d "\r" > ~/sc-vault/updater.py' < "$here/updater.py"

run "test -f ~/sc-vault/data/config.json || python3 ~/sc-vault/server.py --root ~/sc-vault/data init --quota-gb $quota"

# Left alone without --web, so deploying again doesn't turn it off.
[ $web -eq 0 ] || run "python3 ~/sc-vault/server.py --root ~/sc-vault/data web-page on"

# The vault opens files other people send, so it is shut in: it sees nothing of
# your home folder but its own, cannot use sudo or Docker even if your account
# can, and cannot see or touch your other programs. This needs no
# administrator. Some systems don't allow it, which is checked below.
sandbox='PrivateUsers=yes
PrivatePIDs=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=tmpfs
BindReadOnlyPaths=%h/sc-vault
BindPaths=%h/sc-vault/data
InaccessiblePaths=-/run/docker.sock -/run/docker -/run/containerd -/run/dbus -/run/user
ProtectProc=invisible
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6
RestrictNamespaces=user net
RestrictSUIDSGID=yes
LockPersonality=yes
SystemCallArchitectures=native
CapabilityBoundingSet='

write_unit() {
  run 'cat > ~/.config/systemd/user/sc-vault.service' <<EOF
[Unit]
Description=SimpleClip vault
After=network-online.target

[Service]
ExecStart=/usr/bin/env python3 %h/sc-vault/server.py --root %h/sc-vault/data serve --bind $bind --port $port
Restart=on-failure
RestartSec=5
UMask=0077
NoNewPrivileges=yes
MemoryMax=768M
$1

[Install]
WantedBy=default.target
EOF
  run 'systemctl --user daemon-reload && systemctl --user enable sc-vault.service && systemctl --user restart sc-vault.service'
}

# Running, and answering on its port, from inside the sandbox.
answers() {
  sleep 3
  run "systemctl --user is-active --quiet sc-vault.service && python3 -c 'import socket; socket.create_connection((\"127.0.0.1\", $port), 5)'" 2>/dev/null
}

# PrivatePIDs needs systemd 257, and an older one would skip it without a word.
shut_in=0
if run 'test "$(systemctl --version | awk "NR==1{print \$2}")" -ge 257'; then
  write_unit "$sandbox"
  if answers; then shut_in=1; fi
fi
if [ $shut_in -eq 1 ]; then
  echo "The vault is sandboxed."
else
  write_unit ""
  echo "WARNING: this server can't sandbox the vault. Making previews on the server is" >&2
  echo "turned off, because it would open uploaded files with all your account's rights." >&2
  run 'python3 -c "import json, pathlib; p = pathlib.Path.home() / \"sc-vault/data/config.json\"; c = json.loads(p.read_text()); c[\"make_previews\"] = False; p.write_text(json.dumps(c))" && systemctl --user restart sc-vault.service'
fi

# The updater is a job of its own, outside the vault's sandbox, because the
# vault must not be able to change its own program.
run 'cat > ~/.config/systemd/user/sc-vault-update.service' <<EOF
[Unit]
Description=SimpleClip vault update
After=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/bin/env python3 -B %h/sc-vault/server.py --root %h/sc-vault/data update --port $port
UMask=0077
NoNewPrivileges=yes
TimeoutStartSec=900
EOF
run 'cat > ~/.config/systemd/user/sc-vault-update.timer' <<EOF
[Unit]
Description=Nightly SimpleClip vault update

[Timer]
OnCalendar=*-*-* 04:00
RandomizedDelaySec=2h
Persistent=true

[Install]
WantedBy=timers.target
EOF
run 'systemctl --user daemon-reload'
if [ $auto -eq 1 ]; then
  run 'systemctl --user enable --now sc-vault-update.timer'
  echo "Automatic updates are on (nightly)."
else
  run 'systemctl --user disable --now sc-vault-update.timer 2>/dev/null || true'
  echo "Automatic updates are off. To update by hand:"
  echo "  systemctl --user start sc-vault-update.service"
fi

# Lets the service run while you are logged out and after a reboot.
run 'loginctl enable-linger "$USER"' \
  || echo "Could not enable lingering: the vault will stop when you log out." >&2
sleep 2
run 'systemctl --user is-active sc-vault.service && python3 ~/sc-vault/server.py --root ~/sc-vault/data status'
echo
echo "Running on $bind:$port. Next, make a key for each person on the server:"
echo "  python3 ~/sc-vault/server.py --root ~/sc-vault/data add-user NAME --url ADDRESS"
