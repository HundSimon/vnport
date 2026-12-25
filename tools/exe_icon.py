# SPDX-License-Identifier: GPL-3.0-or-later
"""Pull the largest icon image out of a Windows executable.

    python tools/exe_icon.py Game.exe icon.png

Walks the PE resource tree for RT_ICON entries and writes the biggest
one. Modern icons store PNG data as is; older ones are bare DIBs, which
are wrapped in a one-image .ico so an image tool can read them.
"""
import io
import struct
import sys

RT_ICON = 3


def sections(pe):
    (lfanew,) = struct.unpack_from("<I", pe, 0x3C)
    if pe[lfanew:lfanew + 4] != b"PE\0\0":
        raise ValueError("not a PE file")
    nsec, = struct.unpack_from("<H", pe, lfanew + 6)
    optsize, = struct.unpack_from("<H", pe, lfanew + 20)
    opt = lfanew + 24
    magic, = struct.unpack_from("<H", pe, opt)
    dirs = opt + (96 if magic == 0x10B else 112)
    rsrc_rva, _ = struct.unpack_from("<II", pe, dirs + 2 * 8)
    secs = []
    for i in range(nsec):
        s = opt + optsize + i * 40
        vsize, va, rawsize, rawptr = struct.unpack_from("<IIII", pe, s + 8)
        secs.append((va, max(vsize, rawsize), rawptr))
    return rsrc_rva, secs


def rva_to_off(rva, secs):
    for va, size, raw in secs:
        if va <= rva < va + size:
            return rva - va + raw
    raise ValueError(f"rva {rva:#x} outside sections")


def entries(pe, base, off):
    named, ids = struct.unpack_from("<HH", pe, off + 12)
    for i in range(named + ids):
        name, target = struct.unpack_from("<II", pe, off + 16 + i * 8)
        yield name, target


def icons(pe):
    rsrc_rva, secs = sections(pe)
    base = rva_to_off(rsrc_rva, secs)
    for typ, t in entries(pe, base, base):
        if typ != RT_ICON or not t & 0x80000000:
            continue
        for _, n in entries(pe, base, base + (t & 0x7FFFFFFF)):
            for _, l in entries(pe, base, base + (n & 0x7FFFFFFF)):
                rva, size = struct.unpack_from("<II", pe, base + l)
                o = rva_to_off(rva, secs)
                yield pe[o:o + size]


def size_of(data):
    if data[:8] == b"\x89PNG\r\n\x1a\n":
        w, h = struct.unpack_from(">II", data, 16)
        return w * h
    w, h = struct.unpack_from("<ii", data, 4)
    return w * abs(h) // 2


def largest_icon(pe):
    """The biggest icon image in a PE file, as PNG or one-image .ico bytes."""
    found = list(icons(pe))
    if not found:
        return None
    best = max(found, key=size_of)
    if best[:8] != b"\x89PNG\r\n\x1a\n":
        # Bare DIB: wrap it as a one-image .ico.
        w, h = struct.unpack_from("<ii", best, 4)
        bpp, = struct.unpack_from("<H", best, 14)
        hdr = struct.pack("<HHH", 0, 1, 1)
        hdr += struct.pack("<BBBBHHII", w % 256, (abs(h) // 2) % 256, 0, 0, 1, bpp, len(best), 22)
        best = hdr + best
    return best


def write_icon(game_dir, out):
    """Save the game exe's largest icon as <out>/icon.png."""
    from PIL import Image

    for exe in sorted(game_dir.glob("*.exe")):
        if exe.name.startswith("UnityCrashHandler"):
            continue
        data = largest_icon(exe.read_bytes())
        if data:
            Image.open(io.BytesIO(data)).convert("RGBA").save(out / "icon.png")
            print(f"{out / 'icon.png'}: from {exe.name}")
            return


def main():
    src, dst = sys.argv[1], sys.argv[2]
    best = largest_icon(open(src, "rb").read())
    if best is None:
        sys.exit(f"{src}: no icons")
    if best[:8] != b"\x89PNG\r\n\x1a\n":
        dst = dst.rsplit(".", 1)[0] + ".ico"
    open(dst, "wb").write(best)
    print(dst)


if __name__ == "__main__":
    main()
