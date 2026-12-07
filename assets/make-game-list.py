"""Makes assets/games.tsv: the programs Discord knows as games, with the picture
Discord keeps for each, so the status can show the game being clipped.

    python assets/make-game-list.py

The list comes from Discord's public list of detectable games. One row per
Windows program: the program (with the folder it sits in, when Discord gives
one), the game's id, its picture, and its name, separated by tabs.
"""
import json
import pathlib
import urllib.request

URL = "https://discord.com/api/v9/applications/detectable"
out = pathlib.Path(__file__).parent / "games.tsv"
request = urllib.request.Request(URL, headers={"User-Agent": "simpleclip-game-list"})
games = json.load(urllib.request.urlopen(request, timeout=60))

rows = set()
for game in games:
    picture = game.get("icon_hash") or game.get("icon")
    name = " ".join(game["name"].split())
    if not picture or not name or "\t" in name:
        continue
    for exe in game.get("executables", []):
        path = exe["name"].lower().replace("\\", "/").lstrip("/")
        if exe.get("os") != "win32" or exe.get("is_launcher") or not path.endswith(".exe"):
            continue
        # Discord marks some as "<" or ">" for "anywhere", meaning no folder.
        path = path.lstrip("<>")
        rows.add((path, game["id"], picture, name))

with open(out, "w", encoding="utf-8", newline="\n") as f:
    for row in sorted(rows):
        f.write("\t".join(row) + "\n")
print(len(rows), "programs,", out.stat().st_size // 1024, "KB")
