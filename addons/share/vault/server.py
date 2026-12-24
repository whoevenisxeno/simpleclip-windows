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
# All a sign-in on the web page may ask for, besides /v1/web/. It never changes clips.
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


def browser_name(agent):
    """Words for a list of sign-ins, never the caller's own text."""
    def first(words, other):
        return next((name for mark, name in words if mark in (agent or "")), other)

    browser = first((("Edg", "Edge"), ("OPR", "Opera"), ("SamsungBrowser", "Samsung Internet"), ("Firefox", "Firefox"),
                     ("FxiOS", "Firefox"), ("CriOS", "Chrome"), ("Chrome", "Chrome"), ("Safari", "Safari")), "Browser")
    system = first((("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Windows", "Windows"),
                    ("Mac OS", "Mac"), ("CrOS", "ChromeOS"), ("Linux", "Linux")), "")
    return f"{browser} on {system}" if system else browser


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

    def set_password(self, name, password):
        """None takes the password away."""
        if password is not None:
            if not isinstance(password, str) or not MIN_PASSWORD <= len(password) <= MAX_PASSWORD:
                raise Fail(400, f"use {MIN_PASSWORD} to {MAX_PASSWORD} characters")
            with self.password_turn:
                password = password_hash(password)
        # shortcut: the lock covers this process only, so an owner command in the
        # same few ms could be lost. Use a lock file if more starts writing users.
        with self.lock:
            users = self.users()
            user = next((u for u in users if u["name"] == name), None)
            if user is None:
                raise Fail(404, "no such user")
            user.pop("password", None)
            if password is not None:
                user["password"] = password
            write_json(self.users_path, {"users": users})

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

    def open_session(self, user, keep, how="key", browser="Browser"):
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
                "browser": browser,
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

    def live_sessions(self, user):
        with self.lock:
            return [(k, s) for k, s in self.sessions.items() if s["user"] == user["name"] and s["ends"] > time.time()
                    and hmac.compare_digest(self.proof_of(user, s.get("how", "key")), s["key"])]

    def account(self, user, token):
        """What the settings page shows someone about their own sign-in."""
        here = token_hash(token)
        how = self.sessions.get(here, {}).get("how", "key")
        mine = [(k, s) for k, s in self.live_sessions(user) if how == "key" or k == here]
        return {
            "password": bool(user.get("password")),
            "how": how,
            "sessions": [{"id": k[:16], "how": s.get("how", "key"), "browser": s.get("browser", "Browser"),
                          "began": int(s["began"]), "here": k == here}
                         for k, s in sorted(mine, key=lambda pair: (pair[0] != here, -pair[1]["began"]))],
        }

    def close_others(self, user, token, which=None):
        """Ends one of this person's other sign-ins, or all of them."""
        here = token_hash(token)
        with self.lock:
            self.sessions = {k: s for k, s in self.sessions.items()
                             if k == here or s["user"] != user["name"] or (which is not None and k[:16] != which)}
            write_json(self.sessions_path, self.sessions)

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
                "web": {"password": bool(user.get("password")), "sessions": len(self.live_sessions(user))}
                       if self.web_page() else None,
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
        if not path.startswith("/v1/web/"):
            return False
        self.check_scheme()
        vault = self.server.vault
        session = "" if self.headers.get("Authorization") is not None else self.session_token()
        if self.command == "GET" and path == "/v1/web/account":
            self.reply(200, vault.account(self.web_user(), session))
            return True
        if self.command != "POST":
            raise Fail(404, "not found")
        # Another site can only send this type after asking first, and it is never allowed.
        if self.headers.get("Content-Type", "").split(";")[0].strip().lower() != "application/json":
            raise Fail(415, "bad request")
        body = self.json_body()
        if path == "/v1/web/logout":
            vault.close_session(session)
            self.reply(200, {}, {"Set-Cookie": self.set_cookie("", 0), "Clear-Site-Data": '"cache"'})
            return True
        if path != "/v1/web/login":
            self.web_change(path, self.web_user(), session, body)
            self.reply(200, {})
            return True
        how = "password" if "password" in body else "key"
        if how == "password":
            user = self.check_password(body.get("name"), body.get("password"))
        else:
            user = self.check_key(token_of(body.get("key")))
        keep = body.get("keep") is True
        token = vault.open_session(user, keep, how, browser_name(self.headers.get("User-Agent")))
        self.audit(user["name"], f"signed in on the web page with a {how}")
        self.reply(200, {}, {"Set-Cookie": self.set_cookie(token, SESSION_DAYS * 86400 if keep else None)})
        return True

    def web_user(self):
        """The app comes with the key itself, a browser with its sign-in."""
        if self.headers.get("Authorization") is not None:
            return self.authenticate()
        user = self.server.vault.session_user(self.session_token())
        if user is None:
            raise Fail(401, "sign in with your vault key")
        return user

    def web_change(self, path, user, session, body):
        """The few changes that can be made here. They take the key: a password
        is easier to guess, so whoever has only that can watch and no more."""
        vault, name = self.server.vault, user["name"]
        if path == "/v1/web/trouble":
            self.audit(name, f"could not play: {clean_line(body.get('what'), 300)} "
                             f"on {clean_line(self.headers.get('User-Agent'), 200)}")
        elif vault.account(user, session)["how"] != "key":
            raise Fail(403, "sign in with your vault key to change that")
        elif path == "/v1/web/password":
            if "password" not in body:
                raise Fail(400, "bad request")
            vault.set_password(name, body["password"])
            self.audit(name, "removed their password" if body["password"] is None else "set their password")
        elif path == "/v1/web/signout":
            which = body.get("id")
            if which is not None and not isinstance(which, str):
                raise Fail(400, "bad request")
            vault.close_others(user, session, which)
            self.audit(name, "signed out another browser" if which else "signed out all other browsers")
        elif path == "/v1/web/other-files":
            allowed = body.get("other_files")
            vault.set_other_files(user, allowed)
            self.audit(name, f"other files {'allowed' if allowed else 'not allowed'}")
        else:
            raise Fail(404, "not found")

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
        "H4sIAAAAAAACCq0YXZPjqPF9fwXRPWaxjC37PFWyq5J92UrdJKma1LwjCVvcIKEA8oz316cbkC355myn7rbWI2j6u5umIf9LpUt3"
        "6gSpXaN2X3L8EMXbwzYRbYIAwSv4NMJxUtbcWOG2Se/2dJMM4JY3YpscpXjvtHEJKXXrRAto77Jy9bYSR1kK6idfiWylk1xRW3Il"
        "tuwrGejoXrptqY/CXDEutdIG8GvRiBHzipu3K0yHKNTjjxB/mvt/V7hGF9rZEVqrZVuJj6+k1XutlH5HAiedErsX2XRKfFOyI0fe"
        "K5enAf4lV7J9I0aobSKBUUJqI/bbJMXJzB4PCUHfwmLDDyIFwF8/GpVM6HgHrKnTfVnT3/CgbDOfde1hStLwVu6FdWfUATD71er2"
        "ys7Av9GFhM+7KCgAqFd/ZPsrWvUIoXXc9ZYWHALiThMeheLl21TRDv5qXp31PAhpHV3P57N3vd8vEsLtNtkDg8FPOE7jWmm0tdrI"
        "g2wnTL1cWwtxsR80m5XWonBbGtk5Yk0Z4b9CjCuxF2aXp2ERsNKY1YWuTkh0PJBaVpUASYTk9tQUWhFZQeBoCVEHFpilf9cf22RO"
        "5mSRwf9klxtROgKwZUJO22SdkJDwCQNALeShBrcwMMUAzmK2StJd3nFXE2DcsDVh89mKrCisHDeK+gGipEH+b1XphMH4fq5LKU2p"
        "BCk/gsgSFNqA5G2SjcU+ZyByMS8ZzUhGVzD5ebbCr13DmIU5Wd1RZA8p8Xs+OUtak2W9UcDsyBacEUYQi1EYfV+P55S9Zpc5Qn5M"
        "NGYZWR5X9W2NrOCmrB9wDQuuwS/4Zv1JUNYEfZTdcQEknoEsvOeEBZi04BuyibYtvLc3EwMBZzlbvW5qek9opd/bsKFuS2ULkh0Z"
        "a5Ah/n4BAFupOHvGDKhZdlMU7re7YsCmjEMi+dDNIW1+JnO1pMu/XWBsCeClwrBjJNn8gk8DPl2S5RUT+CnIg9ubQfHTPQU3mMlH"
        "tlS40ygE+0dCIHehiJS9MVC1vvmj4qYY3ltxV07YMyDpma3O44RYZ/RbPPmwStzMYN23dwObkSdgvaqXMaYg+EjZ8hfctE9o3mTj"
        "oCpPPJtBNsAvbK85WT+zDQFfxKwMQHbb2U3vxB9W7hm2FnyxJDQQfArf21WmV+oBma9ZvcI9hAO6AghDJTzIj+htKaXSdwPcrAkU"
        "BjBp4X2Hk83t3SP27h5PloVMwbwko9/tsoOHyj3OT4HxwJA+whjaOifbg73v8E39BP6AAoKuXtfMT56Q+bjOrsdH0GK2vlrfxDK8"
        "Hq//rnK6dw/Uouw77Lo1RB7tZ4vvizkUQDzniP87kZBjM7b7Ag0Pl62XojQ0Gsm4DajkkZSKW4s9B/Q2pNIae1MC/3I5LClSLECR"
        "VO4mMBZgAXmvTTOs7Y3vd1DkmzhRXIo8pyILw6EeANPmELuZS1PJFTQW524jyy7dBoxH3WqeAsMz85rt/tWJlkCXPLSxABpWu0Fw"
        "00f1amyB87T7TDsrQA2joYNPDkb3HehkJKeKF9iivcgDOLUFBV19Ng4YFL1zuo29XphAc8YdpyAL2kVg/a4NWP3vOMrTgPU4D/Bp"
        "svPtLIHhNf3UIXspVAWJ761FXelFg4tApMi9YefwFlCXIHBwZ4BOOdn9E/7mqUcZ0cm269056igquNXTEN47XWoMlAM74IwxAW47"
        "oRRcdco3IOLKDqi8k44r+QOQoT0e6A12oAMEA1AJ7HELURWnkF/CGLwMGfHfXhpR7SYeuGPdZ/F41MozbYzUZT61PB7EdLT+/9uR"
        "p0Mob8TWZ8Zjhl8n0aNGI90de32oHg0y9DilqLWqBCj18u2V0dls9md5qDvXoEg5FB7sL8PWhhs63OcnNWDisTchOixR3h3Bbm9V"
        "oT/O7Oz74BvAjXwtBAS7dY+MqtqOt7sXx0/EQukQFRYP3OS1tCQ8H0DBRpyrWAzVYFDdtaQzkhTyEIRCZuFzgi97seSNCwJ4Bcqv"
        "L/bBWXmK5wGeC1jrkANcISeHAl4chTkbJysxnAh8Wrnj3fSn1NYcwvFQJV+OKvnyqpLzKKblx1hGjtOiG+/weQorEddCdZAX94TL"
        "+1Wp7iDFLgdQ4Xl7V9FQ3MBjnx0AjUDPeuw49FyDp7aJM72nHacgBnAgr2QTiG2QH8MboxL1jtOR1L3WaKLn5Dd2rc+0V7kAu0DE"
        "g0wJfoQt5h894uGEHcXO3/sjuixhDmV4CFtoOnzLAI1CTNBIec7FmEtnM8O7gjB+7DuLwVscewvvLD9yvPCPTduE+kYhZF3kg8nH"
        "oR0JFnK/UyYEowCqsP89VnzV8eog/e6SxU5zfC6Kuy+kwaB23ur4LvIf3G4dPwjSClFZ8g9+5C/hPcVpYuF8JSfdY/LLzs4g0fTl"
        "QSW+pKThGfF//PmL4FcUAAA="
    )),
    "/app.css": ("text/css; charset=utf-8", (
        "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"
    )),
    "/app.js": ("text/javascript; charset=utf-8", (
        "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"
        "UKWgAAA="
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
        "H4sIAAAAAAACCu1691uTT/Dtm4QSAQWkibSIIAJKEFCqJBSlKShFmhSVKkhHiJQEEBCU3hEIHaR/KNITRJEmoCBdepMaegkkufF7"
        "n/tP3Ht/yJMnm83u7Oycc2bmTcQjXY3zDJcZAAA4r6Wprg8AYODfC/rvze+yWjkAsABa6iqGvhkbU4xeRsOthJ00H5gQC/RtuJK4"
        "mKAZh7q5yuSFm2u/hkYer+e93Nz8NDExMTkhHSZ1v3JTdCL6s2Xr5wlzv/VH63nK5ho6q0aGULFjcGI4DCYUBIB2BSszbQh7A5YN"
        "UaDDLD/CQarTAMHeZvGnp51cbDzFtY+S4dTvTwtU6ePAgEkE1SYdVgCwFqVad+MeAGAKoABQxQ4CgGRBAGjTpwEAk8j/P+n/pkkM"
        "HLOtLS1KK2ixMfFr7A9UgTbbE3cUKlx5pUN09up/JjKXk268+45m9SaHqLIcd79l3N1jfLtnCnKMLEJiYwfeBmGhgE0FfpqLvYd+"
        "4NhNB31h/6CHXmsWEugSd0f0KDT0nv5RQXce4KpJt394qHn5um8YgLycP6+zmsJMe6z6Rq21lTUCTMvMAvxUXdXAvAPFsACa5cXF"
        "JsrsLNdNBbdWI36ye7CCMDYMS2n44re3LVPVOOmE6EwEX9MixuSkRIn6RGGA3frSJ3KcZn3ZRXGbcKCNdXGFKzExcXeWOaHbEPkc"
        "eYWx5XPIl/x1tYPwkwwuZlScHM9Z7AJb/qaB4eLuE4ET0aTbNqvXdqYxdfn3e+df6eHfeXBsZjuzAHLfOgrRKNS9ex3bz7729Pb0"
        "hDFxr73JhbXkW/q8fv3aq7a+XsDZyemVo2Pyg0emCUyx0bGq6VBgv7e3Fy4h0b0sJJAWE8N/983v4pKenseG/n+dXr2Sd7Om4AKi"
        "6Jk/f7oRC+KGAbGvDgRu5XpsjLkPDy+Y3EHesVGt8vNRU/ta4SDzNZM8aOXR2pE4eRxRl2m4OT8/+KOE8vfXi2sPUq+DsoGULv0v"
        "/ZneBwd1cZrXCjJQSDMoMJmUqHmg10xAeCwWdycUXRBQVgXxv+vIVXztPPPfwlem18fqgha8l3MigKp0r8DBu9NFDQ2+E7Wrg3uP"
        "MZ1NTQr1ryarfQj8SYVbW7q6H36qAGOlVY8iUW9EzjTzKGMvYl5EcQXGhwYxK48ljtzXS5P18vbeDkRqt0DtRB2JOnsi5fA0ZdJb"
        "x6HopX74sfNY1e6tFyWTk8yvvb0dA7UsKUn5tC28sRcRP+7EC8QMDuYQF4TF7PoU7gVCOVho0ryi+RQtk0MnJ8xu47+h1iUXzt9L"
        "hgHOhvpS6pSCP7u7u6Y1ukkDDNDfxY+NdhsbG7U8/c+yoRLcumFAVbTSg1X42b/zlqC1tCLATJLP1W1VVJ4ZDAX27QxCnxs7XKTB"
        "WOTfFouhpIeIi4npKp8YJvs/S5z7Gt6bF2AwBMr80t8bIRMcTV1Lx909wm7Pvis2RwR7tupVfw6kHBvxSea1mVm6N52OWddLyajs"
        "q4LADUHEuYuAwtWlRq0sUviFmwaYODFxjX9H5RcQomSNs3qp8w44xbWrTnWesOnK/dfSogqiS0AXDBb85hbtpXO2UhYEt3ESEZBO"
        "Xun/mtK5AljBnXyyap755KEYI8175g6vKb09YX3pB460b1XObiS0Q+j1XRni0WfO5+7ySgPicikrqx/OfhcVisOUouXt4svo/354"
        "cDQmzsMCPPl5VoRw+XMcd1VDFGZYqEtK7JdcDV5eeryjHOSqsUUN0aGWv+67i44M0I+RkXMLnQJ50oNJPHqe50CxpzIxp1g5dw9H"
        "xzedX0FhqTKO1f2SYGsWMOzIkZxH/SYe3P6p1utdvxDSDLlBz/cO6HIndc4vF5G5EIFnNH0+3wDph6nZw7Q9s+Rm3u9Hgp2OygR2"
        "jqSN6als6wSlldXs7OxiKsZ38UJ/zrdVVz/Lu2+0OYOHn0jaARBWQF53D3sazTfJXiZrQ70Btd78+As8TywtLa9QHof2pN56YUCH"
        "VDrYzftVDDZWXRZDNSQMYrFWXSVcUteiDlivimkcljJ0IPJNbjwx2NPuqUFcjXPpf/dakqfnFio0VCoHHneudV/hwDUAdGF0ctJv"
        "29r8xcL0xMTm7nuTBxM3bPtBvXbxCHO/0y+Hh4eJV+V5+lWARejqkvZV44mG3wG+OXl5L2ZwrYo+I/cE4+LjL74YOEfY3JzE42+d"
        "XIqgHuACGLafoZa1oEHanrnWIly+NzKSbNG8tiRq/rytjUsjMpJhfX09PiYuAgyazbZ5m2p4Nj+vj9peiRNQXv/rMNPql7JvbpMz"
        "VsyjVkArhpZ0tBQW+P7Fjbpq4iLrcl5RoDYCfPXWz59VNUVF9sfbrMtnBs5U/kGY7N76JWd7FwzzX+QuqvWCnhe4lFteXpfzzNjd"
        "/VfVs6UeQJ/08ePH+JiIUbQEwzVA9R7/WQFB7K4Abap65CqVkfRR4uIadGSHwampm+vD3Z2alPAoZCQAZTXduCk690VgOT5p7q7f"
        "a2NDJubX7iZizTcgQgJqgFzxtTnYKwHUoSyK8U428b0rln1mfn4eICRGUynHZ6SA9/t9WMdjlhwW/FF/X++H+9G8ogYHVCBfUQvr"
        "GXgZqNz4PA+Hc9DTy8/Ly6urq/u0ivT0rPHoXu4jUCmWzrs5o5+ZMUb/ArjNod8FuzEAT4yEI6IMinQz5dwHG9wX3kc28DCHaK37"
        "j1ZkenvXCQQezyXf/CjMYci5tvZaXTBuIQY7R9mCte5VamIC/bl+JKWkCFSS0+pXv0fx+PSIFvWne+/e6nxgiFT47ErZbj2atqix"
        "qyvbKnkQdfn2m+8f2AJwH4yJp73JNx/KF9ZIH0SwyscAkobJw+j+DOnl/rtOxP0F9tjM8zwjlWYHTUJBPV1dcUYiWb7xWPtuVoAI"
        "Bdg6FBEFaUaUk72Bu0d/BqIuGxUARzIyG2+WklKeVPhbFFSWvPzxI63Gf7IdCfx9wRUbkSE9ZZhuN5DlOeU9E29PyVELF2szWlpa"
        "GtRJjPn8eaTV7yj/oI6Pb7O67ZHRbbMT285oZoPoZ1yxggBT4pcs7Nraf8aWJwd7/afPTcclaX0Lc58fOxb18UsXvumM3rSwsCBa"
        "XUI8VHhiKq9/Egz8VAdShQPT0W/gxKyAw7P1Svx/TU1mINwlKo7T7AMLCwpQVMcSrYQXdHTCjz2f0oCyIwBJzcBAFbOjam2Dgx7x"
        "SmXKGW0LjA7b7dnTLYJ+8/dndRSP7F/0MDWkBqHx8hW7l/7nN6Hs7ijlQfhS9Q8/0sGM/Gq+KQO0K1HUoFA3U4z751Ce+QNqdHZG"
        "fZw9uMr4v3+gdLqO3ZN2HFzkcTneol41NSFA5WJvLXzr+yhboBQ0/ott5UDiNhjJBrJ+W2tGocZEwprVY9YxU/E25NISh7R9P1XV"
        "SCH0zGsfXJ2ckpIARwHRARYgvUFXyFeKb6SSzCaiSzysd7XJE/kg9fJ3MeU4hmcfu07Vv1xrAAzz1SfdNs9NSrpa2bxlboi+VFxS"
        "ok12f2nJLEoSzAz38o0CoCaBgThyBaW0EveEv47dOj+CTcQy4EBWht51Blfe3Gx+5VEZiOYBxXKmV6J5PtFAuRwIMTI25uLk7Emv"
        "mt4e64rLKqOrocuO4EbGUtMqmRj/VMWjsoHAQ2faS4SWPVxxo2IjDidRPhoxpwCGaab3YXt6enTgpBKw6ry41clL9/9GcHSZpc2z"
        "fGCYJAp1km6/aOm/kyIzOgKwdWkPd3BRmvs1z2FwOOVQDAsQ9KuMLPVRmbQ/zgBNooZjppTty55nvxxqc56lqCKhmDaHQ3Q/ggKm"
        "ffvzZAX+k/uzPTOI5RIYdqn6sLTmCH24IX1NL6sMw5Iuv5fPppsa52Fibm7u5PRelQWKsXZwIcuvZHhysJitZOzJZz6LivLjCEYC"
        "NGorTZ3c0na66d8WEKob39jsdTPkRJeqSKfSeB/+8W1CoZ2Q5sHoKmVxZYWy6TogNiYEh1vZhQsLC6tR5RQucMf/+B1Vwc7zcM6/"
        "n6biraai4s5JanR0NPVaw4iV3Po0SGB3rw63uT6Krw9sBUdGRlKBjXjWfqsaJmPbU+vGB1H2O8wowgZKLVUVFkJoMBQ5hnbEyQkt"
        "NTPdEUd3W+RfuRz1ubb29+houfnRdCRHr3GFf3lOTk5lJRWZtcvygqD4/Yk6p5Wsu6JbcSl4Te8Dk6WL0cFU4Pj2y289vHZAzQ7T"
        "+wRgERUVFZmK66NlqJWCFMs/zT6VhmO/8jqvh1BVwnt9+qHy/Z6dfC2DRB0o8JAGE56fJj5wuqsyFc5lYwdjHnXFk5YnXfHDQ0PS"
        "VAGVFkn5GpaE3+3R6e7smrH9kfqS9P5W/FVAhhXIisV+/acXMtLosGjen79+4RyHqPTU+o+1dWjTV7aPC2trvTYnhkUJjDzKLdVl"
        "PzJtgX8Yma0+5ozWXz3Z7mLG3ssLmPz8ygJ3lmRy486riaIPRC4TY2MRp0vdnUx8Zv+ooTHoHzU03Oc/LJjMQ7dyzdKuFjiP7375"
        "6FoRX7R6ju3adWkZWdlXY7HP9T6WJUTxW5T/QQIOgsCfK95W/GeOx20smZmZBFzzkyfQaw/Tndv5cqvVd77ziCfExI3vNbhvCXFS"
        "MR6cdBM1Db/JNz8yzzEr2I2xOptfETfGFQY/MbqtsJS65SIRvsMDiuVA2XFL5d9AYCPYmYRjpmMQ5L9sekqF4NvPv71L3FvQFMqd"
        "hYNhnrqTGqDvVG4xJjStG/sdbT3+IgqH6ykjRyoaeb/bt8Sn5xwztprRE9flyMcLMXcPx7oTRKL4FD9XV1eXlZUVv6O8dP49yrW5"
        "tubs4uLo7FxWWTnT5D15SsBjPSAF1LT080zAkcWopd/UTic2OxiWOZiczN6prAP8zUiA1j+yHbz2kHLcbDEeuI7bDh0YwCIoZTX9"
        "CqT9IW2dNK3Z4jsu/pQo2SfDv1uIgzrwAiWDKxGHhyFHUz6EutHAvdohzqwHnf+nF6BrjBMX0ya1sUfd5/BXB/JF4PAZVI2x7Vow"
        "o0TD/iDcyn+ngzeA9qG0XQZMgGpR+dmbk90lNGl9Jst/91Nh4bWkuHB+YsINph+ZfoW7KdOHf1ODY0wgml81BshphmhTmtOdGFdT"
        "PLmVCovdSPGKbOJVaSmnlvWKGSoKptEUgt1A/7YK+b9Ofq1GUbY7MMCroxTtSDeMz82dP5ykjI6Umy/uUambfTbMqaLRbrzamB99"
        "9ku6X06tgPBLQ8CUqqDBU1DA4t69NKVT9IrizHiDe6vSaUpy8vW2VylPPbp74fBWAm7Gzk2rLYSZ/DhLh/3GfcBBlJqSH2V0yHsu"
        "t2y3UyjDlYGifQK0vlrJ9CMVFqRy1wCdgtW5cAHnlwrZ1uJgWF17e66X1T5pjpmyIl7Zsp82kFEAWCUmJU15DlDIe1iBTyUlg5SS"
        "5WW7VVrRsUhA84v8/EP02c8cNf7A4xwKsRIr2uZjRd5NefkyOdOzX55otfuF/iPWb4ubVpwV6F4qOKgguHc+RO90cEm07otT1Spf"
        "K4ETTj69Pfq0nCIsZW6rMqZLg5Tq6OhAoZpmBB2JcMuzGANd+XsglWYK+dQFd2JH2hlQPjXU0AgPtoVi8sSuX/+N2Jj7Ib1CPqgc"
        "sK1ig2x38fmcnSWbB+bLNxQULJ2sYA2qmEBuhkRGfI1d35vdbvyHS7eegq6drOq54lcLP8rQ48lEJx5Zl0dV50BuNlSFcvX5VMG/"
        "13WVOebybW3Q8skSnHA2MYorlDfhZGZ3VgV4VSwts8gLFAizkmQA8T8GyWEseb9Tuj81T7r68+tOp8ryR1V0IDca4jClX5Fw3M6l"
        "XAnUTPnMEGT0MgKoR2cvUwGYrlErJie8FXEQj6aczhhgdux+pLqPWuB/cTeiKbj09CWG1zCAbqiM/DXs/OkSHJ2DiW04nHCiuk0/"
        "M643BZ9rTQ+2luwDjqnHQCynvmBn4UdQTga8XGzHm30G1oYJ100wwDHNJ7LC6JMfadIrYTwVxsjiB+kyjnPtk173K6ipVTAtFKP3"
        "U2l3D0HZ46RKVAza//03ZM8zqi+gh3So4xDg2CQQ/1uEjKVeJZelbw64XctzpV2R0FIeuw7FxDhO7+nu0ee8XoiSNTSO0ZJ33py4"
        "zdAYDRyn6gLUw7QLpzwtw0iefpfFxXn8qLBQ5Ln8WnRRBjzLYno6LH86V1JaoY/ssgg4GPUOc5d51H8VuPBrg/L09bhx0qeXyrmz"
        "8UkCxRky3muGmbJjsq7T+bFDg80rd8JXlcjUgJJnu/bgkYqn9lnuPZ8LxBkmqcqZ8d33J3sr8pTHcwkZRAksW6gyqgPhSWQNJIW4"
        "uUAbFuN1kiUCRE9Sb5p7yAA7rFQ7MkkIRk7/x7RCj/cPBLbZaoIUt47lxFyaN590Q5y+Wlt3DMyuBs6mCAUGHM2TB+LpdYWEAp81"
        "MEqYxO62p2ZlZVEJTC9L6d4VDVaAJMMFKFNQ+IGABIYtpdXm4bE4SbddZDxS2QnHyf5StyBZatMRYf8oV24InCBCL5VydynRgIrB"
        "j/4mFhY3QbFfoZhAhWF8U9Ob5R9pPXDd1aOKHMI35MM+Bke2JRumY4OjmO9pnF32CQmzNVjSgx5grNGzSHVLECCuPj1T9Dtc7eGy"
        "TCGrUPBv3wY9gHpco8ufpzc6Yrb3uEi9fMWl1KlmHnYPLtBPPXs6t91uEfGYE1Mivfs1mhxLfsmSLQEX64uXLkIUKPk8PDwcHlyT"
        "yNNVXsDnbKdTfEDzl1XVrOoJ1I2tyAZzBuK82aQWGsVO6iWsUqAdFQ+7MaKyfD0h1plu7edoaUUPlWvr6g731dk92KmbiQCFDz+W"
        "tMwZotUOCTpMVCIJF6ZrNyLSa39DVmlJeq8lJr4wMzOjTr6ZHagAmv3FA+i/pHcZknm7pyGFMmrbDospDBpGxOJ+Hu8s1DuPp/v/"
        "+BJCX1pyX3xR0A6I/g2SfFPbi4D0h+CDhmfmHtAy+VfKteiRNBZ+QMBpDIZGRgW8Q+Pjn2LzqN4VtQdsbW1Fmwsc4+jRnhPKWqmf"
        "xWBGUinaFGRQ2fnElJQiXrYIL/HF62ZIM21t7US/H86nvFFXNrP//D3JXzzjK+BbHFj/JixcINq5f3AgunjdDghkND7w6RKQG0Mh"
        "LyCOBfpX3U+kOX6akiI72D04pAEreVeLTywML/mtu0Moc/5ZDG26P4CzhTJiyc9dNL/1MHXwLIM6SINB0/HP8urHg3A3nxqc8gbh"
        "xTG894FjIXa/QK9jthd3qGtHM2E0oABCc0XIXmItUsBk8dlVzTVy4sdicoj8lGSbBQ1mpb1hU0SecFklsVHo3f2GaGD7abQROpwr"
        "CnaZT8HkctB7KOAauuP2kK+C4JBLXK/xtLrRggR8rx+lIyDCW7z9/MMIixvxXzmoiZRHA1HxqSPNY5K0Gh3MjwZj7FF3Iv3oUBoo"
        "Qd/pAmwigG3tfgRZsbobWEmltwlhQt6BAnpj28eErgbGxQxPzAZrbtclEKbMRgmS7dwYGsEudR/wbY8n630f6/orgcN2MXWqNA+s"
        "kAdaUHucEi23dwRS4Ih9TRdnaFrj9npGk9L2HiyCQRwvWTXRU78f8ZEjlhMMK8togmOZKTOKeJOG7TsikR+0wXlEDv2/bAIKIfTu"
        "8W2xSm7kS0/5MbUswNZe0yx/+b6AhDv6vTy3tepBithqzz1xSMJXx3aajzQPwLESI8DTZW+Kxho5Xvi9dwk6+BvSz2/yVf1UiVLs"
        "iCuPc6lZZN3vzk38JmWDmFAtFLn3kQL7ZkxuU6BBpmrWJa1VSgnemn1M58BQdUBIDISvkeeEgOBIkDSXiLUUuM12+rZ5vr89SrjS"
        "H2VmQN83Y+BpAxueGRhEPMLcAv5eBf4srpbDK552Ze3QzL/bL2IPMkQX3WSbbbp+C/jKCrhoO3/xynw/xeMjjUwYAM0qHfPooyAD"
        "V2YdoBiWLtyJdKxX0NMINhIiaWB4pi3YyRAGOucMqYszaKgxrdAsJZ5yAi6bhP13bEBWoGyqPezmD+CPoUGNKqqto5MShLf/ztju"
        "2Kd5VkZe9jHLGI/wwctT/dvmNb05ldiBYQrcO3Zy+G6E1mMsbRbKtbFN1fBOxQBuCUXNmJbZFt5seQ63aRUdp/Pj2Fer+iS1o+31"
        "X70O/9Mk1aKTMwgSuhV7neToHXWGIsh+oILShe4RKQ7EGfRQFo3rrXThe5xbejUh9ZvdkxVK3TohuvF6y/DMFe7ZniTL/jXZWAkw"
        "gJWE6zZ+WafF/Cl+Ew8ad03MpaZStZg/ix1fq33gKaie8KWZDPkTqd7y0msE/9A5KDCEqq377WRJj4y+u2fXws9yeO1S8D2gLUDZ"
        "kPKn9M0qTuzHZEcXP8i6KV0uNGZxW7pyec5dhc898s9XwaqPy32KH5+XK2WBFs+kKxPcIr6S2PzeXuSKfXw0Rw06GirdeXZf9Dx6"
        "fkH1wCd0+WEH8o4DqLE77+6pVOk2sbC7KnvpfMM7qnt8CA+m3DsznzlKoGQh2UQIlZqfLlvQaV7V5B4YqhGAAv8w2mvDZ4JSswMY"
        "OVMtwa2MQAliVoEaLln8Uws2mO5WGBiAslI/WwpkLttg/nNq56cFhgW2waBZZYHogcTbc9XVHhGgPDvIDQp4rt0P2DJv2B6hZTwr"
        "7r0I6W/F7bApMZffTUWHeTaNXWD2fQt00UJi3l/yGm5OoNFV8nWv30byH6CpllylwZxmXD0479gvh2ZaqbEJkTaONQ3mMqCh7s81"
        "AihdsYDZCmmBI0Cm918nsxheYgE0DR6oMINmz3ERhnd1nwubNgaREJLqVlaG/0Y5XoiAQhp4IMhZIvGNQXRER6rw/lWg5WKkFlL1"
        "8FYbExD2Tl3w8j8OpnJLu9Q5Tes7GN6fU1OZHkzSAD1oNsftIfhihtFzWyAZHRfU3x+d+AL6b7xcWIcz/Bbk5cuXg5kMvm8uXM+u"
        "zMu7u5Rq8iF0nrrUiuooVDv2E7JqE2YHdLV9CXkl2qme9wMgUiu6BG7MD4ihHG0WCGlGJBInJrzAGG4kAtzGHA+qn+KcR2FOjliA"
        "6OXlwsQXz0n/Y5kelYluttDXhs5LXEbK3ObTlA/rpNCA2xBXLFhex4KgoaTTowJetqhD0W+sAI6BEFwVaQ+sgyRNdXRq+vkfgWFB"
        "wLZRMddbI/+7bYuMos8aW/181pkSQp+HyoHbXJ8NAF/hwmF1+TV4Px+1nmcKIrTjIQAUOSZt/StXkcM61aJ5zZt/8xwmiFr5a9LV"
        "1teHerkWu74HtVgwBSj6jKwyrW8WUPZuudAwxntqLGTr8Kp9OZH2C+gUyv6Ew1XU1EgvVU1PW/aD+N5xI9vyw8K8+GfVXG5BMBdW"
        "z36PBBbLVms8+9eAiQddeUV/3l8a4+nHkrg5Wb/2BwQr/bZB4X4LSN679MJ69jUsBozRAuKdXFxKSkuHuccnexco1jQYU1UuiGUl"
        "3Qzf/JT+9tfkmx+9wzqe3wLPutFgIlTZIc+efrnffzwb8lAhHPE+iz/TT7BcDUgVZ4WEiQRJn8umpcFuThhVNh4YNFGUyAKsIGuF"
        "CJDIueQbpje0rGfdPSK0AG5ghleuCr23fHSb/uhw9xht00LPchnieun1E6sUOMX3/OdCu1DiYkkZdpFS6dMt1Avo/SnDvB0ZST5Y"
        "nxni/TM6yjVDjrkKA1S7P33WelkxlLxTroJ3+JWpk/zj9Evo2q5f4noqyDr78+fP3usja9i/P4eGyt3YazEeBrnuiwPEoFFpZikg"
        "Ojl52WfGorxmfeaKE/4pJZ4GFLvg/x7UDZhCth24MX3ZLFFRfqNlKA00IkYGPXaWwAuyphW4kHGpATankAaSPFf19NXmIdWkYXyv"
        "LOf7e4IWDFqswOdYpu19ppf2HET6rKnL3UJtZrvscB3c5OdXWuulTc3NQhD2+H+PPt5/n+6DZNgCBF2a5xeti+76XZ7297R9sZBV"
        "ixO7uLo8rcFHg7FQ2qRFZYIegMs8tq0pLtgontF1+ImCzfc2J6t0KLDu6/MOX8PUJgSYrv11mKl1XDB3LZ+or3xcoKWNYMQToQAP"
        "SuacWzJI6S7XxGctTAJqt/6z0ImZufkdl6dH33kqZWU2DFcT1uDUQvFVC9Quj5pUo46iU2u4f+cFLxmqEZLTH86e8Q0/ng50I281"
        "EvnGqp5l9rAPIyA0mKgMA+EWP7/eZuDRjhbGB85Lo0t+3W0vH0Fx+os7l7XVvbqqcaDHcxPWMLC+MpThTKNlYxkYs2X1MGyV+c5b"
        "n3LUSeYnctoV4EadW85pL6D8lGVZU0bLI8zg51DmHXkrDk6FlM/22c3N741mPrAC22+ZEzAZ3RhnskR/yxX2iYlaF5dfXO/vNTcp"
        "7OuFfqUqg297+AVvl42obmXc5fEAALjQ/68X0K16S+DlS4XZrctIV1dXY2MR+lbbiHuzgGapzcluuorIceeo7cATy62hozSNIjVm"
        "ITyFTTbcV2WsHPXhhHHB72jLSCIOFheN0DhrDga2kxJP773fUpo//Jgux4H4Rvk86XKgQKd0t7lvTu8ugytdw2SH1NlEBjUBT+TJ"
        "OGqRW+y8WYvxF+wI+BLMuKRmv1dgg/ngJeF97vaMFMyrFTY6KsmEfthUobu+Oy2UPwrno2jmf1wjCFKpS7/ntg46mCn50rYEJIMu"
        "sfkCPudH/VFSe53IYB6HcwIeMlmPLpbigJMyp6YsvM4sNADfftElsavTthhEPX0vU1s9E7QXl/10Ap/vSCEHREWllYE0v2pkERcK"
        "sHl376oAvrrpZDHGeFAFl1OMaofpN/5vA2qMTJXljq1rSeMEVzsuh4Xv5x2jCOvrCU/0NDT8zgzts4h31QFf8an+GB98NxJnwUnY"
        "9nTX71lP/PjgQ9APy4Oe8+sjjpnbV8v5Px1nZm5SSX9nL2P1wI+ansYqOTQbNdRk3Pffrd/1ezVO4YssfEir6uMc8n6e3r9CT/6B"
        "Nr72Tf5Wzfd1ETCMd/5Uw+L6n/EbmvkyaHJLHgl7hmgdjP2E2eusOrkcUj/9xsD+kgUZyQLwe9T/tsPDNpzvGWXJ+3M9CsaWfoHQ"
        "XoJ8v5Pn//nl8DpVJRbY/TvfW1vu5A7NC2nbEd6hLEgGllJXQSy/xQo8Hd66XmG3hvTUcs2PlJm2Uu878avcgMj1H0DLfMd9v6RV"
        "pTYUqwrtzTanBxkQzwwNj5iSmppukbaiQIhrhOnnDdvMZzTIR1DMdhzTdXHx0Q+glS8z4a8QCnvx2ZdVIPKg2URH48KrEU2um9ew"
        "eaatxM1Xk58Lea9NoYkIlRxa9if6Q5kGITarB9vLzTWnfx1WLjTqUuLnAB6VEN7AuuRlF+EVZuziyPfs1DuQ41F88l+mBZN6gBWY"
        "W/6G2VtXp5aK+9KH3/pIA73Lcs9h57XBewKbD0vJ8JbtyrAwC9Hwjuf/HSejaUKALj7QCMlrtEAYwoT/LvS0j5ftjRNkc6Juj4BG"
        "W9oLDSNMykAwcyIJSzPE8GQs7bDPfzmtSEbjIvBF8J8nCpob1V9ycs8ynNy5XHe6d7JCabJ9P0ITmUCCaDBCTbuXty6LAL5GYjyF"
        "S395XMvMmvZpM+O8KA/bmNrEd8T5V0SFbCeGnBpSn5Coxf3+3zxmpwvLOzM0/8oPHONiz3BSDu63LLLQiDIxMUEvcJa3POtQG9OJ"
        "ZqNecM+JFjJ+aGZQlS6/t3bNytj4tA2CJ/z9+5MXHkNhoIMBLUlfEwDUmc+t6S4goNAIbbrbSiHPUJnfITplbWa0cxx7nzpJWFgq"
        "xCJ+OQFvfNiHVekC+Kib1c8Erk/7ERxdXUd5qQzIT+n7BwsG263bwUrp45p0VbIy54ZKKPMdaPTxHP1QU1Npc7POl0vOkIOv1Eqi"
        "t6fHqMKt/kQa6qcW8714De9qtTCkhyjwHB5F6pPGT16wg9tE4kHXeLsy7hq/Jgtp0PH2F5PHqm0rlShnnqv885wRXp4bNY4OoBMh"
        "WU6IfzH5QjeAqIyXTftN2sTfLiDiKeSwZgK5r2ZAOcnlIAWHOFU+/42pDaG7uj/nEBhz/ITEpzsnvfnGB5s2dDjeghqqtoVXmh9l"
        "aWMTAzkD+9SBY7EW7tmOzwJ8d+pDmBxPnaeIX0orR5ynmu7Zqi8zDJ49lrx4E4bX4j5vAdcswZc9K8Zo0nUZtpVMqdyvC7AM8L7H"
        "OYwXufhsMqYxFeTgftSa5NYHCS4nnzt8QHvmv31UC58ZirFH592CuOWPpRdSst4XVv2AMH0iR2dgGY4ps5VoX7Wm/E21A1kBaUzg"
        "f6k9vTp3kMTU8vJXHBwuW0uyaP7ZvZLKQnVgcdC5rfFKJyVLz8AgYRfp48OlqKx2RU/l0+BgzsmJ6DW1UmO85x/3rDOMhJlXuOMt"
        "Fqvd1uFtrlTPFyGPHhXMuB+O7z2ptMz7wxZ1f8HV7x5HO4bzESKzns3Jyee6a+rIhXjEh9qAHwic4AbfFVHi4Bbz61K9V68yPWLK"
        "rnt5ez8iqb3lRuLn5+Pb23MXXwSS1q2mfBfO9+gE6dGq7syi1fsNYTfYgq2xRLbDzUlZ1K7hEh1qOwa7ozUpYmMC+VskDTHBK7e+"
        "0JOCGQRR9fOmleUCmult/b5iBgrjf6cRvvg7YIXrmkm9S6ZHSGLg9B6DKDgbq4TP511wKd13uOjT9ft3WfGnT4+nGf1WBb6hvF8v"
        "0ZMEwoSCHL0Rc5k+T0o35CqPPXDmvr/AayLibdUXMjxM1L72R0YyLHGtQkXh9eeWTFYRuUBC21gT1m3cNoWyIEB5xB03CBdQ0NOV"
        "5Aa5dcVesUWhRHE8MQjy2L9Gnf/K84tyS9PyfTMliuuZQpeOGeFyddPbTVhJlz/UJGukFqfO6et3erD9G8sDxahpa4exs7MLCez1"
        "uVr6EFopGrQa6arVqtmDrizyzKc91bnYt+YolopIxM9eOP7MlfI6Ytla9Ki6jYcyK9aZoQrw6hsa3hDo7jQ0NnadTJ7Luc7v/rxN"
        "KzTo4midwc5t4eezDijJYlw46bBHgPQ3eYZCplAp8iaZSgFN2FLq/rt7jNo64fm8h/tDehZuX8C0b//UOnZujdeInKQeP3bhXYnt"
        "9WXdYEH9+OXopLzzjY0B2miPDZCwPTB2wQZBIayAwNDJCnl/aGBj7HEpRtLvb064d9jOc+P+q4By4ckAiRl9HAJWdRouMYLjjp/3"
        "PFu1JL6TFASUr4Gyh2ibCLjTf40yFt2j6VPFzGdK5Ml/vdZM9H6c5uIoHqcDumJoYLD3x3OggHd549Swy3sDTKTpMw7u6Emq7Eu/"
        "rQPK8ZgL5bpp/llpSTL66D8aaYzeu+9HSusfWkiHWFGYIfm4k1JkQErqNL7XzkvLEC5640HA/enkm+bfP3B7EleLRGFML52cqI7V"
        "drQu5BUdxpJjhB1AfCqOq7FnZ79/mRga7k84VWb5zjPRXiKUWrU678yj1z5srK3NJsrq/AQrBGfxl59UMp1OH+EqgYUp1ApcphRh"
        "728WyvmT9dvzx2mg/BZhk9+jo4Q/jXu57yX0MZ+yAolpAuRtjfSQ5ubmJRHklws0bXFUKUlMUVcYqbAQD1kZwFYCe2UmO2u2KRaF"
        "qDfSowoTYYCc1ElQd2/vkOm5RyTEC/Ge3vC+TEVj0DXT1jdRhpTDwwuZX6R2Nre29P/13g0DAgJCQ0NFXSPcb1gQ9VEoeW7Ak+oR"
        "xertZp/KLfP1OM16G0zwQyjGZj4KNuWUkCJhUULH+42Z5m9BiiVuo7qSWtDoebZ4duT9ezZgM8+sjhJ1ZdAp/mT66+dPN6rHxWBy"
        "zIizLiPjgNZSnXosW9Tg2X/soFhVmQkREKwXlL4wWmZa4zxeLd0vl1dSog3CNR+MhCJOuvUGifEVFbqvyWMRgGZ5JbwEfwm2trbG"
        "/+bv3K88DeybtU8M271rw6WVOOKEfRbqWnllvD0a1fO46iIoW20EnJverMrX2tpKOVtBzPgRWhN0FSI+Af5VDr/4Ri2OEGvr60PE"
        "Ek2hwVGN9RlLGkyyyVOVoK3gqhd7y33o46+Qwci7//PMS4djNqiT329j3Qq/7Ir2syz4VKTBGSi/O/QygzaRLo2GnSuleD8pKSng"
        "qHmmkUx0jeFTfAKSQG3810loJgSunhXvu88pUo9bkZv7/ORRWtNaiXhlw3zkQMDWU1qbl+sj5eiT3gQ0eQ8rjcsyM0uMg04GIoF8"
        "+AIK2Z4omgBv+pu7169IoEa1qJj2C0fQHb+jqaNkCYsm3x2Eld/m7STaLFIcErARPGVyo3LDj0zFo9oh3Ux5z+X91SERvSwllz8m"
        "pM37Xc/6+vq8vb13q/DPvn6vcxrFnSyb+x1uPDZdKIEzqZd3x/7emp/Xh0d629ramo4/IsnGxunk/jKxt7fX0Xnf33dzNZ4ebXnU"
        "gaRBLu/u7upoa8swf4AED09NfUJNiW6o7PTcf8A5tM98nhbMGnVI3cijj/GCxlJPspJRd8yTswZooYFktNeZ6W7HLxZA4l1H7gNa"
        "68uobcLW1nIwl9AXtdKPQkBkZOSBHjNtC8v7jsUv2APLfHWgoTI7u6q4+N04cCZSYLWmzHM3JwLYjvyGfPaMtQZ0/FWUtJuDIsGz"
        "oUBlt1K2ZLTrbaXBUT1tRGtgflTJIls3kMaW75d13U2m+rt4/pZnHFzqPnD8MF1V6qabsjiM71dggO5q0XDIBiug0kMwZplBpGNH"
        "4QiyBIhSMPuTg92dZETJG2APaIgwe3HdUrzGoKXdYGmOrYQJMBGzAgFl6v//v7f/z02inAcACuXiTpQ7dSbdv8oWAtgHygLTpypN"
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
    if not any(u["name"] == args.name for u in vault.users()):
        raise SystemExit("No such user.")
    if args.remove:
        vault.set_password(args.name, None)
        print(f"{args.name} has no password now. Their key still works.")
        return
    if sys.stdin.isatty():
        password = getpass.getpass(f"New password for {args.name}: ")
        if getpass.getpass("Once more: ") != password:
            raise SystemExit("Those are not the same. Nothing was changed.")
    else:
        password = sys.stdin.readline().rstrip("\r\n")
    try:
        vault.set_password(args.name, password)
    except Fail as fail:
        raise SystemExit(f"{fail.message.capitalize()}. Nothing was changed.") from None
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
