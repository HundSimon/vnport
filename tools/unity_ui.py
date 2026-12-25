# SPDX-License-Identifier: GPL-3.0-or-later
"""Export the UI scene of a Unity game (level0) as data for the player.

Used by utage_pack.py and unistage_pack.py. Needs UnityPy and TypeTreeGeneratorAPI: the main data
files of a built game carry no type trees, so the layouts of script
components are generated from the game's Managed/*.dll.

Output entries:
  ui.json            {"root": [scene root ids], "prefabs": [prefab root ids],
                      "nodes": {id: node}, "sprites": {key: border}, "assets": {name: fields}}
                     Node ids are the level0 path id, or "<file>:<path id>" for prefabs.
                     node = {"name", "active", "rect": {...}, "children": [ids],
                             "comps": [{"type": class name, ...fields}]}
                     A reference to another scene object becomes {"node": id}
                     (a GameObject) or {"comp": id} (a component); a sprite
                     {"sprite": key}, a texture {"image": key}, an audio clip
                     {"clip": key}, a TMP font {"font": name}, anything else
                     {"asset": "<class>:<name>"} (script assets also go in "assets").
  ui/<key>.png       sprites, cropped from their atlases; border and trim in ui.json
  ui/<key>.ogg       audio clips referenced by the scene
  fonts/<name>.ttf   font files embedded in the game (TMP atlases are skipped)
  loc/<name>.tsv     the UI string tables (Key, then one column per language)
"""

import io
import os
import struct
import subprocess
from pathlib import Path

import UnityPy
from UnityPy.helpers.TypeTreeGenerator import TypeTreeGenerator

# Fields that only matter to the Unity editor or to input navigation.
SKIP = {
    "m_GameObject", "m_Enabled", "m_Script", "m_Name", "m_EditorClassIdentifier",
    "m_Navigation", "m_Material", "m_RaycastPadding",
    "m_OnCullStateChanged", "m_sharedMaterial", "m_fontSharedMaterials",
    "m_fontMaterial", "m_fontMaterials", "m_Maskable", "m_fontColorGradientPreset",
    "m_spriteAsset", "m_StyleSheet", "m_TextStyleHashCode", "m_EditorClassIdentifier",
    "m_renderer", "m_maskType", "m_hasFontAssetChanged", "m_baseMaterial",
    "m_maskOffset", "m_isUsingLegacyAnimationComponent", "m_isVolumetricText",
    "m_VertexBufferAutoSizeReduction", "m_IsTextObjectScaleStatic",
    "m_ActiveFontFeatures", "m_isInputParsingRequired", "m_inputSource",
}


def png(im):
    buf = io.BytesIO()
    im.save(buf, "PNG", compress_level=6)
    return buf.getvalue()


def ogg(wav):
    return subprocess.run(
        ["ffmpeg", "-v", "error", "-i", "pipe:0", "-c:a", "libvorbis", "-q:a", "3", "-f", "ogg", "pipe:1"],
        input=wav, capture_output=True, check=True,
    ).stdout


class Scene:
    def __init__(self, data_dir, unity_version, backend=None):
        """`backend` is the type tree generator's; its own choice cannot read every game."""
        data_dir = Path(data_dir)
        gen = TypeTreeGenerator(unity_version, *([backend] if backend else []))
        gen.load_local_game(str(data_dir.parent))
        files = [p for p in data_dir.iterdir()
                 if p.is_file() and p.suffix not in (".json", ".info", ".config")]
        files += list((data_dir / "Resources").iterdir())
        self.env = UnityPy.load(*map(str, files))
        self.env.typetree_generator = gen
        self.index()

    @classmethod
    def bundle(cls, env):
        """A scene made of the prefab in an asset bundle, which brings its own type trees."""
        self = cls.__new__(cls)
        self.env = env
        self.index()
        return self

    def index(self):
        self.objs = {}
        for o in self.env.objects:
            self.objs[(os.path.basename(o.assets_file.name).lower(), o.path_id)] = o
        self.scripts = {}
        for (f, pid), o in self.objs.items():
            if o.type.name == "MonoScript":
                self.scripts[(f, pid)] = o.read().m_ClassName
        self.entries = {}
        self.sprites = {}

    def resolve(self, owner, fid, pid):
        if pid == 0:
            return None
        f = owner.assets_file
        if not 0 <= fid <= len(f.externals):
            return None
        name = os.path.basename(f.name) if fid == 0 else os.path.basename(f.externals[fid - 1].path)
        return self.objs.get((name.lower(), pid))

    def oid(self, o):
        f = os.path.basename(o.assets_file.name)
        return str(o.path_id) if f == "level0" else f"{f.lower()}:{o.path_id}"

    def ref(self, owner, ptr):
        o = self.resolve(owner, ptr["m_FileID"], ptr["m_PathID"])
        if o is None:
            return None
        t = o.type.name
        if t == "GameObject":
            self.queue.append(o)
            return {"node": self.oid(o)}
        if t == "Sprite":
            return {"sprite": self.sprite(o)}
        if t == "AudioClip":
            return {"clip": self.clip(o)}
        if t == "Texture2D":
            key = f"{o.peek_name()}#{o.path_id}".lower()
            if f"ui/{key}.png" not in self.entries:
                self.entries[f"ui/{key}.png"] = png(o.read().image)
            return {"image": key}
        try:
            name = o.peek_name() or ""
        except Exception:
            name = ""
        if (os.path.basename(o.assets_file.name) == "level0" or t in ("RectTransform", "Transform")
                or (t == "MonoBehaviour" and not name)):
            return {"comp": self.oid(o)}
        if t == "MonoBehaviour" and name.endswith(" SDF"):
            face = self.font_face(o)
            # The game swaps TextMeshPro's fallback lists by language, so the player
            # only needs to know which characters the Japanese and Thai assets
            # draw themselves, and their scale.
            if face and (face[3] != 1 or "NotoSansJP" in name) and name not in self.tmp_fonts:
                chars = sorted(c["m_Unicode"] for c in o.read_typetree()["m_CharacterTable"])
                self.tmp_fonts[name] = {"scale": face[3], "chars": "".join(map(chr, chars))}
            return {"font": name, "face": face} if face else {"font": name}
        if t == "Material":
            return self.material(o, name)
        if t == "MonoBehaviour" and name and name not in self.assets and not name.endswith((".scenarios", ".chapter")):
            self.assets[name] = None
            try:
                self.assets[name] = self.clean(o, o.read_typetree())
            except Exception:
                pass
        return {"asset": f"{t}:{name}"}

    def sprite(self, o):
        key = f"{o.peek_name()}#{o.path_id}".lower()
        if key not in self.sprites:
            s = o.read()
            self.entries[f"ui/{key}.png"] = png(s.image)
            b = s.m_Border
            self.sprites[key] = {"border": [b.x, b.y, b.z, b.w], "ppu": s.m_PixelsToUnits}
            # Tight sprites keep only their opaque part; record where it sits
            # in the full sprite rect (x from the left, y from the top).
            try:
                r, tr, off = s.m_Rect, s.m_RD.textureRect, s.m_RD.textureRectOffset
                if abs(tr.width - r.width) > 0.5 or abs(tr.height - r.height) > 0.5:
                    self.sprites[key]["trim"] = [off.x, r.height - off.y - tr.height, tr.width, tr.height, r.width, r.height]
            except AttributeError:
                pass
        return key

    def clip(self, o):
        key = f"{o.peek_name()}#{o.path_id}".lower()
        if f"ui/{key}.ogg" not in self.entries:
            for _, wav in o.read().samples.items():
                self.entries[f"ui/{key}.ogg"] = ogg(wav)
                break
        return key

    def clean(self, owner, v):
        if isinstance(v, dict):
            if set(v) == {"m_FileID", "m_PathID"}:
                return self.ref(owner, v)
            return {k: self.clean(owner, x) for k, x in v.items() if k not in SKIP}
        if isinstance(v, list):
            return [self.clean(owner, x) for x in v]
        if isinstance(v, float):
            return round(v, 4)
        return v

    def script(self, o):
        """The class name of a script component."""
        fid, pid = struct.unpack_from("<iq", o.get_raw_data(), 16)
        s = self.resolve(o, fid, pid)
        at = getattr(o.serialized_type, "script_type_index", -1)
        if s is None and 0 <= at < len(o.assets_file.script_types or []):
            t = o.assets_file.script_types[at]
            s = self.resolve(o, t.local_serialized_file_index, t.local_identifier_in_file)
        return self.scripts.get((os.path.basename(s.assets_file.name).lower(), s.path_id), "?") if s else "?"

    def component(self, o):
        t = o.type.name
        if t == "MonoBehaviour":
            name = self.script(o)
            try:
                d = o.read_typetree()
            except Exception:
                return {"type": name, "id": self.oid(o), "unreadable": True}
            out = {"type": name, "id": self.oid(o), "enabled": d.get("m_Enabled", 1)}
            fields = self.clean(o, d)
            # A script's own field may be called "type" too; the class name wins.
            if "type" in fields:
                fields["type_"] = fields["type"]
            out = {**fields, **out}
            if "m_fontAsset" in d and "m_sharedMaterial" in d:
                out["material"] = self.ref(o, d["m_sharedMaterial"])
            if "m_FontData" in d and (ol := self.text_outline(o, d.get("m_Material"))):
                out["outline"] = ol
            return out
        if t in ("RectTransform", "Transform", "CanvasRenderer"):
            return None
        d = o.read_typetree()
        out = {**self.clean(o, d), "type": t, "id": self.oid(o)}
        if t == "Animator":
            out.update(self.frames(o))
        return out

    def frames(self, animator):
        """The sprites a frame-by-frame clip shows, in order, with its length in seconds."""
        try:
            clip = next(o for o in animator.assets_file.objects.values() if o.type.name == "AnimationClip")
            d = clip.read_typetree()
            keys = []
            for ptr in d["m_ClipBindingConstant"]["pptrCurveMapping"]:
                o = self.resolve(clip, ptr["m_FileID"], ptr["m_PathID"])
                if o is None or o.type.name != "Sprite":
                    return {}
                keys.append(self.sprite(o))
            if not keys:
                return {}
            m = d["m_MuscleClip"]
            return {"frames": keys, "length": round(m["m_StopTime"] - m["m_StartTime"], 4), "loop": bool(m["m_LoopTime"])}
        except (StopIteration, KeyError):
            return {}

    def material(self, mo, name):
        """A TMP material's outline settings, or none."""
        try:
            m = mo.read_typetree()
            fl = dict(m["m_SavedProperties"]["m_Floats"])
            co = dict(m["m_SavedProperties"]["m_Colors"])
        except Exception:
            return {"asset": f"Material:{name}"}
        out = {"asset": f"Material:{name}"}
        if fl.get("_OutlineWidth", 0.0) > 0.0:
            c = co.get("_OutlineColor", {"r": 0, "g": 0, "b": 0, "a": 1})
            out["outline"] = {
                "width": round(fl["_OutlineWidth"], 4), "dilate": round(fl.get("_FaceDilate", 0.0), 4),
                "ratio": round(fl.get("_ScaleRatioA", 1.0), 4), "grad": round(fl.get("_GradientScale", 4.0), 4),
                "color": {k: round(v, 4) for k, v in c.items()},
            }
        return out

    def text_outline(self, o, ref):
        """Colour and reach of Utage's outline material on a plain uGUI text, or none."""
        mo = self.resolve(o, ref["m_FileID"], ref["m_PathID"]) if ref and ref["m_PathID"] else None
        if mo is None or mo.type.name != "Material":
            return None
        props = mo.read_typetree()["m_SavedProperties"]
        fl, co = dict(props["m_Floats"]), dict(props["m_Colors"])
        if "_OutLineColor" not in co or "_DistanceX" not in fl:
            return None
        return {"by": fl["_DistanceX"], "color": {k: round(v, 4) for k, v in co["_OutLineColor"].items()}}

    def font_face(self, fo):
        """Ascent and line height per unit of font size, the point size, and the scale TextMeshPro
        draws this font at (1.5 for the Thai one)."""
        try:
            fi = fo.read_typetree()["m_FaceInfo"]
            pt = fi["m_PointSize"]
            return [round(fi["m_AscentLine"] / pt, 4), round(fi["m_LineHeight"] / pt, 4), pt, fi.get("m_Scale") or 1.0]
        except Exception:
            return None

    def node(self, o):
        d = o.read_typetree()
        comps, rect, children, parent, tf = [], None, [], None, None
        for c in d["m_Component"]:
            co = self.resolve(o, c["component"]["m_FileID"], c["component"]["m_PathID"])
            if co is None:
                continue
            if co.type.name in ("RectTransform", "Transform"):
                t = co.read_typetree()
                for ch in t["m_Children"]:
                    cto = self.resolve(co, ch["m_FileID"], ch["m_PathID"])
                    if cto is not None:
                        g = cto.read_typetree()["m_GameObject"]
                        go = self.resolve(cto, g["m_FileID"], g["m_PathID"])
                        if go is not None:
                            children.append(self.oid(go))
                            self.queue.append(go)
                parent = t["m_Father"]["m_PathID"]
                tf = self.oid(co)
                r = lambda k: [round(x, 3) for x in t[k].values()] if k in t else None
                rect = {"pos": r("m_LocalPosition"), "scale": r("m_LocalScale"), "rot": r("m_LocalRotation")}
                if co.type.name == "RectTransform":
                    rect.update(amin=r("m_AnchorMin"), amax=r("m_AnchorMax"), apos=r("m_AnchoredPosition"),
                                size=r("m_SizeDelta"), pivot=r("m_Pivot"))
                continue
            comp = self.component(co)
            if comp:
                comps.append(comp)
        n = {"name": d["m_Name"], "active": d["m_IsActive"], "rect": rect, "children": children, "comps": comps, "tf": tf}
        return n, parent == 0

    def export(self, only=None):
        """All of the scene, or only the given prefabs' root objects and what belongs to them."""
        nodes, roots, prefabs = {}, [], []
        files = {os.path.basename(o.assets_file.name) for o in self.env.objects}
        self.queue = only or [o for o in self.env.objects if o.type.name == "GameObject"
                              and ("level0" not in files or os.path.basename(o.assets_file.name) == "level0")]
        self.assets = {}
        self.tmp_fonts = {}
        while self.queue:
            o = self.queue.pop()
            i = self.oid(o)
            if i in nodes:
                continue
            nodes[i] = None
            n, top = self.node(o)
            nodes[i] = n
            if top:
                (roots if os.path.basename(o.assets_file.name) == "level0" else prefabs).append(i)
        return {"root": roots, "prefabs": prefabs, "nodes": nodes, "sprites": self.sprites,
                "assets": self.assets, "tmp_fonts": self.tmp_fonts}

    def fonts(self):
        """Embedded font files, plus the UI's string tables (TSV text assets)."""
        out = {}
        for o in self.env.objects:
            if o.type.name == "TextAsset":
                t = o.read()
                data = t.m_Script.encode("utf-8", "surrogateescape") if isinstance(t.m_Script, str) else bytes(t.m_Script)
                if data.lstrip(b"\xef\xbb\xbf").startswith(b"Key\t"):
                    out[f"loc/{t.m_Name.lower()}.tsv"] = data
        for o in self.env.objects:
            if o.type.name == "Font":
                f = o.read()
                data = bytes(f.m_FontData) if f.m_FontData else b""
                if len(data) > 1024:
                    out[f"fonts/{f.m_Name.lower()}.ttf"] = data
        return out
