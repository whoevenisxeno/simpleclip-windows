"""Packs the icon files from the mark drawn in sc-core.

    SC_ICON_DUMP=<empty folder> cargo test -p sc-core dump_icons
    python assets/make-icon.py <that folder>
"""
import pathlib
import sys

from PIL import Image

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
dump = pathlib.Path(sys.argv[1])
here = pathlib.Path(__file__).parent
images = {n: Image.frombytes("RGBA", (n, n), (dump / f"{n}.rgba").read_bytes()) for n in SIZES}

images[256].save(here / "icon-256.png")
images[64].save(here / "icon-64.png")
images[256].save(
    here / "simpleclip.ico",
    sizes=[(n, n) for n in SIZES],
    append_images=[images[n] for n in SIZES[:-1]],
)
