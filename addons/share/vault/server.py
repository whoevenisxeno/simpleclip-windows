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
import getpass
import gzip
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
import struct
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, urlsplit

VERSION = "1.9.0"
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
HOST = re.compile(r"^[A-Za-z0-9.-]{1,253}(:[0-9]{1,5})?$")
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
# A sign-in on the web page: how long it lasts, and how many one person may have.
SESSION_DAYS = 30
SESSION_HOURS = 12
MAX_SESSIONS = 20
MIN_PASSWORD = 8
MAX_PASSWORD = 200
# Wrong passwords for one name, from anywhere, before that name has to wait.
NAME_FAIL_LIMIT = 40
# All a sign-in on the web page may ask for. It can look, never change anything.
WEB_CAN_GET = ("/v1/info", "/v1/all", "/v1/thumb", "/v1/file")
# How a browser is told to show each kind of clip. Nothing else is ever shown.
VIEW_TYPES = {"mp4": "video/mp4", "mov": "video/mp4", "mkv": "video/x-matroska", "webm": "video/webm",
              "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg"}
PAGE_POLICY = (
    "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; "
    "media-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
)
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
    # Whether the vault's address opens a web page for watching clips.
    "web_page": False,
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


def clip_seconds(path):
    """How long an mp4 or mov runs, from its header, or None."""
    try:
        with open(path, "rb") as handle:
            end, at = handle.seek(0, os.SEEK_END), 0
            for _ in range(64):
                handle.seek(at)
                size, kind = struct.unpack(">I4s", handle.read(8))
                head = 8
                if size == 1:
                    size, head = struct.unpack(">Q", handle.read(8))[0], 16
                elif size == 0:
                    size = end - at
                if size < head:
                    return None
                if kind == b"moov":
                    at += head
                    continue
                if kind == b"mvhd":
                    body = handle.read(32)
                    scale, length = struct.unpack_from(*((">IQ", body, 20) if body[0] == 1 else (">II", body, 12)))
                    seconds = length / scale if scale else 0
                    return round(seconds, 1) if 0 < seconds < 10**6 else None
                at += size
    except (OSError, struct.error, IndexError):
        pass
    return None


def token_of(key):
    """The secret inside a vault key, or the text itself if it is a bare one."""
    key = "".join(key.split()) if isinstance(key, str) and len(key) <= 2000 else ""
    if not key.startswith("SCV1-"):
        return key
    raw = key[5:]
    try:
        token = json.loads(base64.urlsafe_b64decode(raw + "=" * (-len(raw) % 4)))["t"]
    except (ValueError, KeyError, TypeError, RecursionError):
        return ""
    return token if isinstance(token, str) else ""


def password_hash(password, salt=None):
    """Slow to work out on purpose, since people choose guessable passwords."""
    salt = salt or secrets.token_hex(16)
    digest = hashlib.scrypt(password.encode("utf-8", "surrogatepass"), salt=bytes.fromhex(salt), n=2**14, r=8, p=1)
    return f"{salt}${digest.hex()}"


# Checked when there is nothing to check, so an unknown name takes as long.
NO_PASSWORD = "00" * 16 + "$" + "00" * 64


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
        # Lighter copies of the previews, for the web page on mobile data.
        self.small = self.root / "thumbs-small"
        for folder in (self.files / "shared", self.files / "private", self.uploads_dir, self.trash, self.thumbs, self.small):
            folder.mkdir(parents=True, exist_ok=True)
        self.lock = threading.RLock()
        self.db = upgrade_data(self.root)
        self.uploads = {}
        # Who is sharing right now, and their invite code. Memory only: it is
        # never written to disk or the log.
        self.sharing = {}
        # How long each clip runs, by checksum. Filled in the background.
        self.lengths = {}
        self.sessions_path = self.root / "sessions.json"
        try:
            self.sessions = json.loads(self.sessions_path.read_text("utf-8"))
        except (OSError, ValueError):
            self.sessions = {}
        self.ffmpeg = shutil.which("ffmpeg") if self.config["make_previews"] else None
        self.cut_off = cut_off_prefix() if self.ffmpeg else []
        self.no_preview = set()
        self.preview_turn = threading.Lock()
        # Each password check takes 16 MB, so only one runs at a time.
        self.password_turn = threading.Lock()
        self.clean()

    def forget_unfinished(self):
        """Only for the server itself as it starts. The other commands may run
        while someone is uploading."""
        for stale in self.uploads_dir.glob("*.part"):
            stale.unlink(missing_ok=True)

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

    def login_password(self, name, password):
        """The person with this name and password, or None."""
        if not isinstance(name, str) or not isinstance(password, str) or len(password) > MAX_PASSWORD:
            return None
        found = next((u for u in self.users() if u["name"] == name.strip().lower()), None)
        stored = (found or {}).get("password") or NO_PASSWORD
        with self.password_turn:
            right = hmac.compare_digest(password_hash(password, stored.split("$")[0]), stored)
        return found if right else None

    # -- signed in on the web page -------------------------------------------

    def web_page(self):
        """Read fresh, so turning the page on or off needs no restart."""
        try:
            return json.loads(self.config_path.read_text("utf-8")).get("web_page") is True
        except (OSError, ValueError):
            return False

    @staticmethod
    def proof_of(user, how):
        """What a sign-in rests on. Changing it ends the sign-in."""
        return token_hash(user.get("password") or "none") if how == "password" else user["token_sha256"]

    def open_session(self, user, keep, how="key"):
        """Returns the secret for a browser. Only its hash is stored."""
        token = secrets.token_urlsafe(32)
        now = time.time()
        with self.lock:
            live = {k: s for k, s in self.sessions.items() if s["ends"] > now}
            mine = sorted((k for k, s in live.items() if s["user"] == user["name"]), key=lambda k: live[k]["began"])
            for old in mine[:max(len(mine) - MAX_SESSIONS + 1, 0)]:
                del live[old]
            live[token_hash(token)] = {
                "user": user["name"],
                "how": how,
                "key": self.proof_of(user, how),
                "began": now,
                "ends": now + (SESSION_DAYS * 86400 if keep else SESSION_HOURS * 3600),
            }
            self.sessions = live
            write_json(self.sessions_path, live)
        return token

    def session_user(self, token):
        session = self.sessions.get(token_hash(token)) if token else None
        if not session or session["ends"] < time.time():
            return None
        for user in self.users():
            if user["name"] == session["user"] and hmac.compare_digest(
                    self.proof_of(user, session.get("how", "key")), session["key"]):
                return user
        return None

    def close_session(self, token):
        with self.lock:
            if self.sessions.pop(token_hash(token), None):
                write_json(self.sessions_path, self.sessions)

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
            "seconds": self.lengths.get(sha),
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

    def thumb(self, user, virtual, small=False):
        with self.lock:
            _, _, sha = self.file_for_download(user, virtual)
            key, _ = self.resolve(user, virtual, allow_top=False)
        target = self.thumbs / sha
        if not target.is_file() and not self.make_preview(key):
            raise Fail(404, "no preview")
        if small and self.make_small(sha):
            target = self.small / sha
        return target.read_bytes()

    def make_small(self, sha):
        """A JPEG of a preview, about a tenth of its size. True if there is one."""
        target = self.small / sha
        if target.is_file():
            return True
        if not self.ffmpeg:
            return False
        source = self.thumbs / sha
        with self.preview_turn:
            if target.is_file():
                return True
            try:
                data = self.run_ffmpeg(source, "png_pipe" if source.read_bytes()[:4] == b"\x89PNG" else "jpeg_pipe",
                                       "-c:v", "mjpeg", "-q:v", "5", "-pix_fmt", "yuvj420p")
            except OSError:
                return False
            if not data or not data.startswith(b"\xff\xd8\xff") or len(data) > MAX_THUMB:
                return False
            temp = self.small / f"{secrets.token_hex(8)}.tmp"
            temp.write_bytes(data)
            os.replace(temp, target)
        return True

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
            for thumb in (*self.thumbs.iterdir(), *self.small.iterdir()):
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
            data = self.run_ffmpeg(source, DEMUXERS[ext], "-c:v", "png",
                                   seek=seek if DEMUXERS[ext] in ("mov", "matroska") else None)
            if data is None:
                return None
            if data.startswith(b"\x89PNG") and len(data) <= MAX_THUMB:
                return data
        return None

    def run_ffmpeg(self, source, demuxer, *output, seek=None):
        """One small picture from a file, b"" if that failed, None if FFmpeg
        could not run at all."""
        command = [
            *self.cut_off, self.ffmpeg, "-nostdin", "-v", "error", "-protocol_whitelist", "file",
            "-f", demuxer, *(["-ss", seek] if seek else []),
            "-i", "file:" + str(source), "-frames:v", "1", "-an", "-sn",
            "-vf", "scale='min(480,iw)':-2", "-threads", "2",
            "-f", "image2pipe", *output, "pipe:1",
        ]
        try:
            done = subprocess.run(
                command, capture_output=True, timeout=PREVIEW_SECONDS + 5,
                preexec_fn=small_process if os.name == "posix" else None,
                env={"PATH": os.environ.get("PATH", "")}, check=False,
            )
        except (OSError, subprocess.SubprocessError):
            return None
        return done.stdout if done.returncode == 0 else b""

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
        if self.web_page():
            for thumb in list(self.thumbs.iterdir()):
                if thumb.suffix != ".tmp":
                    self.make_small(thumb.name)
        return made

    def read_lengths(self):
        """Notes how long each new clip runs, outside the lock."""
        with self.lock:
            rows = self.db.execute("SELECT path, sha256 FROM items WHERE is_dir = 0").fetchall()
        for key, sha in rows:
            if sha not in self.lengths and extension(key) in ("mp4", "mov"):
                self.lengths[sha] = clip_seconds(self.files.joinpath(*key.split("/")))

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

    def blocked(self, who, limit=FAIL_LIMIT):
        with self.lock:
            recent = [t for t in self.fails.get(who, []) if time.time() - t < FAIL_WINDOW]
            self.fails[who] = recent
            return len(recent) >= limit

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

    def reply(self, status, value, headers=None):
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
        for name, text in (headers or {}).items():
            self.send_header(name, text)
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

    def over_https(self):
        return self.headers.get("X-Forwarded-Proto", "").strip().lower() == "https"

    def cookie_name(self):
        # Browsers accept a __Host- cookie only over HTTPS and only from this very host.
        return "__Host-scvault" if self.over_https() else "scvault"

    def session_token(self):
        for part in self.headers.get("Cookie", "").split(";"):
            name, _, value = part.strip().partition("=")
            if name == self.cookie_name():
                return value
        return ""

    def set_cookie(self, value, seconds):
        cookie = f"{self.cookie_name()}={value}; Path=/; HttpOnly; SameSite=Strict"
        if self.over_https():
            cookie += "; Secure"
        if seconds is not None:
            cookie += f"; Max-Age={seconds}"
        return cookie

    def web(self, path):
        """Answers what belongs to the web page. False means it is not ours."""
        if not self.server.vault.web_page():
            return False
        if not path.startswith("/v1/"):
            if self.command != "GET":
                raise Fail(404, "not found")
            host = self.headers.get("Host", "")
            if self.headers.get("X-Forwarded-Proto", "").strip().lower() == "http" and HOST.match(host):
                self.send_response(308)
                self.send_header("Location", f"https://{host}/")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return True
            self.send_page(path)
            return True
        if self.command != "POST" or path not in ("/v1/web/login", "/v1/web/logout", "/v1/web/trouble"):
            return False
        self.check_scheme()
        # Another site can only send this type after asking first, and it is never allowed.
        if self.headers.get("Content-Type", "").split(";")[0].strip().lower() != "application/json":
            raise Fail(415, "bad request")
        body = self.json_body()
        if path == "/v1/web/logout":
            self.server.vault.close_session(self.session_token())
            self.reply(200, {}, {"Set-Cookie": self.set_cookie("", 0), "Clear-Site-Data": '"cache"'})
            return True
        if path == "/v1/web/trouble":
            user = self.server.vault.session_user(self.session_token())
            if user is None:
                raise Fail(401, "sign in with your vault key")
            self.audit(user["name"], f"could not play: {clean_line(body.get('what'), 300)} "
                                     f"on {clean_line(self.headers.get('User-Agent'), 200)}")
            self.reply(200, {})
            return True
        how = "password" if "password" in body else "key"
        if how == "password":
            user = self.check_password(body.get("name"), body.get("password"))
        else:
            user = self.check_key(token_of(body.get("key")))
        keep = body.get("keep") is True
        token = self.server.vault.open_session(user, keep, how)
        self.audit(user["name"], f"signed in on the web page with a {how}")
        self.reply(200, {}, {"Set-Cookie": self.set_cookie(token, SESSION_DAYS * 86400 if keep else None)})
        return True

    def send_page(self, path):
        kind, packed = WEB.get("/index.html" if path == "/" else path, (None, None))
        if kind is None:
            raise Fail(404, "not found")
        packed = base64.b64decode(packed)
        etag = f'"{hashlib.sha256(packed).hexdigest()[:20]}"'
        same = self.headers.get("If-None-Match", "").removeprefix("W/") == etag
        zipped = "gzip" in self.headers.get("Accept-Encoding", "")
        body = b"" if same else packed if zipped else gzip.decompress(packed)
        self.send_response(304 if same else 200)
        self.send_header("Content-Type", kind)
        if not same:
            self.send_header("Content-Length", str(len(body)))
            if zipped:
                self.send_header("Content-Encoding", "gzip")
        self.send_header("Vary", "Accept-Encoding")
        self.send_header("ETag", etag)
        self.send_header("Cache-Control", "no-cache, no-transform")
        self.send_header("Content-Security-Policy", PAGE_POLICY)
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("X-Frame-Options", "DENY")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("X-Robots-Tag", "noindex, nofollow")
        self.end_headers()
        self.wfile.write(body)

    def authenticate(self):
        header = self.headers.get("Authorization")
        if header is None and self.server.vault.web_page():
            user = self.server.vault.session_user(self.session_token())
            if user is None:
                # Nobody guessed anything, so this does not count against them.
                raise Fail(401, "sign in with your vault key")
            self.on_web = True
            return user
        return self.check_key(header[7:] if header and header.startswith("Bearer ") else None)

    def check_password(self, name, password):
        who, throttle = self.client(), self.server.throttle
        # Many addresses guessing at one person are slowed down together.
        account = "name:" + str(name).strip().lower()[:32]
        if throttle.blocked(who) or throttle.blocked(account, NAME_FAIL_LIMIT):
            raise Fail(429, "too many wrong passwords, wait a few minutes")
        user = self.server.vault.login_password(name, password)
        if user is None:
            throttle.fail(who)
            throttle.fail(account)
            self.audit("-", "refused: wrong name or password")
            raise Fail(401, "wrong name or password")
        return user

    def check_key(self, token):
        who = self.client()
        if self.server.throttle.blocked(who):
            raise Fail(429, "too many wrong keys, wait a few minutes")
        user = self.server.vault.login(token) if token else None
        if user is None:
            self.server.throttle.fail(who)
            self.audit("-", "refused: wrong key")
            raise Fail(401, "wrong vault key")
        return user

    def handle_any(self):
        self.consumed = False
        self.on_web = False
        try:
            self.check_framing()
            url = urlsplit(self.path)
            if self.command == "GET" and url.path == "/v1/hello":
                nonce = parse_qs(url.query).get("nonce", [""])[0]
                if not NONCE.match(nonce):
                    raise Fail(400, "bad nonce")
                self.reply(200, {"proof": self.server.vault.proof(nonce)})
                return
            if self.web(url.path):
                return
            self.check_scheme()
            user = self.authenticate()
            if self.on_web and (self.command != "GET" or url.path not in WEB_CAN_GET):
                raise Fail(403, "the web page can only look and download")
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
            self.send_bytes(vault.thumb(user, query.get("path"), small=self.on_web))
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
            self.send_clip(user, query.get("path"), show=self.on_web and "view" in query)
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
        """A preview picture."""
        kind = "application/octet-stream"
        if self.on_web:
            kind = "image/png" if body.startswith(b"\x89PNG") else "image/jpeg"
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Content-Type-Options", "nosniff")
        # The web page asks by checksum, so a kept picture is never out of date.
        self.send_header("Cache-Control", "private, max-age=604800" if self.on_web else "no-store")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.end_headers()
        self.wfile.write(body)

    def send_clip(self, user, virtual, show=False):
        """A whole clip, or the part asked for, so it can be watched without
        downloading it all. `show` lets a browser play it in the page."""
        real, size, sha256 = self.server.vault.file_for_download(user, virtual)
        etag = f'"{sha256}"'
        changed = self.headers.get("If-Range", etag) != etag
        part = None if changed else parse_range(self.headers.get("Range"), size)
        start, end = part if part else (0, size - 1)
        show = show and is_media(real.name)
        with open(real, "rb") as handle:
            self.send_response(206 if part else 200)
            self.send_header("Content-Type",
                             VIEW_TYPES[extension(real.name)] if show else "application/octet-stream")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Accept-Ranges", "bytes")
            if part:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            # Parts carry them too, so a download in pieces can check the whole.
            self.send_header("X-SHA256", sha256)
            self.send_header("X-Size", str(size))
            self.send_header("Content-Disposition", f"{'inline' if show else 'attachment'}; filename*=UTF-8''{quote(real.name)}")
            self.send_header("X-Content-Type-Options", "nosniff")
            # Without this a phone fetches a clip again for every replay or jump.
            self.send_header("Cache-Control", "private, max-age=86400" if show else "no-store")
            if show:
                self.send_header("ETag", etag)
            self.send_header("Cross-Origin-Resource-Policy", "same-origin")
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


# -- the web page ----------------------------------------------------------

# Packed from the web folder by web/build.py. Don't edit it here.
# WEB BEGIN
WEB = {
    "/index.html": ("text/html; charset=utf-8", (
        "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"
    )),
    "/app.css": ("text/css; charset=utf-8", (
        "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"
        "TQAA"
    )),
    "/app.js": ("text/javascript; charset=utf-8", (
        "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"
        "DjFok1JsWFWWF2Ip7P8DgSdSutCHAAA="
    )),
    "/icon.svg": ("image/svg+xml", (
        "H4sIAAAAAAACCpWSzW7CMAzH7zyF5V3gQD6b0E4EqZ3EbQ9RQWirlRalGWVvv7SMjbFLF9tS9Lfln2Jn3Z0LuBzrpjNYen96prTv"
        "e9JL0rqCCsYYDRUI58r2WXsxuCIKhogHx80MYO3szkNIiRXCh0GuEPpq70uDOkIobVWU3qASCC5UcY5wqOra4FOURqliCJ137ZsN"
        "AkuDvdyE5VcXifQXh8cjR0RTOUmWZCn/NycZMVJOxWzHMxlTgHd50x1adzQ4Xuvc23nEQSUL6HZ5bedE6wX85JZKEAFLxRY3aNM2"
        "9hHAGYm/tbpq7C4/GXTte7MfFxbYp9yXsDf4KnXYpZREpZxDcAZDiBUodqcEG3auQ/Hf59HHnrEmCUhFklQICH7tOao6Ivd74Fud"
        "hYld50GLzWw9/LbN7BNBFInRlgIAAA=="
    )),
    "/icon-180.png": ("image/png", (
        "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"
        "/AdhE3Gw7A8AAA=="
    )),
    "/icon-512.png": ("image/png", (
        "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"
        "1BFA656ueoWqdfD/Au9UstYxLwAA"
    )),
    "/manifest.json": ("application/manifest+json", (
        "H4sIAAAAAAACCrWOywrCMBBF9/2KELf1UUEQt36C4EZExnRog3mRpGIt/ruTVqGgLg3MYs69nEmXMcYNaOQbxndSO4VbJR27QqMi"
        "z1Maauvj6d3Zj4IIFDReJT5/MWEdjvZSBqegTYTqpgRlDQ7RGcSl8rYx5UlYZX3qTBb9GwqxRo0/MimsCUQPtDDWkd2L/mwKpsV6"
        "MXOm4jlxecdU5MRuNInFdvij1FDhPBXZI/8qWhXLDxGxG813EUHXeGdDz8G0/1JrCBc4KyQ/6Y/ZI3sC9137Q8sBAAA="
    )),
    "/geist-400.woff2": ("font/woff2", (
        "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"
        "KQJAxmR2Vt/ff5M3sAcAAB2aNA4ALgAA"
    )),
    "/geist-600.woff2": ("font/woff2", (
        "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"
        "p5+r5gPm8XxWbC8AAA=="
    )),
    "/OFL.txt": ("text/plain; charset=utf-8", (
        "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"
        "HywkIxEAAA=="
    )),
}
# WEB END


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


def cmd_set_password(args):
    """The password is asked for, or read from a pipe. It is never an argument,
    which other programs on the machine could see."""
    vault = Vault(args.root)
    users = vault.users()
    user = next((u for u in users if u["name"] == args.name), None)
    if user is None:
        raise SystemExit("No such user.")
    if args.remove:
        user.pop("password", None)
        save_users(vault, users)
        print(f"{args.name} has no password now. Their key still works.")
        return
    if sys.stdin.isatty():
        password = getpass.getpass(f"New password for {args.name}: ")
        if getpass.getpass("Once more: ") != password:
            raise SystemExit("Those are not the same. Nothing was changed.")
    else:
        password = sys.stdin.readline().rstrip("\r\n")
    if not MIN_PASSWORD <= len(password) <= MAX_PASSWORD:
        raise SystemExit(f"Use {MIN_PASSWORD} to {MAX_PASSWORD} characters. Nothing was changed.")
    user["password"] = password_hash(password)
    save_users(vault, users)
    print(f"{args.name} can now sign in on the web page with that name and password. Their key still works.")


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
        extra = ", password" if user.get("password") else ""
        print(f"  {user['name']:<20} {user['role']:<7} {vault.used(user['name']) / GB:.2f}{cap} GB{extra}")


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


def cmd_web_page(args):
    vault = Vault(args.root)
    config = json.loads(vault.config_path.read_text("utf-8"))
    config["web_page"] = args.state == "on"
    write_json(vault.config_path, config)
    if args.state == "on":
        print(f"The web page is on. Open {config.get('url') or 'the address of your vault'} "
              "and sign in with a vault key. No restart needed.")
    else:
        print("The web page is off. No restart needed.")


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
    vault.forget_unfinished()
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
                vault.read_lengths()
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

    p = sub.add_parser("set-password", help="let a friend sign in on the web page without their key")
    p.add_argument("name")
    p.add_argument("--remove", action="store_true", help="only their key works again")
    p.set_defaults(run=cmd_set_password)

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

    p = sub.add_parser("web-page", help="turn the page for watching clips in a browser on or off")
    p.add_argument("state", choices=("on", "off"))
    p.set_defaults(run=cmd_web_page)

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
