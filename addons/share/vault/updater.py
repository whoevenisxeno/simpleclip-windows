"""Installs a newer vault server, but only one signed with the release key.

A release is three files in one place: vault.json (the version and a checksum
for every file), vault.json.sig (its signature) and the files themselves. The
signature is checked with ssh-keygen, which comes with OpenSSH.

This runs as a job of its own, never inside the running vault, which cannot
change its own program.
"""

import hashlib
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

SOURCE = "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-windows/addons/vault"
# The public half of the release key. With it empty nothing is ever installed.
RELEASE_KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOhjuYRPlhQT3UYcDcigHOBAHe9l0Qe71y7B1hJMph3X"
SIGNER = "simpleclip-release"
NAMESPACE = "sc-vault"
FILES = ("server.py", "updater.py")
MAX_FILE = 2 * 1024 * 1024
# An upload that grew this recently is still going, so the restart waits.
BUSY_SECONDS = 600


class Refused(Exception):
    pass


def fetch(source, name):
    if source.startswith("https://"):
        request = urllib.request.Request(f"{source}/{name}", headers={"User-Agent": "sc-vault"})
        with urllib.request.urlopen(request, timeout=30) as answer:
            if not answer.geturl().startswith("https://"):
                raise Refused("the release address left HTTPS")
            data = answer.read(MAX_FILE + 1)
    elif "://" in source:
        raise Refused("releases are only fetched over HTTPS or from a folder")
    else:
        data = (Path(source) / name).read_bytes()
    if len(data) > MAX_FILE:
        raise Refused(f"{name} is far too big")
    return data


def check_signature(manifest, signature, signers, work):
    sig = work / "vault.json.sig"
    sig.write_bytes(signature)
    done = subprocess.run(
        ["ssh-keygen", "-Y", "verify", "-f", str(signers), "-I", SIGNER, "-n", NAMESPACE, "-s", str(sig)],
        input=manifest, capture_output=True, timeout=30, check=False,
    )
    if done.returncode != 0:
        raise Refused("the signature is wrong, so nothing was installed")


def number(version):
    parts = version.split(".") if isinstance(version, str) else []
    if len(parts) != 3 or not all(p.isascii() and p.isdigit() and len(p) < 6 for p in parts):
        raise Refused("the release has no sensible version")
    return tuple(int(p) for p in parts)


def read_release(source, signers, work):
    manifest = fetch(source, "vault.json")
    check_signature(manifest, fetch(source, "vault.json.sig"), signers, work)
    release = json.loads(manifest)
    number(release.get("version"))
    files = release.get("files")
    if not isinstance(files, dict) or set(files) != set(FILES):
        raise Refused("the release does not list the expected files")
    return release


def download(source, release, into):
    for name in FILES:
        data = fetch(source, name)
        if hashlib.sha256(data).hexdigest() != release["files"][name]:
            raise Refused(f"{name} does not match its checksum")
        (into / name).write_bytes(data)


def try_out(new, root, work):
    """Lets the new server open a copy of the index."""
    copy = work / "trial"
    copy.mkdir()
    if (root / "index.sqlite").exists():
        import sqlite3

        source = sqlite3.connect(root / "index.sqlite")
        target = sqlite3.connect(copy / "index.sqlite")
        try:
            source.backup(target)
        finally:
            target.close()
            source.close()
    done = subprocess.run(
        [sys.executable, "-B", str(new / "server.py"), "--root", str(copy), "selfcheck"],
        capture_output=True, text=True, timeout=300, check=False,
    )
    if done.returncode != 0:
        raise Refused(f"the new server could not read this vault: {done.stderr.strip()[-300:]}")


def busy(root):
    now = time.time()
    for part in (root / "uploads").glob("*.part"):
        try:
            if now - part.stat().st_mtime < BUSY_SECONDS:
                return True
        except OSError:
            pass
    return False


class Service:
    """The running vault, as systemd knows it."""

    def __init__(self, name, port):
        self.name, self.port = name, port

    def _run(self, *args):
        return subprocess.run(["systemctl", "--user", *args, self.name], timeout=120, check=False).returncode == 0

    def stop(self):
        if not self._run("stop"):
            raise Refused("couldn't stop the vault")

    def start(self):
        self._run("start")

    def healthy(self):
        for _ in range(3):
            time.sleep(3)
            if not self._run("is-active", "--quiet"):
                return False
        try:
            socket.create_connection(("127.0.0.1", self.port), 5).close()
        except OSError:
            return False
        return True


def copy_whole(source, to):
    """Under a passing name first, so `to` is a whole copy or not there at all."""
    temp = to.with_name(f".{to.name}.copying")
    # The vault can write in its own folder, so this could be a link leading out.
    temp.unlink(missing_ok=True)
    try:
        shutil.copy2(source, temp)
        os.replace(temp, to)
    finally:
        temp.unlink(missing_ok=True)


def swap(new, here, root, service):
    """Puts the new files in place. If the vault does not come back healthy, the
    old files and the old index return."""
    service.stop()
    old = here / "previous"
    shutil.rmtree(old, ignore_errors=True)
    old.mkdir(mode=0o700)
    index = root / "index.sqlite"
    try:
        for name in FILES:
            if (here / name).exists():
                copy_whole(here / name, old / name)
        if index.exists():
            copy_whole(index, old / "index.sqlite")
        for name in FILES:
            os.replace(new / name, here / name)
        service.start()
        if service.healthy():
            return True
    except BaseException:
        restore(old, here, index, service)
        raise
    restore(old, here, index, service)
    if not service.healthy():
        raise Refused("the new version did not start, and the old one has not come back either. Check the vault")
    return False


def restore(old, here, index, service):
    try:
        service.stop()
    except Refused:
        pass
    try:
        for name in FILES:
            if (old / name).exists():
                copy_whole(old / name, here / name)
        if (old / "index.sqlite").exists():
            ready = index.with_name("index.restored")
            copy_whole(old / "index.sqlite", ready)
            for extra in ("-journal", "-wal", "-shm"):
                Path(f"{index}{extra}").unlink(missing_ok=True)
            os.replace(ready, index)
    finally:
        service.start()


def run(root, program, current, args, service=None):
    """Returns the exit code."""
    root, here = Path(root).resolve(), Path(program).parent
    source = (args.source or SOURCE).rstrip("/")
    try:
        # Beside the program, so the final move cannot cross disks.
        with tempfile.TemporaryDirectory(prefix=".update-", dir=here) as temp:
            work = Path(temp)
            if args.signers:
                signers = Path(args.signers)
            elif RELEASE_KEY:
                signers = work / "signers"
                signers.write_text(f"{SIGNER} {RELEASE_KEY}\n", "utf-8")
            else:
                raise Refused("this copy has no release key yet, so it cannot check updates")
            release = read_release(source, signers, work)
            version = release["version"]
            # Never backwards: an old signed release may have a known fault.
            if number(version) <= number(current):
                print(f"The vault is up to date ({current}).")
                return 0
            if args.check:
                print(f"Version {version} is available. This vault runs {current}.")
                return 0
            if busy(root):
                print("Someone is uploading, so the update waits for the next run.")
                return 0
            new = work / "new"
            new.mkdir()
            download(source, release, new)
            try_out(new, root, work)
            if not swap(new, here, root, service or Service(args.service, args.port)):
                raise Refused(f"version {version} did not start properly, so {current} was put back")
            print(f"Updated the vault from {current} to {version}.")
            return 0
    except (Refused, OSError, ValueError, subprocess.SubprocessError) as problem:
        print(f"Update failed: {problem}", file=sys.stderr)
        return 1
