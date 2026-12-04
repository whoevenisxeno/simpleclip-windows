"""Makes the pictures the Discord status shows, from the mark drawn in sc-core.

    SC_ART_DUMP=<empty folder> cargo test -p sc-core dump_shared_art
    python assets/make-discord-art.py <that folder>

Discord loads them from the repository, so a changed picture needs a new folder
name (it caches by address).
"""
import pathlib
import sys

from PIL import Image

MARK, CANVAS = 840, 1024
dump = pathlib.Path(sys.argv[1])
out = pathlib.Path(__file__).parent / "discord"
out.mkdir(exist_ok=True)
for raw in sorted(dump.glob("*.rgba")):
    mark = Image.frombytes("RGBA", (MARK, MARK), raw.read_bytes())
    # Room around it, because Discord rounds the corners off.
    image = Image.new("RGBA", (CANVAS, CANVAS), (0, 0, 0, 0))
    image.alpha_composite(mark, ((CANVAS - MARK) // 2,) * 2)
    image.save(out / f"{raw.stem}.png", optimize=True)
