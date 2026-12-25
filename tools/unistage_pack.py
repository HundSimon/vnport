# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a game pack (game.pak) from a game whose stage runs on the Unistage engine.

Unistage is vnport's own name for it: Unity games whose story is a table of
commands and whose characters are Spine skeletons.

Usage: uv run tools/unistage_pack.py <game_dir> <out_dir> [--title T] [--jobs N]

<game_dir> is the folder with the game's exe. A Patch folder beside it belongs
to the game and is packed too. --jobs limits how many files are compressed at
a time.

What goes into the pak (same LMPK layout as tools/pack.py):
  game.json                engine "unistage", title, screen size, whether the patch is there,
                           the address of the game's shop page
  story/<path>.json        a scenario's rows, as the game stores them
  loc/names.json, ui.json  its string tables
  title.json               what stands on the stage behind the title menu
  pic/<kind>/<path>.png    pictures; <kind> is bg, cg or object
  pics.json                size, pixels per unit and pivot of each of them
  spine/<name>.json, .atlas, spine/<page>.png  the characters
  spine.json               scale, default mix and blending of each character
  snd/<kind>/<path>.ogg    sounds; <kind> is bgm or se
  fx.json                  what the effect prefabs do
  ui.json, ui/*, fonts/*   the interface scene and what it uses (see unity_ui.py);
                           "objects" maps a prefab's name to its node

Only pictures and sounds the scripts name are packed. Next to the pak it writes
icon.png, the exe's icon, which build_android.sh turns into the launcher icon.
"""

import io
import json
import math
import os
import re
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Lock

import UnityPy

from exe_icon import write_icon
from pack import norm, write_pak
from unity_ui import Scene, ogg, png

# The folder of each command's files, and the pack's name for it.
KINDS = {"背景": ("04_BG", "bg"), "CG": ("02_CG", "cg"), "物件": ("04_Object", "object"),
         "BGM": ("11_BGM", "bgm"), "SE": ("12_SE", "se")}
ART = "Art/Addressables/"
SCENARIOS = "Data/Addressables/Scenarios/"
# Prefabs that are part of the interface.
SCREENS = ["MainMenu", "Settings", "QuitConfirm", "ReturnMainConfirm", "Object_Common_PlayerNameInput", "Object_Common_Wishlist"]


def finite(v):
    """JSON has no infinity; what Unity stores as such becomes null."""
    if isinstance(v, dict):
        return {k: finite(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [finite(x) for x in v]
    return None if isinstance(v, float) and not math.isfinite(v) else v


def compact(v):
    return json.dumps(finite(v), ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def contents(scene):
    """Every asset of the bundles by its path below the game's folder: {path: {type: object}}."""
    out = {}
    for o in scene.env.objects:
        if o.type.name != "AssetBundle":
            continue
        for path, info in o.read_typetree()["m_Container"]:
            path = re.sub(r"^Assets/_[^/]+/", "", path).removeprefix("Patch/")
            at = scene.resolve(o, info["asset"]["m_FileID"], info["asset"]["m_PathID"])
            if at is not None:
                out.setdefault(path, {})[at.type.name] = at
    return out


def shop(data_dir):
    """The shop page that the game's code names, or ""."""
    code = data_dir / "il2cpp_data/Metadata/global-metadata.dat"
    found = re.search(rb"https://store\.steampowered\.com/app/\d+/", code.read_bytes()) if code.exists() else None
    return found[0].decode() if found else ""


def text(asset):
    t = asset["TextAsset"].read().m_Script
    return t.encode("utf-8", "surrogateescape") if isinstance(t, str) else bytes(t)


def used(stories, title):
    """The (kind, key) pairs of the pictures and sounds the game shows and plays."""
    want = {(d["Kind"], d["Key"]) for d in title["Displayable"]["Displayables"]}
    want |= {(d["Kind"], d["Key"]) for d in title["Audio"]["Sounds"]}
    for rows in stories.values():
        for r in rows:
            if r["Keyword"] in KINDS and len(r["ParamStrings"]) > 1:
                want.add((r["Keyword"], r["ParamStrings"][1]))
    return want


def convert(name, asset, reading):
    """Turn one picture or sound into a file of the pack."""
    info = None
    if "AudioClip" in asset:
        with reading:
            wav = next(iter(asset["AudioClip"].read().samples.values()))
        return name + ".ogg", ogg(wav), None
    with reading:
        image = asset["Texture2D"].read().image
        if "Sprite" in asset:
            s = asset["Sprite"].read()
            info = {"w": s.m_Rect.width, "h": s.m_Rect.height, "ppu": s.m_PixelsToUnits, "pivot": [s.m_Pivot.x, s.m_Pivot.y]}
    return name + ".png", png(image), info


def curve(c):
    """An AnimationCurve as [time, value, slope in, slope out] keys."""
    return [[round(k[f], 5) for f in ("time", "value", "inSlope", "outSlope")] for k in c["m_Curve"]]


def plain(v):
    """A field as plain numbers: vectors and colours as lists, curves as keys."""
    if isinstance(v, dict):
        if "m_Curve" in v:
            return curve(v)
        if set(v) <= {"x", "y", "z", "w", "r", "g", "b", "a"}:
            return [round(x, 6) for x in v.values()]
        return None
    return round(v, 6) if isinstance(v, float) else v


def effects(scene, root):
    """What an effect prefab does: its scripts with their numbers, one per object of the prefab."""
    parts, todo = [], [root]
    while todo:
        go = todo.pop()
        part = {}
        for c in go.read_typetree()["m_Component"]:
            o = scene.resolve(go, c["component"]["m_FileID"], c["component"]["m_PathID"])
            if o is None:
                continue
            kind, d = o.type.name, o.read_typetree()
            if kind == "Transform":
                part["at"], part["scale"] = plain(d["m_LocalPosition"]), plain(d["m_LocalScale"])
                for ch in d["m_Children"]:
                    t = scene.resolve(o, ch["m_FileID"], ch["m_PathID"])
                    g = t.read_typetree()["m_GameObject"]
                    todo.append(scene.resolve(t, g["m_FileID"], g["m_PathID"]))
            elif kind == "MeshRenderer":
                m = scene.resolve(o, *d["m_Materials"][0].values()).read_typetree()["m_SavedProperties"]
                part["material"] = {k: plain(v) for k, v in m["m_Floats"] + m["m_Colors"]}
            elif kind == "MonoBehaviour":
                name = scene.script(o)
                if name == "Volume":
                    p = scene.resolve(o, *d["sharedProfile"].values())
                    part["volume"] = {}
                    for ref in p.read_typetree()["components"] if p else []:
                        c = scene.resolve(p, *ref.values())
                        part["volume"][scene.script(c)] = {
                            k: plain(v["m_Value"]) for k, v in c.read_typetree().items() if isinstance(v, dict) and "m_Value" in v}
                else:
                    part["type"] = name
                    part.update({k.lstrip("_"): plain(v) for k, v in d.items() if not k.startswith("m_") and plain(v) is not None})
        if "type" in part:
            parts.append(part)
    return parts


def spine(asset):
    """How the game's Spine data asset sets a character up."""
    d = asset["MonoBehaviour"].read_typetree()
    blends = d.get("blendModeMaterials", {})
    return {
        "scale": round(d["scale"], 6), "mix": d["defaultMix"],
        "mixes": [[a, b, t] for a, b, t in zip(d["fromAnimation"], d["toAnimation"], d["duration"])],
        "multiply": bool(blends.get("multiplyMaterials")), "screen": bool(blends.get("screenMaterials")),
    }


def cut_fonts(entries, ui, letters):
    """Cut the fonts down to what the game shows and what is likely in a player's name."""
    from fontTools import subset
    from fontTools.ttLib import TTFont

    letters = set(letters) | {chr(c) for c in [*range(0x20, 0x250), *range(0x2010, 0x2040), *range(0x3000, 0x3100), *range(0xFF01, 0xFFA0)]}
    # The common characters of Big5 and of JIS.
    letters |= {bytes([a, b]).decode("big5", "ignore") for a in range(0xA4, 0xC7) for b in [*range(0x40, 0x7F), *range(0xA1, 0xFF)]}
    letters |= {bytes([a, b]).decode("euc_jp", "ignore") for a in range(0xB0, 0xD0) for b in range(0xA1, 0xFF)}
    want = {c["m_fontAsset"]["font"].removesuffix(" SDF").lower()
            for n in ui["nodes"].values() for c in n["comps"] if isinstance(c.get("m_fontAsset"), dict)}
    want |= {f["font"].removesuffix(" SDF").lower()
             for n in ui["nodes"].values() for c in n["comps"] if c["type"] == "LocalizationController" for f in c["_fonts"] if f}
    for name in [n for n in entries if n.startswith("fonts/")]:
        data = entries.pop(name)
        if Path(name).stem not in want:
            continue
        font = TTFont(io.BytesIO(data), fontNumber=0)
        opts = subset.Options()
        opts.layout_features = []
        opts.hinting = False
        sub = subset.Subsetter(opts)
        sub.populate(text="".join(sorted(c for c in "".join(letters) if ord(c) >= 0x20)))
        sub.subset(font)
        buf = io.BytesIO()
        font.save(buf)
        entries[name] = buf.getvalue()


def main():
    args = sys.argv[1:]
    options = {"--title": None, "--jobs": max(1, (os.cpu_count() or 2) // 2)}
    for o in options:
        if o in args:
            i = args.index(o)
            options[o] = args[i + 1]
            del args[i : i + 2]
    game_dir, out = Path(args[0]), Path(args[1])
    data_dir = next(game_dir.glob("*_Data"))
    out.mkdir(parents=True, exist_ok=True)
    write_icon(game_dir, out)

    patch = sorted((game_dir / "Patch").rglob("*.bundle"))
    files = sorted((data_dir / "StreamingAssets/aa").rglob("*_assets_all_*.bundle")) + patch
    if not files:
        raise SystemExit(f"{game_dir}: no Unistage bundles found")
    inside = Scene.bundle(UnityPy.load(*map(str, files)))
    assets = contents(inside)

    entries, stories = {}, {}
    for path, a in assets.items():
        if path.startswith(SCENARIOS) and path.count("/") > 3:
            rows = json.loads(text(a).decode("utf-8-sig"))
            stories[path] = rows
            entries["story/" + norm(path.removeprefix(SCENARIOS))] = compact(rows)
    tables = {n: json.loads(text(assets[f"Data/Addressables/Localization/{n}.json"]).decode("utf-8-sig")) for n in ("Names", "UI")}
    for n, t in tables.items():
        entries[f"loc/{n.lower()}.json"] = compact(t)
    title = json.loads(text(assets["Data/Addressables/InitialStates/MainStage.json"]).decode("utf-8-sig"))
    entries["title.json"] = compact(title)

    characters = {}
    work, prefabs = [], {}
    for path, a in assets.items():
        name = path.removeprefix(ART + "01_Tachie/")
        if name == path:
            continue
        if "TextAsset" in a:
            entries["spine/" + norm(name.removesuffix(".txt"))] = compact(json.loads(text(a))) if name.endswith(".json") else text(a)
        elif "Texture2D" in a:
            work.append(("spine/" + norm(name.removesuffix(".png")), a))
        elif name.endswith("_SkeletonData.asset"):
            characters[norm(name.removesuffix("_SkeletonData.asset"))] = spine(a)
    entries["spine.json"] = compact(characters)
    for kind, key in sorted(used(stories, title)):
        folder, short = KINDS[kind]
        path = f"{ART}{folder}/{key}"
        if path not in assets:
            print(f"warning: the scripts name {path}, which the game does not have")
        elif key.endswith(".prefab"):
            prefabs[norm(key)] = assets[path]["GameObject"]
        else:
            place = "snd" if "AudioClip" in assets[path] else "pic"
            work.append((f"{place}/{short}/{norm(key)}".rsplit(".", 1)[0], assets[path]))

    # The files are read one at a time: they share a reader. Compressing is what takes long.
    pics, reading = {}, Lock()
    with ThreadPoolExecutor(int(options["--jobs"])) as pool:
        for name, data, info in pool.map(lambda w: convert(*w, reading), work):
            entries[name] = data
            if info:
                pics[name.removesuffix(".png").removeprefix("pic/")] = info
    entries["pics.json"] = compact(pics)

    entries["fx.json"] = compact({k: e for k, go in prefabs.items() if (e := effects(inside, go))})
    screens = {n: a["GameObject"] for p, a in assets.items() if "GameObject" in a and (n := Path(p).stem) in SCREENS}
    part = inside.export(list(screens.values()))
    version = UnityPy.load(str(data_dir / "level0")).objects[0].assets_file.unity_version
    scene = Scene(data_dir, version, "AssetStudio")
    ui = scene.export()
    for k in ("nodes", "sprites", "assets", "tmp_fonts"):
        ui[k] = {**part[k], **ui[k]}
    ui["objects"] = {n: inside.oid(o) for n, o in screens.items()}
    entries.update(inside.entries)
    entries.update(scene.entries)
    entries.update(scene.fonts())
    shown = json.dumps([list(stories.values()), tables], ensure_ascii=False)
    cut_fonts(entries, ui, shown)
    entries["ui.json"] = compact(ui)

    entries["game.json"] = compact({
        "engine": "unistage", "title": options["--title"] or data_dir.name.removesuffix("_Data"),
        "width": 1920, "height": 1080, "patch": bool(patch), "store": shop(data_dir),
    })
    count, size = write_pak(entries, out / "game.pak")
    print(f"{out / 'game.pak'}: {count} entries, {size / 1048576:.1f} MiB")


if __name__ == "__main__":
    main()
