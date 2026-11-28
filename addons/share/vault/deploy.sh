#!/usr/bin/env bash
# Puts the vault on a Linux server over SSH, as your own user. No root.
#
#   ./deploy.sh user@server [--key FILE] [--quota-gb 100] [--port 8787] [--lan]
#   ./deploy.sh user@server [--key FILE] --remove            keeps the clips
#   ./deploy.sh user@server [--key FILE] --remove --purge    deletes them too
#
# Without --lan the vault only answers the server itself, ready for a tunnel.
# With --lan it answers your home network over plain HTTP.
set -euo pipefail

[ $# -ge 1 ] || { sed -n '2,10p' "$0"; exit 2; }
host=$1; shift
ssh_args=()
quota=100
port=8787
bind=127.0.0.1
remove=0
purge=0
while [ $# -gt 0 ]; do
  case $1 in
    --key) ssh_args=(-i "$2"); shift 2 ;;
    --quota-gb) quota=$2; shift 2 ;;
    --port) port=$2; shift 2 ;;
    --lan) bind=0.0.0.0; shift ;;
    --remove) remove=1; shift ;;
    --purge) purge=1; shift ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done
[[ $quota =~ ^[0-9]+$ && $port =~ ^[0-9]+$ ]] || { echo "quota and port must be whole numbers" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
run() { ssh "${ssh_args[@]}" "$host" "$@"; }

if [ $remove -eq 1 ]; then
  run "systemctl --user disable --now sc-vault.service 2>/dev/null; \
       rm -f ~/.config/systemd/user/sc-vault.service ~/sc-vault/server.py; \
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

run "test -f ~/sc-vault/data/config.json || python3 ~/sc-vault/server.py --root ~/sc-vault/data init --quota-gb $quota"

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

[Install]
WantedBy=default.target
EOF

run 'systemctl --user daemon-reload && systemctl --user enable sc-vault.service && systemctl --user restart sc-vault.service'
# Lets the service run while you are logged out and after a reboot.
run 'loginctl enable-linger "$USER"' \
  || echo "Could not enable lingering: the vault will stop when you log out." >&2
sleep 2
run 'systemctl --user is-active sc-vault.service && python3 ~/sc-vault/server.py --root ~/sc-vault/data status'
echo
echo "Running on $bind:$port. Next, make a key for each person on the server:"
echo "  python3 ~/sc-vault/server.py --root ~/sc-vault/data add-user NAME --url ADDRESS"
