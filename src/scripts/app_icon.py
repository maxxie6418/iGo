"""Regenerate the Windows icon from the same V2 SVG as the launcher, or verify an EXE.

python src/scripts/app_icon.py generate            # optional: Edge, Playwright, Pillow
python src/scripts/app_icon.py verify iGo.exe   # Windows, Python standard library only
"""
import argparse
import ctypes
import io
from pathlib import Path
import struct

DESKTOP = Path(__file__).resolve().parents[1] / "desktop"
ASSETS = DESKTOP / "assets"
SIZES = (16, 20, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 96, 128, 256)
GROUP_ID = 101


def generate():
    from PIL import Image
    from playwright.sync_api import sync_playwright

    svg = (DESKTOP / "ui/icons/planet.svg").read_text(encoding="utf-8")
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="msedge")
        page = browser.new_page(viewport={"width": 2048, "height": 2048})
        page.set_content('<style>body{margin:0}svg{width:100%;height:100%;display:block}</style>' + svg)
        source = Image.open(io.BytesIO(page.screenshot(omit_background=True))).convert("RGBA")
        browser.close()

    ASSETS.mkdir(exist_ok=True)
    source.resize((1024, 1024), Image.Resampling.LANCZOS).save(ASSETS / "iGo.png", optimize=True)
    # One lossless frame per DPI step. Resize from the oversized artwork every
    # time, never from a smaller frame or an opaque desktop screenshot.
    table = bytearray(struct.pack("<HHH", 0, 1, len(SIZES)))
    data = bytearray()
    for size in SIZES:
        frame = source.resize((size, size), Image.Resampling.LANCZOS)
        stream = io.BytesIO()
        frame.save(stream, format="PNG", optimize=True)
        length = stream.tell()
        offset = 6 + 16 * len(SIZES) + len(data)
        table.extend(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, length, offset))
        data.extend(stream.getvalue())
    (ASSETS / "iGo.ico").write_bytes(table + data)


def verify(exe):
    # Load resources as data only. Do not launch the program or touch the
    # current instance, shell cache or user configuration.
    ptr, uint, wchar = ctypes.c_void_p, ctypes.c_uint, ctypes.c_wchar_p
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    user = ctypes.WinDLL("user32", use_last_error=True)

    def function(lib, name, result, *args):
        fn = getattr(lib, name)
        fn.argtypes, fn.restype = args, result
        return fn

    load = function(kernel, "LoadLibraryExW", ptr, wchar, ptr, uint)
    release = function(kernel, "FreeLibrary", ctypes.c_int, ptr)
    find = function(kernel, "FindResourceW", ptr, ptr, ptr, ptr)
    length = function(kernel, "SizeofResource", uint, ptr, ptr)
    read = function(kernel, "LoadResource", ptr, ptr, ptr)
    lock = function(kernel, "LockResource", ptr, ptr)
    icon = function(user, "LoadImageW", ptr, ptr, ptr, uint, ctypes.c_int, ctypes.c_int, uint)
    destroy = function(user, "DestroyIcon", ctypes.c_int, ptr)
    module = load(str(exe.resolve(strict=True)), None, 0x22)
    if not module:
        raise ctypes.WinError(ctypes.get_last_error())

    def resource(key, kind):
        entry = find(module, key, kind)
        address = entry and lock(read(module, entry))
        if not address:
            raise ValueError(f"Missing resource {kind}/{key}")
        return ctypes.string_at(address, length(module, entry))

    try:
        ico = (ASSETS / "iGo.ico").read_bytes()
        group = resource(GROUP_ID, 14)  # RT_GROUP_ICON
        if group[:6] != struct.pack("<HHH", 0, 1, len(SIZES)):
            raise ValueError("Unexpected icon group")
        for i, size in enumerate(SIZES):
            start = 6 + 16 * i
            count, offset = struct.unpack_from("<II", ico, start + 8)
            frame = ico[offset:offset + count]
            if struct.unpack_from(">IIBB", frame, 16) != (size, size, 8, 6):
                raise ValueError(f"Expected RGBA PNG at {size}px")
            entry = group[6 + 14 * i:6 + 14 * (i + 1)]
            key = struct.unpack_from("<H", entry, 12)[0]
            if entry[:12] != ico[start:start + 12] or resource(key, 3) != frame:
                raise ValueError(f"Embedded icon differs at {size}px")
            handle = icon(module, GROUP_ID, 1, size, size, 0)
            if not handle or not destroy(handle):
                raise ctypes.WinError(ctypes.get_last_error())
        print(f"RT_GROUP_ICON {GROUP_ID}, verified {len(SIZES)} RGBA frames and LoadImageW: {SIZES}")
    finally:
        release(module)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    commands.add_parser("generate")
    commands.add_parser("verify").add_argument("exe", type=Path)
    options = cli.parse_args()
    if options.command == "generate":
        generate()
    else:
        verify(options.exe)
