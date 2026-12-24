# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a game pack (game.pak) from a Unity game made with the Utage engine.

Usage: uv run tools/utage_pack.py <game_dir> <out_dir> [--patch zip]... [--title T] [--jobs N]

<game_dir> is the folder with the game's exe. Every *.zip given with --patch
is laid over the game's StreamingAssets folder before extraction; a file in a
patch replaces the game's file with the same path. A patch that also changes the
game's own data files has to be copied over the game folder first. --jobs limits
the number of worker processes (each needs up to about 500 MB of memory).

What goes into the pak (same LMPK layout as tools/pack.py):
  game.json               engine "utage", title, screen size, patches
  scenario.json           every sheet: {name: {"header": [...], "rows": [[row, comment, [cells]]]}}
  img/<path>.png          a texture bundle's image; <path> is the bundle path
                          without ".asset", lower case (e.g. img/texture/bg/bg_black.png)
  dice/<path>.json        a Dicing bundle: cell size, padding and each pattern's cells
  dice/<path>/<atlas>.png its atlas images
  snd/<path>.ogg          an audio bundle, re-encoded to Ogg Vorbis
  vid/<name>.m1v, .ogg    a video the texture sheet names: MPEG-1 picture, Vorbis sound,
  vid/<name>.json         and its size, frame rate and frame count
  ui.json, ui/*, fonts/*  the UI scene and what it uses (see utage_ui.py); prefab
                          bundles are added to it, "objects" maps their path to a node

Next to the pak it writes icon.png, the exe's icon, which
build_android.sh turns into the APK's launcher icon.
"""

import io
import json
import os
import re
import subprocess
import sys
import tempfile
import zipfile
from multiprocessing import get_context
from pathlib import Path

import UnityPy
from PIL import Image

from pack import read_pak, write_pak
from utage_ui import Scene


LANGUAGES = ["Japanese", "English", "Spanish", "Swedish", "ChineseTraditional", "ChineseSimplified", "Korean", "Thai", "French", "Vietnamese"]


def find_root(game_dir):
    """The StreamingAssets/<project>/<platform> folder that holds the bundles."""
    for data in sorted(Path(game_dir).glob("*_Data")):
        for scen in sorted((data / "StreamingAssets").glob("*/*/*.scenarios.asset")):
            return scen.parent
    raise SystemExit(f"{game_dir}: no Utage scenario bundle found")


def gather(root, patches):
    """Map each bundle's relative path (lower case) to a loader of its bytes."""
    files = {}
    for p in root.rglob("*.asset"):
        files[p.relative_to(root).as_posix().lower()] = ("file", str(p))
    proj = "/".join(root.parts[-2:]).lower() + "/"
    for zp in patches:
        with zipfile.ZipFile(zp) as z:
            for n in z.namelist():
                if n.lower().startswith(proj) and n.lower().endswith(".asset"):
                    files[n[len(proj):].lower()] = ("zip", str(zp), n)
    return files


def load(src):
    if src[0] == "file":
        return Path(src[1]).read_bytes()
    with zipfile.ZipFile(src[1]) as z:
        return z.read(src[2])


def png(im):
    buf = io.BytesIO()
    im.save(buf, "PNG", optimize=False, compress_level=6)
    return buf.getvalue()


def grid(g):
    rows = [[r["rowIndex"], r["isCommentOut"], r["strings"]] for r in g["rows"] if not r["isEmpty"]]
    hdr = next((r[2] for r in rows if r[0] == g["headerRow"]), [])
    return {"header": hdr, "rows": [r for r in rows if r[0] != g["headerRow"]]}


def scenario(data):
    env = UnityPy.load(data)
    sheets, chapters = {}, []
    for o in env.objects:
        if o.type.name != "MonoBehaviour":
            continue
        d = o.read_typetree()
        for g in d.get("importGridList", []):
            sheets[g["name"].split(":")[-1]] = grid(g)
        if "settingList" in d:
            chapters.append(d.get("chapterName", ""))
            for g in d["settingList"]:
                sheets[g["name"].split(":")[-1]] = grid(g)
    return {"chapters": chapters, "sheets": sheets}


def ogg(wav):
    r = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", "pipe:0", "-c:a", "libvorbis", "-q:a", "3", "-f", "ogg", "pipe:1"],
        input=wav, capture_output=True, check=True,
    )
    return r.stdout


def convert(item):
    """Turn one bundle into (pak entries, UI nodes, warnings). Runs in a worker process."""
    rel, src = item
    key = rel[: -len(".asset")]
    out, notes = {}, []
    env = UnityPy.load(load(src))
    if any(o.type.name == "GameObject" for o in env.objects):
        scene = Scene.bundle(env)
        ui = scene.export()
        if not ui["prefabs"]:
            return {}, None, [f"{rel}: prefab without a root object"]
        return scene.entries, {"key": key, **ui}, notes
    textures, dicing = {}, None
    for o in env.objects:
        t = o.type.name
        if t == "Texture2D":
            try:
                tex = o.read()
                textures[tex.m_Name] = tex.image
            except Exception as e:
                notes.append(f"{rel}: texture {o.peek_name()} not read ({type(e).__name__}: {e})")
        elif t == "MonoBehaviour":
            d = o.read_typetree()
            if "textureDataList" in d:
                dicing = d
        elif t == "AudioClip":
            clip = o.read()
            for _, wav in clip.samples.items():
                out[f"snd/{key}.ogg"] = ogg(wav)
                break
    if dicing:
        out[f"dice/{key}.json"] = json.dumps({
            "cell": dicing["cellSize"],
            "pad": dicing["padding"],
            "patterns": {
                p["name"]: {"atlas": p["atlasName"], "w": p["width"], "h": p["height"],
                            "cells": p["cellIndexList"], "clear": p["transparentIndex"]}
                for p in dicing["textureDataList"]
            },
        }, separators=(",", ":")).encode()
        for name, im in textures.items():
            out[f"dice/{key}/{name.lower()}.png"] = png(im)
    elif textures:
        im = next(iter(textures.values()))
        out[f"img/{key}.png"] = png(im)
    return out, None, notes


def merge_prefab(ui, part):
    """Add a prefab bundle's nodes to the UI scene's."""
    ui["nodes"].update(part["nodes"])
    ui["sprites"].update(part["sprites"])
    ui["tmp_fonts"].update({k: v for k, v in part["tmp_fonts"].items() if k not in ui["tmp_fonts"]})
    ui.setdefault("objects", {})[part["key"]] = part["prefabs"][0]


VIDEO_SIZE = (1280, 720)


def video(item):
    """Re-encode one video as MPEG-1, which the player can decode on any device."""
    name, data = item
    with tempfile.TemporaryDirectory() as d:
        src, pic, snd = Path(d, "in"), Path(d, "out.m1v"), Path(d, "out.ogg")
        src.write_bytes(data)
        info = json.loads(subprocess.run(
            ["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(src)],
            capture_output=True, check=True).stdout)["streams"]
        v = next(s for s in info if s["codec_type"] == "video")
        num, den = map(int, v["r_frame_rate"].split("/"))
        rate = num / den
        if rate > 45:
            num, rate = num, rate / 2
            den *= 2
        # MPEG-1 knows only a few frame rates.
        fps = min(("24000/1001", "24", "25", "30000/1001", "30"), key=lambda r: abs(eval(r) - rate))
        w, h = VIDEO_SIZE
        subprocess.run(
            ["ffmpeg", "-v", "error", "-i", str(src), "-map", "0:v:0", "-vf", f"scale={w}:{h}:flags=lanczos",
             "-r", fps, "-pix_fmt", "yuv420p", "-c:v", "mpeg1video", "-q:v", "3", "-bf", "2", "-g", "15",
             "-threads", "2", "-f", "mpeg1video", str(pic)], check=True)
        out = {f"vid/{name}.m1v": pic.read_bytes()}
        if any(s["codec_type"] == "audio" for s in info):
            subprocess.run(["ffmpeg", "-v", "error", "-i", str(src), "-map", "0:a:0", "-ac", "2",
                            "-c:a", "libvorbis", "-q:a", "4", str(snd)], check=True)
            out[f"vid/{name}.ogg"] = snd.read_bytes()
        out[f"vid/{name}.json"] = json.dumps({"width": v["width"], "height": v["height"], "fps": eval(fps)}).encode()
        return out


def videos(scen, data_dir):
    """The (name, file) pairs of the videos in the texture sheet, from the game's main data files."""
    sheet = scen["sheets"].get("Texture", {"header": [], "rows": []})
    want = set()
    for r in sheet["rows"]:
        d = dict(zip(sheet["header"], r[2]))
        if d.get("FileType") == "Video" and not r[1]:
            want.add(Path(d["FileName"]).stem.lower())
    if not want:
        return
    for o in UnityPy.load(str(data_dir / "resources.assets")).objects:
        if o.type.name == "VideoClip" and o.peek_name().lower() in want:
            res = o.read_typetree(check_read=False)["m_ExternalResources"]
            with open(data_dir / Path(res["m_Source"]).name, "rb") as f:
                f.seek(res["m_Offset"])
                want.discard(o.peek_name().lower())
                yield o.peek_name().lower(), f.read(res["m_Size"])
    for name in sorted(want):
        print(f"warning: no video {name}")


CJK_SRC = "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"
# Font file -> (face index in CJK_SRC, the text columns it has to cover).
# Japanese text sits in the "Text" column of scenario sheets; the Latin
# languages are drawn with the Japanese face too.
CJK_FONTS = {
    "ja": (0, {"Text", "NameText", "Japanese", "English", "Spanish", "Swedish", "French", "Title"}),
    "ko": (1, {"Korean"}),
    "sc": (2, {"ChineseSimplified"}),
    "tc": (3, {"ChineseTraditional"}),
}


# Unity's built-in font (LegacyRuntime) is Arial; Liberation Sans has the
# same metrics. Set VNPORT_LATIN_FONT to use another file.
LATIN_SRC = os.environ.get("VNPORT_LATIN_FONT", "/usr/share/fonts/liberation/LiberationSans-Regular.ttf")


def sheet_chars(scen):
    return {c for sheet in scen["sheets"].values() for r in sheet["rows"] for cell in r[2] for c in cell}


def legacy_font(ui, scen=None):
    """A subset of an Arial-compatible font for legacy uGUI Text, if one is installed.

    `scen` is given for a game that draws all its text with uGUI Text."""
    from fontTools import subset
    from fontTools.ttLib import TTFont

    if not os.path.exists(LATIN_SRC):
        return {}
    # Symbols can come from the string tables, not only from the labels in the scene.
    used = set(chr(c) for c in range(0x20, 0x7F)) | set("…‥―–—‘’“”■□▲△▼▽●○◆◇★☆♪←→↑↓×÷")
    for n in ui["nodes"].values():
        for c in n["comps"]:
            if c["type"] in ("Text", "UguiNovelText") and isinstance(c.get("m_Text"), str):
                used |= set(c["m_Text"])
    if scen:
        used |= {c for c in sheet_chars(scen) if 0x20 <= ord(c) < 0x2000}
    font = TTFont(LATIN_SRC)
    opts = subset.Options()
    opts.hinting = False
    sub = subset.Subsetter(opts)
    sub.populate(text="".join(sorted(used)))
    sub.subset(font)
    buf = io.BytesIO()
    font.save(buf)
    return {"fonts/legacy.ttf": buf.getvalue()}


# TMP's "NotoSans" (atlas only, so not extractable) is Noto Sans; its Latin letters are wider than the
# CJK family's, so lines wrap differently without it. Set VNPORT_NOTOSANS to use another file.
NOTO_SRC = os.environ.get("VNPORT_NOTOSANS", "/usr/share/fonts/noto/NotoSans-Regular.ttf")


def tmp_noto_fonts(scen, ui):
    """A Noto Sans subset under each UI font named like "...NotoSans0 SDF", if it is installed."""
    from fontTools import subset
    from fontTools.ttLib import TTFont

    names = set()
    used = set(chr(c) for c in range(0x20, 0x7F)) | set("…‥―—–‘’“”　")
    for n in ui["nodes"].values():
        for c in n["comps"]:
            asset = c.get("m_fontAsset")
            if isinstance(asset, dict) and re.search(r"NotoSans\d* SDF$", asset.get("font", "")):
                names.add(asset["font"].removesuffix(" SDF").replace(" ", "").lower())
            for key in ("m_text", "m_Text"):
                if isinstance(c.get(key), str):
                    used |= set(c[key])
    if not names or not os.path.exists(NOTO_SRC):
        return {}
    for sheet in (scen or {}).get("sheets", {}).values():
        for r in sheet["rows"]:
            for cell in r[2]:
                used |= set(cell)
    font = TTFont(NOTO_SRC)
    opts = subset.Options()
    opts.hinting = False
    sub = subset.Subsetter(opts)
    sub.populate(text="".join(sorted(c for c in used if ord(c) >= 0x20)))
    sub.subset(font)
    buf = io.BytesIO()
    font.save(buf)
    return {f"fonts/{name}.ttf": buf.getvalue() for name in names}


def cjk_fonts(scen, ui):
    """Subsets of Noto Sans CJK, one per script, cut to the characters used."""
    from fontTools import subset
    from fontTools.ttLib import TTCollection

    base = set(chr(c) for c in range(0x20, 0x7F)) | set("…‥―ー─「」『』（）！？、。・〜～“”‘’　")
    used = {k: set(base) for k in CJK_FONTS}
    for sheet in scen["sheets"].values():
        hdr = sheet["header"]
        for k, (_, cols) in CJK_FONTS.items():
            idx = [i for i, h in enumerate(hdr) if h in cols]
            for r in sheet["rows"]:
                for i in idx:
                    if i < len(r[2]):
                        used[k] |= set(r[2][i])
    for n in ui["nodes"].values():
        for c in n["comps"]:
            if isinstance(c.get("m_text"), str):
                used["ja"] |= set(c["m_text"])
            if isinstance(c.get("m_Text"), str):
                used["ja"] |= set(c["m_Text"])
    # A Chinese line is drawn with the Japanese face wherever its font asset has
    # the character (the message window's own asset is the Japanese one).
    atlas = set("".join(v["chars"] for n, v in ui.get("tmp_fonts", {}).items() if "NotoSansJP" in n))
    used["ja"] |= (used["sc"] | used["tc"]) & atlas
    out = {}
    for k, (face, _) in CJK_FONTS.items():
        font = TTCollection(CJK_SRC).fonts[face]  # fresh: faces share tables
        opts = subset.Options()
        opts.layout_features = ["kern", "palt", "vert"]
        opts.name_IDs = ["*"]
        opts.hinting = False
        sub = subset.Subsetter(opts)
        sub.populate(text="".join(sorted(c for c in used[k] if ord(c) >= 0x20)))
        sub.subset(font)
        buf = io.BytesIO()
        font.save(buf)
        out[f"fonts/{k}.otf"] = buf.getvalue()
    return out


def cut_fonts(entries, scen, ui):
    """Cut the game's own large fonts down to the characters it can show."""
    from fontTools import subset
    from fontTools.ttLib import TTFont

    used = sheet_chars(scen) | {chr(c) for c in range(0x20, 0x250)} | set("…‥―ー─「」『』（）！？、。・〜～“”‘’　♪★☆♥♡")
    # A player's name can be any kana or common letter.
    used |= {chr(c) for c in range(0x3040, 0x3100)} | {chr(c) for c in range(0xFF01, 0xFFA0)}
    for n in ui["nodes"].values():
        for c in n["comps"]:
            used |= set(c["m_Text"]) if isinstance(c.get("m_Text"), str) else set()
    for name, data in list(entries.items()):
        if name.startswith("fonts/") and len(data) > 1 << 20:
            font = TTFont(io.BytesIO(data), fontNumber=0)
            opts = subset.Options()
            opts.layout_features = ["kern"]
            opts.hinting = False
            sub = subset.Subsetter(opts)
            sub.populate(text="".join(sorted(c for c in used if ord(c) >= 0x20)))
            sub.subset(font)
            buf = io.BytesIO()
            font.save(buf)
            entries[name] = buf.getvalue()


def languages(scen):
    """The languages the script is written in, in the order a language button steps through."""
    count = {}
    for sheet in scen["sheets"].values():
        head = sheet["header"]
        if "Text" not in head or "Command" not in head:
            continue
        cols = [(i, "Japanese" if h == "Text" else h) for i, h in enumerate(head) if h == "Text" or h in LANGUAGES]
        for row in sheet["rows"]:
            for i, name in cols:
                if i < len(row[2]) and row[2][i].strip():
                    count[name] = count.get(name, 0) + 1
    most = max(count.values(), default=0)
    found = [n for n in LANGUAGES if count.get(n, 0) * 2 > most]
    return sorted(found, key=lambda n: n != "English")


def color_space(data_dir):
    """True if the game blends in linear light (Unity's Linear colour space)."""
    for o in UnityPy.load(str(data_dir / "globalgamemanagers")).objects:
        if o.type.name == "PlayerSettings":
            return o.read_typetree(check_read=False)["m_ActiveColorSpace"] == 1
    return True


def write_icon(game_dir, out):
    """Save the game exe's largest icon as <out>/icon.png."""
    from PIL import Image

    from exe_icon import largest_icon

    for exe in sorted(game_dir.glob("*.exe")):
        if exe.name.startswith("UnityCrashHandler"):
            continue
        data = largest_icon(exe.read_bytes())
        if data:
            Image.open(io.BytesIO(data)).convert("RGBA").save(out / "icon.png")
            print(f"{out / 'icon.png'}: from {exe.name}")
            return


def main():
    args = sys.argv[1:]
    patches, title = [], None
    while "--patch" in args:
        i = args.index("--patch")
        patches.append(Path(args[i + 1]))
        del args[i : i + 2]
    if "--title" in args:
        i = args.index("--title")
        title = args[i + 1]
        del args[i : i + 2]
    jobs = max(1, (os.cpu_count() or 2) - 1)
    if "--jobs" in args:
        i = args.index("--jobs")
        jobs = int(args[i + 1])
        del args[i : i + 2]
    ui_only = "--ui-only" in args
    if ui_only:
        args.remove("--ui-only")
    game_dir, out = Path(args[0]), Path(args[1])
    out.mkdir(parents=True, exist_ok=True)
    write_icon(game_dir, out)
    root = find_root(game_dir)
    data_dir = root.parents[2]
    files = gather(root, patches)
    scen_src = files.pop(next(k for k in files if k.endswith(".scenarios.asset")))

    entries = read_pak(out / "game.pak") if ui_only else {}
    if ui_only:
        # Re-export only the UI scene and the prefab bundles into an existing pack.
        scen = json.loads(entries["scenario.json"])
        old = json.loads(entries["ui.json"]).get("objects", {})
        files = {k: v for k, v in files.items() if k[: -len(".asset")] in old}
    else:
        scen = scenario(load(scen_src))
        entries["scenario.json"] = json.dumps(scen, ensure_ascii=False, separators=(",", ":")).encode()

    items, prefabs, notes = sorted(files.items()), [], []
    # UnityPy keeps memory, so workers are replaced now and then.
    with get_context("forkserver").Pool(jobs, maxtasksperchild=50) as pool:
        films = [] if ui_only else [pool.apply_async(video, (v,)) for v in videos(scen, data_dir)]
        for i, (part, prefab, warn) in enumerate(pool.imap(convert, items, chunksize=4)):
            entries.update(part)
            notes += warn
            if prefab:
                prefabs.append(prefab)
            if i % 200 == 0:
                print(f"  {i}/{len(items)} bundles", flush=True)
        for f in films:
            entries.update(f.get())
    for n in notes:
        print(f"warning: {n}")

    version = UnityPy.load(str(data_dir / "level0")).objects[0].assets_file.unity_version
    scene = Scene(data_dir, version)
    ui = scene.export()
    for p in prefabs:
        merge_prefab(ui, p)
    entries["ui.json"] = json.dumps(ui, ensure_ascii=False, separators=(",", ":")).encode()
    entries.update(scene.entries)
    if not ui_only:
        entries.update(scene.fonts())
        cut_fonts(entries, scen, ui)
    tmp = any(c["type"] == "TextMeshProUGUI" for n in ui["nodes"].values() for c in n["comps"])
    entries.update(cjk_fonts(scen, ui))
    entries.update(legacy_font(ui, None if tmp else scen))
    entries.update(tmp_noto_fonts(scen, ui))

    if ui_only:
        game = json.loads(entries["game.json"])
    else:
        game = {
            "engine": "utage",
            "title": title or game_dir.name.strip(),
            "width": 1920,
            "height": 1080,
            "project": root.parts[-2],
            "patches": [p.name for p in patches],
        }
        if not color_space(data_dir):
            game["linear"] = False
    game["languages"] = languages(scen)
    entries["game.json"] = json.dumps(game, ensure_ascii=False).encode()
    count, size = write_pak(entries, out / "game.pak")
    print(f"{out / 'game.pak'}: {count} entries, {size / 1048576:.1f} MiB{' (ui only)' if ui_only else ''}")


if __name__ == "__main__":
    main()
