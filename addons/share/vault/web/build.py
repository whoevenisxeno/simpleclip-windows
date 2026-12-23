"""Packs the web page into ../server.py, which has to stay a single file
because older vaults only accept updates made of the files they know.

    python web/build.py
"""

import base64
import gzip
import re
import textwrap
from pathlib import Path

HERE = Path(__file__).resolve().parent
KINDS = {
    "index.html": "text/html; charset=utf-8",
    "app.css": "text/css; charset=utf-8",
    "app.js": "text/javascript; charset=utf-8",
    "icon.svg": "image/svg+xml",
    "icon-180.png": "image/png",
    "icon-512.png": "image/png",
    "manifest.json": "application/manifest+json",
    "geist-400.woff2": "font/woff2",
    "geist-600.woff2": "font/woff2",
    "OFL.txt": "text/plain; charset=utf-8",
}


def content(name):
    data = (HERE / name).read_bytes()
    return data if name.endswith((".woff2", ".png")) else data.replace(b"\r\n", b"\n")


def block():
    out = ["WEB = {"]
    for name, kind in KINDS.items():
        text = base64.b64encode(gzip.compress(content(name), 9, mtime=0)).decode()
        out.append(f'    "/{name}": ("{kind}", (')
        out += [f'        "{line}"' for line in textwrap.wrap(text, 100)]
        out.append("    )),")
    return "\n".join([*out, "}"])


def main():
    path = HERE.parent / "server.py"
    text = path.read_text("utf-8")
    text, n = re.subn(r"(?<=# WEB BEGIN\n).*?(?=\n# WEB END)", lambda _: block(), text, flags=re.S)
    if n != 1:
        raise SystemExit("server.py has lost its WEB markers")
    path.write_text(text, "utf-8", newline="\n")
    print(f"packed {len(KINDS)} files, server.py is now {len(text) // 1024} KB")


if __name__ == "__main__":
    main()
