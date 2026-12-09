#!/usr/bin/env python3
"""SimpleClip vault: a small private clip store for you and your friends.

One file, standard library only. It speaks plain HTTP and is meant to sit
either on a home network you trust or behind something that adds HTTPS
(for example a Cloudflare Tunnel). Read README.md and ../SECURITY.md first.

    server.py --root DIR init --quota-gb 100
    server.py --root DIR add-user alex --url https://vault.example.com
    server.py --root DIR serve
"""

import argparse
import base64
import hashlib
import hmac
import ipaddress
import json
import os
import re
import secrets
import shutil
import signal
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, urlsplit

VERSION = "1.8.0"
# The shape of the data on disk. Raise it when a change needs the database
# altered, and add the step to MIGRATIONS.
FORMAT = 1
# What this server can do, so an app can tell without guessing from the version.
FEATURES = ("meta", "thumbs", "ranges", "pieces", "sharing", "files", "lan")
BACKUPS_KEPT = 5
GB = 1_000_000_000
MEDIA = ("mp4", "mkv", "mov", "webm", "png", "jpg", "jpeg")
ROLES = ("viewer", "member", "admin")
MAX_CHUNK = 32 * 1024 * 1024
# Size of each read and write while a clip moves in or out.
BLOCK = 1024 * 1024
NONCE = re.compile(r"^[0-9a-f]{16,64}$")
# Pieces of one upload that may arrive at the same time.
PIECES_AT_ONCE = 4
MAX_PIECES = 100_000
# How long a member counts as sharing after last saying so.
SHARING_SECONDS = 90
INVITE_CODE = re.compile(r"^SC1-[A-Za-z0-9_-]{40,600}$")
MAX_THUMB = 512 * 1024
MAX_NOTE = 2000
MAX_TAGS = 8
MAX_WALK = 20000
MAX_JSON = 64 * 1024
MAX_DEPTH = 8
MAX_ENTRIES = 5000
MAX_FOLDERS = 5000
MAX_UPLOADS_PER_USER = 4
UPLOAD_TTL = 24 * 3600
MAX_CONNECTIONS = 64
FAIL_LIMIT = 12
FAIL_WINDOW = 600
USER_NAME = re.compile(r"^[a-z0-9][a-z0-9_-]{0,31}$")
RESERVED = re.compile(r"^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\..*)?$", re.I)
SHA256 = re.compile(r"^[0-9a-f]{64}$")
UPLOAD_ID = re.compile(r"^[0-9a-f]{32}$")

DEFAULTS = {
    "name": "SimpleClip vault",
    "quota_gb": 100,
    "reserve_gb": 5,
    "max_file_gb": 8,
    "trash_days": 7,
    "make_previews": True,
    # Whether members may upload any kind of file, not only clips and pictures.
    "other_files": False,
}
PREVIEW_SECONDS = 30
# The reader to use is fixed by the file's type, so a file cannot pick a more
# dangerous one for itself, such as a playlist that opens other files.
DEMUXERS = {"mp4": "mov", "mov": "mov", "mkv": "matroska", "webm": "matroska",
            "png": "png_pipe", "jpg": "jpeg_pipe", "jpeg": "jpeg_pipe"}


class Fail(Exception):
    def __init__(self, status, message):
        super().__init__(message)
        self.status = status
        self.message = message


def check_segment(part):
    bad = (
        not part
        or len(part) > 120
        or len(part.encode("utf-8", "surrogatepass")) > 230
        or part[0] in ". "
        or part[-1] in ". "
        or RESERVED.match(part)
        or any(c in '/\\:*?"<>|' or not c.isprintable() for c in part)
    )
    if bad:
        raise Fail(400, "that name is not allowed")
    return part


def numbered(name, n):
    """'clip-2.mp4', with the stem cut so the result is still a legal name."""
    stem, dot, ext = name.rpartition(".")
    if not dot:
        stem, ext = ext, ""
    tail = f"-{n}.{ext}" if ext else f"-{n}"
    while stem and (len(stem + tail) > 120 or len((stem + tail).encode("utf-8", "surrogatepass")) > 230):
        stem = stem[:-1]
    return check_segment((stem.rstrip(". ") or "clip") + tail)


def is_media(name):
    return "." in name and name.rsplit(".", 1)[1].lower() in MEDIA


def extension(name):
    return name.rsplit(".", 1)[1].lower() if "." in name else ""


def looks_like_media(path, name):
    with open(path, "rb") as handle:
        head = handle.read(12)
    if len(head) < 12:
        return False
    ext = name.rsplit(".", 1)[1].lower()
    if ext in ("mp4", "mov"):
        return head[4:8] in (b"ftyp", b"moov", b"mdat", b"wide", b"free")
    if ext in ("mkv", "webm"):
        return head[:4] == b"\x1a\x45\xdf\xa3"
    if ext == "png":
        return head[:8] == b"\x89PNG\r\n\x1a\n"
    return head[:3] == b"\xff\xd8\xff"


def token_hash(token):
    return hashlib.sha256(token.encode()).hexdigest()


def write_json(path, value):
    temp = path.with_suffix(".tmp")
    fd = os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as handle:
        json.dump(value, handle, indent=2)
    os.replace(temp, path)


def clean_line(value, limit, keep_newlines=False):
    if not isinstance(value, str):
        return ""
    return "".join(c for c in value if c.isprintable() or (keep_newlines and c == "\n"))[:limit].strip()


def clean_meta(value):
    """What the app may remember about a clip: a note, bookmarks, the game and
    when it was recorded. Anything else is dropped."""
    if not isinstance(value, dict):
        return {}
    out = {}
    note = clean_line(value.get("note"), MAX_NOTE, keep_newlines=True)
    if note:
        out["note"] = note
    game = clean_line(value.get("game"), 60)
    if game:
        out["game"] = game
    taken = value.get("taken")
    if type(taken) is int and 0 < taken < 10**11:
        out["taken"] = taken
    tags = []
    for tag in value.get("tags") if isinstance(value.get("tags"), list) else []:
        if not isinstance(tag, dict):
            continue
        name = clean_line(tag.get("name"), 30)
        color = tag.get("color")
        good = isinstance(color, list) and len(color) == 3 and all(type(c) is int and 0 <= c <= 255 for c in color)
        if name and good and all(t["name"] != name for t in tags):
            tags.append({"name": name, "color": color})
    if tags:
        out["tags"] = tags[:MAX_TAGS]
    return out


def parse_range(header, size):
    """(start, end) for one "bytes=a-b" range, None for the whole file."""
    if not header:
        return None
    found = re.fullmatch(r"bytes=([0-9]{0,15})-([0-9]{0,15})", header.strip())
    if not found or found.group(1) == found.group(2) == "":
        return None
    first, last = found.group(1), found.group(2)
    if first == "":
        start, end = max(size - int(last), 0), size - 1
    else:
        start, end = int(first), min(int(last), size - 1) if last else size - 1
    if start >= size or end < start:
        raise Fail(416, "that part of the clip does not exist")
    return start, end


def small_process():
    """Limits for the preview maker, which reads files other people sent."""
    import resource

    os.nice(10)
    resource.setrlimit(resource.RLIMIT_CPU, (PREVIEW_SECONDS, PREVIEW_SECONDS))
    resource.setrlimit(resource.RLIMIT_AS, (1536 * 1024 * 1024, 1536 * 1024 * 1024))
    resource.setrlimit(resource.RLIMIT_FSIZE, (MAX_THUMB * 4, MAX_THUMB * 4))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def cut_off_prefix():
    """How to start a program with no network at all, where the system allows
    it without extra rights. The preview maker needs only the one file."""
    unshare = shutil.which("unshare") if os.name == "posix" else None
    if unshare:
        prefix = [unshare, "--user", "--net"]
        try:
            if subprocess.run([*prefix, "true"], capture_output=True, timeout=10, check=False).returncode == 0:
                return prefix
        except (OSError, subprocess.SubprocessError):
            pass
    return []


def first_format(db):
    db.execute(
        "CREATE TABLE IF NOT EXISTS items "
        "(path TEXT PRIMARY KEY, is_dir INTEGER, owner TEXT, size INTEGER, sha256 TEXT, added INTEGER)"
    )
    columns = [row[1] for row in db.execute("PRAGMA table_info(items)")]
    if "meta" not in columns:
        db.execute("ALTER TABLE items ADD COLUMN meta TEXT NOT NULL DEFAULT ''")


# MIGRATIONS[n] takes the data from format n to n + 1.
MIGRATIONS = (first_format,)


def back_up_index(root, label):
    """A safe copy of the index, even while it is in use. Returns its path."""
    folder = root / "backups"
    folder.mkdir(mode=0o700, exist_ok=True)
    to = folder / f"index-{time.strftime('%Y%m%d-%H%M%S')}-{label}-{secrets.token_hex(3)}.sqlite"
    source = sqlite3.connect(root / "index.sqlite")
    target = sqlite3.connect(to)
    try:
        source.backup(target)
    finally:
        target.close()
        source.close()
    os.chmod(to, 0o600)
    old = sorted(folder.glob("index-*.sqlite"), key=lambda p: p.stat().st_mtime)
    for extra in old[:-BACKUPS_KEPT]:
        extra.unlink(missing_ok=True)
    return to


def upgrade_data(root):
    """Brings the index up to this server's format, keeping a copy first."""
    path = root / "index.sqlite"
    existed = path.exists()
    db = sqlite3.connect(path, check_same_thread=False)
    have = db.execute("PRAGMA user_version").fetchone()[0]
    if have > FORMAT:
        db.close()
        raise SystemExit(
            f"This vault's data is format {have}, newer than this server understands ({FORMAT}). "
            "Update the server."
        )
    if have < FORMAT:
        if existed:
            back_up_index(root, f"format{have}")
        for step in range(have, FORMAT):
            MIGRATIONS[step](db)
            db.execute(f"PRAGMA user_version = {step + 1}")
            db.commit()
    return db


class Vault:
    """All rules about who may do what live here, apart from HTTP."""

    def __init__(self, root):
        self.root = Path(root).resolve()
        self.config_path = self.root / "config.json"
        self.users_path = self.root / "users.json"
        if not self.config_path.exists():
            raise SystemExit(f"{self.root} is not a vault. Run `init` first.")
        self.config = {**DEFAULTS, **json.loads(self.config_path.read_text("utf-8"))}
        if not self.config.get("id"):
            # Lets an app tell this vault from any other machine at a LAN address.
            raw = json.loads(self.config_path.read_text("utf-8"))
            raw["id"] = secrets.token_hex(16)
            write_json(self.config_path, raw)
            self.config["id"] = raw["id"]
        self.files = self.root / "files"
        self.uploads_dir = self.root / "uploads"
        self.trash = self.root / "trash"
        self.thumbs = self.root / "thumbs"
        for folder in (self.files / "shared", self.files / "private", self.uploads_dir, self.trash, self.thumbs):
            folder.mkdir(parents=True, exist_ok=True)
        self.lock = threading.RLock()
        self.db = upgrade_data(self.root)
        self.uploads = {}
        # Who is sharing right now, and their invite code. Memory only: it is
        # never written to disk or the log.
        self.sharing = {}
        self.ffmpeg = shutil.which("ffmpeg") if self.config["make_previews"] else None
        self.cut_off = cut_off_prefix() if self.ffmpeg else []
        self.no_preview = set()
        self.preview_turn = threading.Lock()
        for stale in self.uploads_dir.glob("*.part"):
            stale.unlink(missing_ok=True)
        self.clean()

    # -- users -------------------------------------------------------------

    def users(self):
        # Read every time, so removing someone takes effect at once.
        if not self.users_path.exists():
            return []
        return json.loads(self.users_path.read_text("utf-8")).get("users", [])

    def login(self, token):
        digest = token_hash(token)
        found = None
        for user in self.users():
            if hmac.compare_digest(user["token_sha256"], digest):
                found = user
        return found

    # -- paths -------------------------------------------------------------

    def resolve(self, user, virtual, allow_top=True):
        """Turns 'shared/a' or 'mine/a' into (key, real path)."""
        parts = [p for p in str(virtual or "").split("/") if p]
        if not parts or parts[0] not in ("shared", "mine"):
            raise Fail(400, "paths start with shared or mine")
        if len(parts) > MAX_DEPTH:
            raise Fail(400, "folders are nested too deeply")
        for part in parts[1:]:
            check_segment(part)
        if not allow_top and len(parts) == 1:
            raise Fail(400, "the top folders cannot be changed")
        if parts[0] == "mine":
            if user["role"] == "viewer":
                raise Fail(403, "viewers have no private folder")
            base = ["private", user["name"]]
            (self.files / "private" / user["name"]).mkdir(exist_ok=True)
        else:
            base = ["shared"]
        real = self.files.joinpath(*base, *parts[1:])
        probe = self.files
        for part in [*base, *parts[1:]]:
            probe = probe / part
            if probe.is_symlink():
                raise Fail(403, "links are not followed")
        return "/".join([*base, *parts[1:]]), real

    def row(self, key):
        return self.db.execute(
            "SELECT is_dir, owner, size, sha256, added FROM items WHERE path = ?", (key,)
        ).fetchone()

    def under(self, key):
        prefix = key + "/"
        return self.db.execute(
            "SELECT path, is_dir, owner, size FROM items WHERE substr(path, 1, ?) = ?",
            (len(prefix), prefix),
        ).fetchall()

    def can_change(self, user, key):
        if user["role"] == "viewer":
            return False
        if key.startswith(f"private/{user['name']}/"):
            return True
        if not key.startswith("shared/"):
            return False
        if user["role"] == "admin":
            return True
        row = self.row(key)
        if not row or row[1] != user["name"]:
            return False
        # Only folders have anything inside, and looking is not free.
        return not row[0] or all(child[2] == user["name"] for child in self.under(key))

    def require_write(self, user):
        if user["role"] == "viewer":
            raise Fail(403, "your key can only look and download")

    # -- space -------------------------------------------------------------

    def used(self, owner=None):
        sql = "SELECT COALESCE(SUM(size), 0) FROM items WHERE is_dir = 0"
        args = ()
        if owner is not None:
            sql += " AND owner = ?"
            args = (owner,)
        return self.db.execute(sql, args).fetchone()[0]

    def pending(self, owner=None):
        return sum(u["size"] for u in self.uploads.values() if owner is None or u["user"] == owner)

    def other_files_setting(self):
        """The vault-wide choice, read fresh so changing it needs no restart."""
        try:
            value = json.loads(self.config_path.read_text("utf-8")).get("other_files", False)
        except (OSError, ValueError):
            value = False
        return value is True

    def other_files_for(self, user):
        """Whether this person may add files that are not clips or pictures. A
        choice made for them beats the one for the whole vault."""
        if user["role"] == "viewer":
            return False
        own = user.get("other_files")
        return own if isinstance(own, bool) else self.other_files_setting()

    def set_other_files(self, user, allowed):
        if user["role"] != "admin":
            raise Fail(403, "only an admin can change that")
        if not isinstance(allowed, bool):
            raise Fail(400, "say true or false")
        with self.lock:
            config = json.loads(self.config_path.read_text("utf-8"))
            config["other_files"] = allowed
            write_json(self.config_path, config)

    def proof(self, nonce):
        """Shows a caller who already knows this vault's id that this is it,
        without saying what the id is."""
        return hashlib.sha256(f"{self.config['id']}:{nonce}".encode()).hexdigest()

    def info(self, user):
        with self.lock:
            extra = {"other_files_setting": self.other_files_setting()} if user["role"] == "admin" else {}
            return {
                **extra,
                "other_files": self.other_files_for(user),
                "name": self.config["name"],
                "id": self.config["id"],
                "user": user["name"],
                "role": user["role"],
                "quota": int(self.config["quota_gb"] * GB),
                "used": self.used(),
                "user_quota": int(user.get("quota_gb", 0) * GB),
                "user_used": self.used(user["name"]),
                "max_file": int(self.config["max_file_gb"] * GB),
                "trash_days": self.config["trash_days"],
                "version": VERSION,
                "features": list(FEATURES),
            }

    # -- actions -----------------------------------------------------------

    def listing(self, user, virtual):
        with self.lock:
            key, real = self.resolve(user, virtual)
            if not real.is_dir():
                raise Fail(404, "no such folder")
            out = []
            for child in sorted(real.iterdir(), key=lambda p: p.name.lower()):
                child_key = f"{key}/{child.name}"
                row = self.row(child_key)
                if row is None or child.is_symlink():
                    continue
                out.append(self.entry(user, child_key, child.name, row))
                if len(out) >= MAX_ENTRIES:
                    break
            return out

    def entry(self, user, key, name, row):
        meta = self.db.execute("SELECT meta FROM items WHERE path = ?", (key,)).fetchone()[0]
        sha = row[3]
        return {
            "name": name,
            "dir": bool(row[0]),
            "owner": row[1],
            "size": row[2],
            "added": row[4],
            "sha": sha,
            "other": not row[0] and not is_media(name),
            "thumb": bool(sha) and is_media(name) and ((self.thumbs / sha).is_file()
                                                       or (bool(self.ffmpeg) and sha not in self.no_preview)),
            "meta": json.loads(meta) if meta else {},
            "can_change": self.can_change(user, key),
        }

    def walk(self, user, virtual):
        """Everything below a folder, each with its path inside it."""
        with self.lock:
            key, real = self.resolve(user, virtual)
            if not real.is_dir():
                raise Fail(404, "no such folder")
            out = []
            for path, *_ in sorted(self.under(key))[:MAX_WALK]:
                row = self.row(path)
                inner = path[len(key) + 1:]
                item = self.entry(user, path, inner.rsplit("/", 1)[-1], row)
                item["path"] = inner
                out.append(item)
            return out

    def set_meta(self, user, virtual, meta):
        with self.lock:
            self.require_write(user)
            key, _ = self.resolve(user, virtual, allow_top=False)
            if self.row(key) is None:
                raise Fail(404, "not found")
            if not self.can_change(user, key):
                raise Fail(403, "that belongs to someone else")
            self.db.execute("UPDATE items SET meta = ? WHERE path = ?", (json.dumps(clean_meta(meta)), key))
            self.db.commit()

    def free_name(self, parent, name):
        out, n = name, 2
        while (parent / out).exists():
            out, n = numbered(name, n), n + 1
        return out

    def move(self, user, virtual, folder):
        with self.lock:
            self.require_write(user)
            key, real = self.resolve(user, virtual, allow_top=False)
            row = self.row(key)
            if row is None:
                raise Fail(404, "not found")
            if not self.can_change(user, key):
                raise Fail(403, "that belongs to someone else")
            dest_key, dest = self.resolve(user, folder)
            if not dest.is_dir():
                raise Fail(404, "no such folder")
            if dest_key == key.rsplit("/", 1)[0]:
                return real.name
            if dest_key == key or dest_key.startswith(key + "/"):
                raise Fail(409, "a folder cannot go inside itself")
            name = real.name
            if (dest / name).exists():
                if row[0]:
                    raise Fail(409, "that name is taken")
                name = self.free_name(dest, name)
            children = self.under(key)
            new_key = f"{dest_key}/{name}"
            moved = [key, *[c[0] for c in children]]
            # Private keys are one part longer than the path people see.
            extra = 1 if new_key.startswith("private/") else 0
            if any(len((new_key + old[len(key):]).split("/")) - extra > MAX_DEPTH for old in moved):
                raise Fail(400, "folders are nested too deeply")
            os.rename(real, dest / name)
            private = new_key.startswith("private/")
            for old in moved:
                self.db.execute("UPDATE items SET path = ? WHERE path = ?", (new_key + old[len(key):], old))
                if private:
                    self.db.execute("UPDATE items SET owner = ? WHERE path = ?",
                                    (user["name"], new_key + old[len(key):]))
            self.db.commit()
            return name

    def copy(self, user, virtual, folder):
        with self.lock:
            self.require_write(user)
            real, size, sha = self.file_for_download(user, virtual)
            dest_key, dest = self.resolve(user, folder)
            if not dest.is_dir():
                raise Fail(404, "no such folder")
            self.check_space(user, size)
            name = self.free_name(dest, real.name)
            key, _ = self.resolve(user, virtual, allow_top=False)
            meta = self.db.execute("SELECT meta FROM items WHERE path = ?", (key,)).fetchone()[0]
            shutil.copyfile(real, dest / name)
            self.db.execute(
                "INSERT OR REPLACE INTO items (path, is_dir, owner, size, sha256, added, meta) "
                "VALUES (?, 0, ?, ?, ?, ?, ?)",
                (f"{dest_key}/{name}", user["name"], size, sha, int(time.time()), meta))
            self.db.commit()
            return name

    def check_space(self, user, size):
        if self.used() + self.pending() + size > self.config["quota_gb"] * GB:
            raise Fail(507, "the vault is full")
        limit = user.get("quota_gb", 0) * GB
        if limit and self.used(user["name"]) + self.pending(user["name"]) + size > limit:
            raise Fail(507, "you have used all of your space")
        free = shutil.disk_usage(self.root).free
        if free - self.pending() - size < self.config["reserve_gb"] * GB:
            raise Fail(507, "the server's disk is nearly full")

    def put_thumb(self, user, virtual, data):
        with self.lock:
            self.require_write(user)
            key, _ = self.resolve(user, virtual, allow_top=False)
            row = self.row(key)
            if row is None or row[0] or not is_media(key):
                raise Fail(404, "no such clip")
            if not self.can_change(user, key):
                raise Fail(403, "that belongs to someone else")
            if not (data.startswith(b"\x89PNG\r\n\x1a\n") or data.startswith(b"\xff\xd8\xff")):
                raise Fail(415, "a preview must be a picture")
            target = self.thumbs / row[3]
            # Previews are shared by identical clips, so the first one stays.
            if not target.exists():
                temp = self.thumbs / f"{secrets.token_hex(8)}.tmp"
                temp.write_bytes(data)
                os.replace(temp, target)

    def thumb(self, user, virtual):
        with self.lock:
            _, _, sha = self.file_for_download(user, virtual)
            key, _ = self.resolve(user, virtual, allow_top=False)
        target = self.thumbs / sha
        if not target.is_file() and not self.make_preview(key):
            raise Fail(404, "no preview")
        return target.read_bytes()

    def file_for_download(self, user, virtual):
        with self.lock:
            key, real = self.resolve(user, virtual, allow_top=False)
            row = self.row(key)
            if row is None or row[0] or not real.is_file():
                raise Fail(404, "no such clip")
            return real, row[2], row[3]

    def make_folder(self, user, virtual):
        with self.lock:
            self.require_write(user)
            key, real = self.resolve(user, virtual, allow_top=False)
            parent = real.parent
            if not parent.is_dir():
                raise Fail(404, "no such folder")
            if real.exists():
                raise Fail(409, "that name is taken")
            count = self.db.execute("SELECT COUNT(*) FROM items WHERE is_dir = 1").fetchone()[0]
            if count >= MAX_FOLDERS:
                raise Fail(409, "the vault has too many folders")
            real.mkdir()
            self.db.execute(
                "INSERT OR REPLACE INTO items (path, is_dir, owner, size, sha256, added) VALUES (?, 1, ?, 0, '', ?)",
                (key, user["name"], int(time.time())),
            )
            self.db.commit()

    def rename(self, user, virtual, new_name):
        with self.lock:
            key, real = self.resolve(user, virtual, allow_top=False)
            if self.row(key) is None:
                raise Fail(404, "not found")
            if not self.can_change(user, key):
                raise Fail(403, "that belongs to someone else")
            check_segment(new_name)
            is_dir = self.row(key)[0]
            if not is_dir and extension(new_name) != real.suffix[1:].lower():
                raise Fail(400, "keep the same file type")
            target = real.with_name(new_name)
            if target.exists():
                raise Fail(409, "that name is taken")
            new_key = f"{key.rsplit('/', 1)[0]}/{new_name}"
            children = self.under(key)
            os.rename(real, target)
            for old in [key, *[c[0] for c in children]]:
                self.db.execute(
                    "UPDATE items SET path = ? WHERE path = ?", (new_key + old[len(key):], old)
                )
            self.db.commit()

    def delete(self, user, virtual):
        with self.lock:
            key, real = self.resolve(user, virtual, allow_top=False)
            if self.row(key) is None:
                raise Fail(404, "not found")
            if not self.can_change(user, key):
                raise Fail(403, "that belongs to someone else")
            bin_dir = self.trash / f"{int(time.time())}-{secrets.token_hex(4)}"
            bin_dir.mkdir()
            write_json(bin_dir / "info.json", {"path": key, "deleted_by": user["name"]})
            shutil.move(str(real), str(bin_dir / real.name))
            for old in [key, *[c[0] for c in self.under(key)]]:
                self.db.execute("DELETE FROM items WHERE path = ?", (old,))
            self.db.commit()
            self.clean()

    def clean(self):
        """Empties old trash and forgets abandoned uploads. Trash is kept to
        about a tenth of the quota, oldest going first."""
        with self.lock:
            now = time.time()
            for key, upload in list(self.uploads.items()):
                if now - upload["touched"] > UPLOAD_TTL:
                    self.drop_upload(key)
            wanted = {r[0] for r in self.db.execute("SELECT sha256 FROM items WHERE is_dir = 0")}
            for thumb in self.thumbs.iterdir():
                # Kept a while, so a clip restored from the trash still has one.
                if thumb.name not in wanted and now - thumb.stat().st_mtime > self.config["trash_days"] * 86400:
                    thumb.unlink(missing_ok=True)
            bins = []
            for entry in self.trash.iterdir():
                stamp = entry.name.split("-")[0]
                if not entry.is_dir() or not stamp.isdigit():
                    continue
                size = sum(f.stat().st_size for f in entry.rglob("*") if f.is_file())
                bins.append((int(stamp), entry.name, entry, size))
            bins.sort(key=lambda b: (b[2].stat().st_mtime_ns, b[1]))
            total = sum(b[3] for b in bins)
            cap = self.config["quota_gb"] * GB / 10
            for at, (stamp, _, entry, size) in enumerate(bins):
                # The latest deletion survives the size cap, so a mistake can be undone.
                over = total > cap and at < len(bins) - 1
                if now - stamp > self.config["trash_days"] * 86400 or over:
                    shutil.rmtree(entry, ignore_errors=True)
                    total -= size

    # -- previews ----------------------------------------------------------

    def picture_of(self, source, ext):
        """One small PNG taken from a clip, or None."""
        for seek in ("1", "0"):
            command = [
                *self.cut_off, self.ffmpeg, "-nostdin", "-v", "error", "-protocol_whitelist", "file",
                "-f", DEMUXERS[ext],
                *(["-ss", seek] if DEMUXERS[ext] in ("mov", "matroska") else []),
                "-i", "file:" + str(source), "-frames:v", "1", "-an", "-sn",
                "-vf", "scale='min(480,iw)':-2", "-threads", "2",
                "-f", "image2pipe", "-c:v", "png", "pipe:1",
            ]
            try:
                done = subprocess.run(
                    command, capture_output=True, timeout=PREVIEW_SECONDS + 5,
                    preexec_fn=small_process if os.name == "posix" else None,
                    env={"PATH": os.environ.get("PATH", "")}, check=False,
                )
            except (OSError, subprocess.SubprocessError):
                return None
            data = done.stdout
            if done.returncode == 0 and data.startswith(b"\x89PNG") and len(data) <= MAX_THUMB:
                return data
        return None

    def make_preview(self, key):
        """Makes the preview of one clip if it has none. True if it now has one."""
        if not self.ffmpeg:
            return False
        with self.lock:
            row = self.row(key)
            if row is None or row[0] or not is_media(key):
                return False
            sha = row[3]
            if (self.thumbs / sha).is_file():
                return True
            if sha in self.no_preview:
                return False
            source = self.files.joinpath(*key.split("/"))
        # One at a time, and outside the main lock so the vault keeps working.
        with self.preview_turn:
            if (self.thumbs / sha).is_file():
                return True
            data = self.picture_of(source, key.rsplit(".", 1)[1].lower())
        if data is None:
            self.no_preview.add(sha)
            return False
        with self.lock:
            if not (self.thumbs / sha).exists():
                temp = self.thumbs / f"{secrets.token_hex(8)}.tmp"
                temp.write_bytes(data)
                os.replace(temp, self.thumbs / sha)
        return True

    def missing_previews(self):
        with self.lock:
            rows = self.db.execute("SELECT path, sha256 FROM items WHERE is_dir = 0").fetchall()
        return [p for p, sha in rows
                if is_media(p) and not (self.thumbs / sha).is_file() and sha not in self.no_preview]

    def make_missing_previews(self):
        made = 0
        for key in self.missing_previews():
            made += self.make_preview(key)
        return made

    # -- who is sharing ----------------------------------------------------

    def say_sharing(self, user, code):
        if not isinstance(code, str) or not INVITE_CODE.match(code):
            raise Fail(400, "that is not an invite code")
        with self.lock:
            self.sharing[user["name"]] = (code, time.time())

    def stop_sharing(self, user):
        with self.lock:
            self.sharing.pop(user["name"], None)

    def who_is_sharing(self, user):
        """Everyone else sharing now, leaving out anyone no longer a member."""
        members = {u["name"] for u in self.users()}
        with self.lock:
            now = time.time()
            self.sharing = {name: (code, at) for name, (code, at) in self.sharing.items()
                            if now - at < SHARING_SECONDS and name in members}
            return [{"user": name, "code": code}
                    for name, (code, _) in sorted(self.sharing.items()) if name != user["name"]]

    # -- uploads -----------------------------------------------------------

    def start_upload(self, user, folder, name, size, sha256, meta=None):
        with self.lock:
            self.require_write(user)
            self.clean()
            _, parent = self.resolve(user, folder)
            if not parent.is_dir():
                raise Fail(404, "no such folder")
            check_segment(name)
            if not is_media(name) and not self.other_files_for(user):
                raise Fail(415, "only clips and screenshots are allowed")
            least = 12 if is_media(name) else 1
            if type(size) is not int or size < least or size > self.config["max_file_gb"] * GB:
                raise Fail(413, "that file is too big or empty")
            if not isinstance(sha256, str) or not SHA256.match(sha256):
                raise Fail(400, "bad checksum")
            mine = [u for u in self.uploads.values() if u["user"] == user["name"]]
            if len(mine) >= MAX_UPLOADS_PER_USER:
                oldest = min((k for k, u in self.uploads.items() if u["user"] == user["name"]),
                             key=lambda k: self.uploads[k]["touched"])
                self.drop_upload(oldest)
            self.check_space(user, size)
            upload_id = secrets.token_hex(16)
            part = self.uploads_dir / f"{upload_id}.part"
            part.touch(mode=0o600)
            self.uploads[upload_id] = {
                "user": user["name"], "folder": folder, "name": name, "size": size,
                "sha256": sha256, "part": part, "done": 0, "taken": {}, "busy": 0, "finishing": False,
                "touched": time.time(),
                "meta": clean_meta(meta),
            }
            return upload_id

    def upload_of(self, user, upload_id):
        upload = self.uploads.get(upload_id)
        if upload is None or upload["user"] != user["name"]:
            raise Fail(404, "no such upload")
        return upload

    def drop_upload(self, upload_id):
        upload = self.uploads.pop(upload_id, None)
        if upload:
            upload["part"].unlink(missing_ok=True)

    def claim_chunk(self, user, upload_id, offset, length):
        """Reserves a piece of an upload. Pieces may come in any order and a few
        at a time, but never over one another, so when their sizes add up to
        the whole, the whole has arrived."""
        with self.lock:
            self.require_write(user)
            upload = self.upload_of(user, upload_id)
            if length <= 0 or length > MAX_CHUNK or offset + length > upload["size"]:
                raise Fail(413, "bad chunk size")
            taken = upload["taken"]
            if (upload["finishing"] or upload["busy"] >= PIECES_AT_ONCE or len(taken) >= MAX_PIECES
                    or any(offset < at + n and at < offset + length for at, n in taken.items())):
                raise Fail(409, "wrong place in the upload")
            taken[offset] = length
            upload["busy"] += 1
            return upload

    def end_chunk(self, upload, offset, arrived):
        with self.lock:
            upload["busy"] -= 1
            if arrived:
                upload["done"] += upload["taken"][offset]
                upload["touched"] = time.time()
            else:
                del upload["taken"][offset]

    def finish_upload(self, user, upload_id):
        with self.lock:
            self.require_write(user)
            upload = self.upload_of(user, upload_id)
            if upload["busy"] or upload["finishing"] or upload["done"] != upload["size"]:
                raise Fail(409, "the upload is not complete")
            upload["finishing"] = True
        digest = hashlib.sha256()
        with open(upload["part"], "rb") as handle:
            for block in iter(lambda: handle.read(1 << 20), b""):
                digest.update(block)
        with self.lock:
            try:
                if digest.hexdigest() != upload["sha256"]:
                    raise Fail(422, "the upload arrived damaged")
                if is_media(upload["name"]) and not looks_like_media(upload["part"], upload["name"]):
                    raise Fail(415, "that is not really a video or picture")
                if not is_media(upload["name"]) and not self.other_files_for(user):
                    raise Fail(415, "only clips and screenshots are allowed")
                key, parent = self.resolve(user, upload["folder"])
                if not parent.is_dir():
                    raise Fail(404, "the folder was removed")
                name, n = check_segment(upload["name"]), 2
                while (parent / name).exists():
                    name, n = numbered(upload["name"], n), n + 1
                os.replace(upload["part"], parent / name)
                self.db.execute(
                    "INSERT OR REPLACE INTO items (path, is_dir, owner, size, sha256, added) VALUES (?, 0, ?, ?, ?, ?)",
                    (f"{key}/{name}", user["name"], upload["size"], upload["sha256"], int(time.time())),
                )
                self.db.execute("UPDATE items SET meta = ? WHERE path = ?",
                                (json.dumps(upload["meta"]), f"{key}/{name}"))
                self.db.commit()
                return name
            finally:
                self.drop_upload(upload_id)


class Throttle:
    """Slows down anyone guessing keys."""

    def __init__(self):
        self.lock = threading.Lock()
        self.fails = {}

    def blocked(self, who):
        with self.lock:
            recent = [t for t in self.fails.get(who, []) if time.time() - t < FAIL_WINDOW]
            self.fails[who] = recent
            return len(recent) >= FAIL_LIMIT

    def fail(self, who):
        with self.lock:
            if len(self.fails) > 10000:
                self.fails.clear()
            self.fails.setdefault(who, []).append(time.time())


class Server(ThreadingHTTPServer):
    daemon_threads = True
    # A library view asks for many previews at once.
    request_queue_size = 64
    allow_reuse_address = os.name != "nt"

    def __init__(self, address, vault, quiet=False):
        self.vault = vault
        self.quiet = quiet
        # Addresses on this network that reach the same vault without the tunnel.
        self.lan_urls = []
        self.throttle = Throttle()
        self.slots = threading.BoundedSemaphore(MAX_CONNECTIONS)
        super().__init__(address, Handler)

    def process_request(self, request, client_address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        super().process_request(request, client_address)

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            self.slots.release()

    def handle_error(self, request, client_address):
        # Apps closing their idle connections is not news.
        if isinstance(sys.exc_info()[1], (ConnectionError, TimeoutError)):
            return
        if not self.quiet:
            print(f"connection error: {sys.exc_info()[1]!r}", file=sys.stderr)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "sc-vault"
    sys_version = ""
    timeout = 60

    def log_message(self, *args):
        pass

    def end_headers(self):
        # Browsers and well behaved clients keep to HTTPS from then on. Over
        # plain HTTP, as on a home network, the header is ignored.
        self.send_header("Strict-Transport-Security", "max-age=31536000")
        super().end_headers()

    def audit(self, who, text):
        if not self.server.quiet:
            clean = "".join(c if c.isprintable() else "?" for c in text)
            print(f"{self.client()} {who} {clean}", flush=True)

    def client(self):
        peer = self.client_address[0]
        # A tunnel on this machine tells us who is really calling. Anyone
        # else could make this header up, so it is ignored from them.
        forwarded = self.headers.get("CF-Connecting-IP") if self.headers else None
        if forwarded and ipaddress.ip_address(peer).is_loopback:
            try:
                return str(ipaddress.ip_address(forwarded.strip()))
            except ValueError:
                pass
        return peer

    def has_unread_body(self):
        headers = getattr(self, "headers", None)
        if headers is None or self.consumed:
            return False
        if headers.get("Transfer-Encoding"):
            return True
        return headers.get("Content-Length", "0").strip() != "0"

    def check_framing(self):
        """Refuses anything a proxy and this server could disagree about."""
        if self.headers.get("Transfer-Encoding"):
            raise Fail(411, "send a Content-Length")
        lengths = self.headers.get_all("Content-Length") or []
        if len(lengths) > 1 or any(not re.fullmatch(r"[0-9]{1,12}", v) for v in lengths):
            raise Fail(400, "bad length")
        if self.command in ("GET", "DELETE") and lengths and int(lengths[0]) != 0:
            raise Fail(400, "this request takes no body")

    def reply(self, status, value):
        # Bytes nobody read would be taken for the next request on this
        # connection, which may be someone else's if a proxy shares it.
        if self.has_unread_body():
            self.close_connection = True
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def length(self):
        if self.headers.get("Transfer-Encoding"):
            raise Fail(411, "send a Content-Length")
        raw = self.headers.get("Content-Length", "0")
        if not raw.isdigit():
            raise Fail(400, "bad length")
        return int(raw)

    def json_body(self):
        length = self.length()
        if length > MAX_JSON:
            raise Fail(413, "request too large")
        try:
            value = json.loads(self.rfile.read(length) or b"{}")
        except (ValueError, RecursionError):
            raise Fail(400, "bad request") from None
        if not isinstance(value, dict):
            raise Fail(400, "bad request")
        self.consumed = True
        return value

    def check_scheme(self):
        """A tunnel says how the caller reached it. Over plain HTTP the key has
        already crossed the internet readable, so say so and do nothing, which
        gets a wrongly set up app noticed."""
        if self.headers.get("X-Forwarded-Proto", "").strip().lower() == "http":
            raise Fail(403, "use the https address. Ask the owner for a new key, this one travelled unprotected")

    def authenticate(self):
        who = self.client()
        if self.server.throttle.blocked(who):
            raise Fail(429, "too many wrong keys, wait a few minutes")
        header = self.headers.get("Authorization", "")
        user = self.server.vault.login(header[7:]) if header.startswith("Bearer ") else None
        if user is None:
            self.server.throttle.fail(who)
            self.audit("-", "refused: wrong key")
            raise Fail(401, "wrong vault key")
        return user

    def handle_any(self):
        self.consumed = False
        try:
            self.check_framing()
            url = urlsplit(self.path)
            if self.command == "GET" and url.path == "/v1/hello":
                nonce = parse_qs(url.query).get("nonce", [""])[0]
                if not NONCE.match(nonce):
                    raise Fail(400, "bad nonce")
                self.reply(200, {"proof": self.server.vault.proof(nonce)})
                return
            self.check_scheme()
            user = self.authenticate()
            query = {k: v[0] for k, v in parse_qs(url.query).items()}
            self.route(user, url.path, query)
        except Fail as fail:
            self.refuse(fail.status, fail.message)
        except (ConnectionError, TimeoutError):
            self.close_connection = True
        except Exception as error:  # never show internals to the caller
            print(f"error: {error!r}", file=sys.stderr, flush=True)
            self.refuse(500, "the vault hit a problem")

    do_GET = do_POST = do_PUT = do_DELETE = handle_any

    def refuse(self, status, message):
        if status in (400, 411):
            self.close_connection = True
        try:
            self.reply(status, {"error": message})
        except OSError:
            self.close_connection = True

    def route(self, user, path, query):
        vault, method, name = self.server.vault, self.command, user["name"]
        if method == "GET" and path == "/v1/info":
            self.reply(200, {**vault.info(user), "lan": self.server.lan_urls})
        elif method == "GET" and path == "/v1/sharing":
            self.reply(200, {"friends": vault.who_is_sharing(user)})
        elif method == "PUT" and path == "/v1/sharing":
            vault.say_sharing(user, self.json_body().get("code"))
            self.reply(200, {})
        elif method == "DELETE" and path == "/v1/sharing":
            vault.stop_sharing(user)
            self.reply(200, {})
        elif method == "GET" and path == "/v1/list":
            self.reply(200, {"entries": vault.listing(user, query.get("path"))})
        elif method == "GET" and path == "/v1/all":
            self.reply(200, {"entries": vault.walk(user, query.get("path"))})
        elif method == "GET" and path == "/v1/thumb":
            self.send_bytes(vault.thumb(user, query.get("path")))
        elif method == "PUT" and path == "/v1/thumb":
            length = self.length()
            if not 0 < length <= MAX_THUMB:
                raise Fail(413, "that preview is too big")
            data = self.rfile.read(length)
            if len(data) != length:
                raise ConnectionError("preview cut off")
            self.consumed = True
            vault.put_thumb(user, query.get("path"), data)
            self.reply(200, {})
        elif method == "POST" and path == "/v1/settings":
            allowed = self.json_body().get("other_files")
            vault.set_other_files(user, allowed)
            self.audit(name, f"other files {'allowed' if allowed else 'not allowed'}")
            self.reply(200, {"other_files_setting": allowed})
        elif method == "POST" and path == "/v1/meta":
            body = self.json_body()
            vault.set_meta(user, body.get("path"), body.get("meta"))
            self.reply(200, {})
        elif method == "POST" and path in ("/v1/move", "/v1/copy"):
            body = self.json_body()
            action = vault.move if path == "/v1/move" else vault.copy
            saved = action(user, body.get("path"), body.get("folder"))
            self.audit(name, f"{path[4:]} {body.get('path')} -> {body.get('folder')}")
            self.reply(200, {"name": saved})
        elif method == "GET" and path == "/v1/file":
            self.send_clip(user, query.get("path"))
        elif method == "POST" and path == "/v1/mkdir":
            body = self.json_body()
            vault.make_folder(user, body.get("path"))
            self.audit(name, f"new folder {body.get('path')}")
            self.reply(200, {})
        elif method == "POST" and path == "/v1/rename":
            body = self.json_body()
            vault.rename(user, body.get("path"), str(body.get("name", "")))
            self.audit(name, f"rename {body.get('path')} -> {body.get('name')}")
            self.reply(200, {})
        elif method == "POST" and path == "/v1/delete":
            body = self.json_body()
            vault.delete(user, body.get("path"))
            self.audit(name, f"delete {body.get('path')}")
            self.reply(200, {})
        elif method == "POST" and path == "/v1/upload":
            body = self.json_body()
            upload_id = vault.start_upload(
                user, body.get("folder"), str(body.get("name", "")), body.get("size"), body.get("sha256"),
                body.get("meta")
            )
            self.reply(200, {"id": upload_id, "pieces": PIECES_AT_ONCE})
        elif path.startswith("/v1/upload/"):
            self.route_upload(user, method, path[len("/v1/upload/"):].split("/"), query)
        else:
            raise Fail(404, "not found")

    def route_upload(self, user, method, parts, query):
        vault = self.server.vault
        if not UPLOAD_ID.match(parts[0]):
            raise Fail(404, "no such upload")
        upload_id = parts[0]
        if method == "PUT" and len(parts) == 1:
            offset = query.get("offset", "")
            if not offset.isdigit():
                raise Fail(400, "bad offset")
            length = self.length()
            upload = vault.claim_chunk(user, upload_id, int(offset), length)
            arrived = False
            try:
                with open(upload["part"], "r+b") as handle:
                    handle.seek(int(offset))
                    left = length
                    view = memoryview(bytearray(min(length, BLOCK)))
                    while left:
                        got = self.rfile.readinto(view[:min(left, len(view))])
                        if not got:
                            raise ConnectionError("upload cut off")
                        handle.write(view[:got])
                        left -= got
                        upload["touched"] = time.time()
                arrived = True
            finally:
                vault.end_chunk(upload, int(offset), arrived)
            self.consumed = True
            self.reply(200, {"done": upload["done"]})
        elif method == "POST" and parts[1:] == ["finish"]:
            self.json_body()
            saved = vault.finish_upload(user, upload_id)
            self.audit(user["name"], f"uploaded {saved}")
            self.reply(200, {"name": saved})
        elif method == "DELETE" and len(parts) == 1:
            with vault.lock:
                vault.upload_of(user, upload_id)
                vault.drop_upload(upload_id)
            self.reply(200, {})
        else:
            raise Fail(404, "not found")

    def send_bytes(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def send_clip(self, user, virtual):
        """A whole clip, or the part asked for, so it can be watched without
        downloading it all."""
        real, size, sha256 = self.server.vault.file_for_download(user, virtual)
        part = parse_range(self.headers.get("Range"), size)
        start, end = part if part else (0, size - 1)
        with open(real, "rb") as handle:
            self.send_response(206 if part else 200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Accept-Ranges", "bytes")
            if part:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            # Parts carry them too, so a download in pieces can check the whole.
            self.send_header("X-SHA256", sha256)
            self.send_header("X-Size", str(size))
            self.send_header("Content-Disposition", f"attachment; filename*=UTF-8''{quote(real.name)}")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            count = end - start + 1
            if hasattr(os, "sendfile"):
                # The kernel moves the bytes, which is far faster than Python can.
                sent = self.connection.sendfile(handle, start, count)
            else:
                handle.seek(start)
                sent = 0
                while sent < count:
                    block = handle.read(min(count - sent, BLOCK))
                    if not block:
                        break
                    self.wfile.write(block)
                    sent += len(block)
            if sent != count:
                self.close_connection = True
                return
        # Watching asks for many parts, so only the first is worth noting.
        if not part:
            self.audit(user["name"], f"downloaded {virtual}")
        elif start == 0:
            self.audit(user["name"], f"opened {virtual}")


# -- command line ----------------------------------------------------------

def make_key(url, token):
    payload = json.dumps({"u": url, "t": token}, separators=(",", ":")).encode()
    return "SCV1-" + base64.urlsafe_b64encode(payload).decode().rstrip("=")


def save_users(vault, users):
    write_json(vault.users_path, {"users": users})


def hand_out(vault, args, name, token):
    url = (args.url or vault.config.get("url", "")).rstrip("/")
    if not url:
        print(f"Token for {name} (shown once): {token}")
        print("Pass --url to get a ready-to-paste vault key.")
        return
    print(f"Vault key for {name} (shown once, treat it like a password):\n")
    print(make_key(url, token))


def cmd_init(args):
    root = Path(args.root)
    root.mkdir(parents=True, exist_ok=True)
    path = root / "config.json"
    if path.exists():
        raise SystemExit("This vault already exists. Use set-quota to change its size.")
    os.chmod(root, 0o700)
    config = {**DEFAULTS, "name": args.name, "quota_gb": args.quota_gb, "url": args.url or ""}
    write_json(path, config)
    Vault(root)
    print(f"Vault ready in {root.resolve()} with {args.quota_gb} GB.")
    free = shutil.disk_usage(root).free / GB
    if args.quota_gb > free:
        print(f"Warning: the disk only has {free:.0f} GB free.")


def cmd_add_user(args):
    vault = Vault(args.root)
    if not USER_NAME.match(args.name):
        raise SystemExit("Names use a-z, 0-9, - and _ (up to 32).")
    users = vault.users()
    if any(u["name"] == args.name for u in users):
        raise SystemExit("That name exists. Use new-key to replace its key.")
    private = vault.files / "private" / args.name
    if private.is_dir() and any(private.iterdir()) and not args.reuse_folder:
        raise SystemExit(
            f"Someone called {args.name} was here before and their files are still in the vault. "
            "Pick another name, or add --reuse-folder if this is the same person."
        )
    token = secrets.token_urlsafe(32)
    users.append({"name": args.name, "role": args.role, "quota_gb": args.quota_gb,
                  "token_sha256": token_hash(token)})
    save_users(vault, users)
    hand_out(vault, args, args.name, token)


def cmd_new_key(args):
    vault = Vault(args.root)
    users = vault.users()
    for user in users:
        if user["name"] == args.name:
            token = secrets.token_urlsafe(32)
            user["token_sha256"] = token_hash(token)
            save_users(vault, users)
            hand_out(vault, args, args.name, token)
            return
    raise SystemExit("No such user.")


def cmd_remove_user(args):
    vault = Vault(args.root)
    users = vault.users()
    kept = [u for u in users if u["name"] != args.name]
    if len(kept) == len(users):
        raise SystemExit("No such user.")
    save_users(vault, kept)
    print(f"{args.name} can no longer connect. Their files are still in the vault.")


def cmd_status(args):
    vault = Vault(args.root)
    print(f"{vault.config['name']}: {vault.used() / GB:.2f} of {vault.config['quota_gb']} GB used")
    for user in vault.users():
        cap = f" of {user['quota_gb']}" if user.get("quota_gb") else ""
        print(f"  {user['name']:<20} {user['role']:<7} {vault.used(user['name']) / GB:.2f}{cap} GB")


def cmd_set_quota(args):
    vault = Vault(args.root)
    config = json.loads(vault.config_path.read_text("utf-8"))
    config["quota_gb"] = args.quota_gb
    write_json(vault.config_path, config)
    print(f"Vault size is now {args.quota_gb} GB. Restart the service to apply it.")


def cmd_other_files(args):
    vault = Vault(args.root)
    allowed = args.state == "on"
    if not args.user:
        if args.state == "default":
            raise SystemExit("'default' only makes sense with --user.")
        config = json.loads(vault.config_path.read_text("utf-8"))
        config["other_files"] = allowed
        write_json(vault.config_path, config)
        print(f"Members {'can' if allowed else 'cannot'} add other kinds of files. No restart needed.")
        return
    users = vault.users()
    for user in users:
        if user["name"] == args.user:
            if args.state == "default":
                user.pop("other_files", None)
            else:
                user["other_files"] = allowed
            save_users(vault, users)
            print(f"{args.user}: {args.state}.")
            return
    raise SystemExit("No such user.")


def cmd_empty_trash(args):
    vault = Vault(args.root)
    for entry in vault.trash.iterdir():
        shutil.rmtree(entry, ignore_errors=True)
    print("Trash emptied.")


def cmd_selfcheck(args):
    """Run by the updater on a copy of the index, to see that a new server can
    read it before anything real is touched."""
    db = upgrade_data(Path(args.root))
    db.execute("SELECT path, is_dir, owner, size, sha256, added, meta FROM items LIMIT 1").fetchall()
    db.close()
    print(VERSION)


def cmd_update(args):
    import updater

    raise SystemExit(updater.run(Path(args.root), Path(__file__).resolve(), VERSION, args))


def cmd_serve(args):
    vault = Vault(args.root)
    # Several addresses may be given, such as the loopback for a tunnel and this
    # machine's home network address for apps on the same network.
    addresses = [a.strip() for a in args.bind.split(",") if a.strip()] or ["127.0.0.1"]
    server = Server((addresses[0], args.port), vault)
    servers = [server]
    for extra in addresses[1:]:
        more = Server((extra, args.port), vault)
        more.throttle, more.slots = server.throttle, server.slots
        servers.append(more)
    for address in addresses:
        try:
            ip = ipaddress.ip_address(address)
        except ValueError:
            continue
        if ip.version == 4 and ip.is_private and not ip.is_loopback and not ip.is_unspecified:
            for one in servers:
                one.lan_urls.append(f"http://{address}:{args.port}")
    print(f"sc-vault {VERSION} on {args.bind}:{args.port}, {vault.config['quota_gb']} GB", flush=True)
    if any(a not in ("127.0.0.1", "::1", "localhost") for a in addresses):
        print("Warning: plain HTTP. Anyone on this network can read keys and clips in transit. "
              "Never forward this port to the internet.", flush=True)

    def sweep():
        while True:
            time.sleep(3600)
            vault.clean()

    def previews():
        # Fills in clips that arrived without a preview, now and from now on.
        time.sleep(5)
        while True:
            try:
                made = vault.make_missing_previews()
                if made:
                    print(f"made {made} preview(s)", flush=True)
            except Exception as error:  # a bad clip must not end the worker
                print(f"preview error: {error!r}", file=sys.stderr, flush=True)
            time.sleep(60)

    threading.Thread(target=previews, daemon=True).start()
    if vault.ffmpeg and not vault.cut_off:
        print("Warning: this system can't cut FFmpeg off from the network while it makes previews.",
              flush=True)
    if not vault.ffmpeg:
        print("ffmpeg not found or previews are off: only uploaded previews are shown", flush=True)

    threading.Thread(target=sweep, daemon=True).start()

    # In the sandbox this is the first process there, which ignores a request to
    # stop unless it asks to hear it. Without this a restart waits to be killed.
    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    for more in servers[1:]:
        threading.Thread(target=more.serve_forever, daemon=True).start()
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


def main(argv=None):
    parser = argparse.ArgumentParser(description="SimpleClip vault server")
    parser.add_argument("--root", default=os.environ.get("SC_VAULT_ROOT", "./vault-data"))
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("init", help="create a vault")
    p.add_argument("--quota-gb", type=float, required=True, help="total size of the vault")
    p.add_argument("--name", default=DEFAULTS["name"])
    p.add_argument("--url", help="the address friends will use")
    p.set_defaults(run=cmd_init)

    p = sub.add_parser("add-user", help="make a key for a friend")
    p.add_argument("name")
    p.add_argument("--role", choices=ROLES, default="member")
    p.add_argument("--quota-gb", type=float, default=0, help="0 means no personal limit")
    p.add_argument("--reuse-folder", action="store_true",
                   help="give an old user's files back to the same person")
    p.add_argument("--url")
    p.set_defaults(run=cmd_add_user)

    p = sub.add_parser("new-key", help="replace a friend's key")
    p.add_argument("name")
    p.add_argument("--url")
    p.set_defaults(run=cmd_new_key)

    p = sub.add_parser("remove-user", help="shut a friend out")
    p.add_argument("name")
    p.set_defaults(run=cmd_remove_user)

    sub.add_parser("status", help="space and users").set_defaults(run=cmd_status)

    p = sub.add_parser("set-quota", help="change the vault size")
    p.add_argument("quota_gb", type=float)
    p.set_defaults(run=cmd_set_quota)

    p = sub.add_parser("other-files", help="allow or stop uploads that are not clips or pictures")
    p.add_argument("state", choices=("on", "off", "default"),
                   help="'default' (with --user) goes back to the vault's choice")
    p.add_argument("--user", help="only for this person, instead of the whole vault")
    p.set_defaults(run=cmd_other_files)

    sub.add_parser("empty-trash").set_defaults(run=cmd_empty_trash)

    sub.add_parser("selfcheck").set_defaults(run=cmd_selfcheck)

    p = sub.add_parser("update", help="fetch and install a newer signed server")
    p.add_argument("--check", action="store_true", help="only say whether there is one")
    p.add_argument("--source", help="where releases are, instead of the official place")
    p.add_argument("--signers", help="a file of trusted signing keys, instead of the built-in one")
    p.add_argument("--service", default="sc-vault.service")
    p.add_argument("--port", type=int, default=8787)
    p.set_defaults(run=cmd_update)

    p = sub.add_parser("serve", help="run the vault")
    p.add_argument("--bind", default="127.0.0.1", help="one address, or several separated by commas")
    p.add_argument("--port", type=int, default=8787)
    p.set_defaults(run=cmd_serve)

    args = parser.parse_args(argv)
    args.run(args)


if __name__ == "__main__":
    main()
