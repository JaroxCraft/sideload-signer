import io
import plistlib
import struct
import zipfile
import zlib

from sideload_signer.ipa.icon import PNG_SIGNATURE, decode_cgbi, extract_icon, icon_names, peek_ipa


def chunk(kind: bytes, payload: bytes) -> bytes:
    return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload))


def png(width: int, height: int, cgbi: bool, pixels: list[tuple[int, int, int, int]]) -> bytes:
    """RGBA test image; as CgBI it is stored BGRA, filtered with "Sub" and raw-deflated."""
    rows = b""
    for y in range(height):
        line = bytearray()
        for x in range(width):
            r, g, b, a = pixels[y * width + x]
            line += bytes((b, g, r, a) if cgbi else (r, g, b, a))
        if cgbi:  # filter type 1 (Sub) to exercise the unfilter step
            sub = bytearray(line)
            for i in range(4, len(line)):
                sub[i] = (line[i] - line[i - 4]) & 0xFF
            rows += b"\x01" + bytes(sub)
        else:
            rows += b"\x00" + bytes(line)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    if cgbi:
        compressor = zlib.compressobj(9, zlib.DEFLATED, -15)
        data = compressor.compress(rows) + compressor.flush()
        head = chunk(b"CgBI", b"\x50\x00\x20\x02")
    else:
        data, head = zlib.compress(rows), b""
    return PNG_SIGNATURE + head + chunk(b"IHDR", ihdr) + chunk(b"IDAT", data) + chunk(b"IEND", b"")


def decoded_pixels(data: bytes, width: int, height: int) -> list[tuple[int, ...]]:
    pos, idat = 8, b""
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos : pos + 8])
        if kind == b"IDAT":
            idat += data[pos + 8 : pos + 8 + length]
        pos += 12 + length
    raw = zlib.decompress(idat)
    out = []
    stride = width * 4 + 1
    for y in range(height):
        line = raw[y * stride + 1 : (y + 1) * stride]
        out += [tuple(line[i : i + 4]) for i in range(0, len(line), 4)]
    return out


PIXELS = [(255, 0, 0, 255), (0, 255, 0, 255), (0, 0, 255, 255), (10, 20, 30, 255)]


def test_decode_cgbi_restores_rgba():
    decoded = decode_cgbi(png(2, 2, True, PIXELS))
    assert decoded is not None and decoded.startswith(PNG_SIGNATURE)
    assert decoded_pixels(decoded, 2, 2) == PIXELS


def test_normal_png_is_not_cgbi():
    assert decode_cgbi(png(2, 2, False, PIXELS)) is None
    assert decode_cgbi(b"not a png") is None


def test_icon_names_from_info_plist():
    info = {
        "CFBundleIcons": {
            "CFBundlePrimaryIcon": {"CFBundleIconFiles": ["AppIcon60x60"], "CFBundleIconName": "AppIcon"}
        },
        "CFBundleIconFile": "Icon.png",
    }
    assert icon_names(info) == ["AppIcon60x60", "AppIcon", "Icon"]


def test_extract_icon_picks_largest_and_converts(tmp_path):
    app = tmp_path / "Demo.app"
    app.mkdir()
    (app / "Info.plist").write_bytes(
        plistlib.dumps({"CFBundleIcons": {"CFBundlePrimaryIcon": {"CFBundleIconFiles": ["AppIcon60x60"]}}})
    )
    (app / "AppIcon60x60@2x.png").write_bytes(png(2, 2, True, PIXELS))
    (app / "AppIcon60x60.png").write_bytes(png(1, 1, True, PIXELS[:1]))
    (app / "Other.png").write_bytes(png(4, 4, False, PIXELS * 4))
    target = tmp_path / "icon.png"
    assert extract_icon(app, target)
    assert decoded_pixels(target.read_bytes(), 2, 2) == PIXELS


def test_extract_icon_without_icons(tmp_path):
    app = tmp_path / "Demo.app"
    app.mkdir()
    (app / "Info.plist").write_bytes(plistlib.dumps({}))
    assert not extract_icon(app, tmp_path / "icon.png")


def test_peek_reads_plist_and_icon_from_zip(tmp_path):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr(
            "Payload/Demo.app/Info.plist", plistlib.dumps({"CFBundleDisplayName": "Demo", "CFBundleIconFile": "Icon"})
        )
        z.writestr("Payload/Demo.app/Icon@2x.png", png(2, 2, True, PIXELS))
        z.writestr("Payload/Demo.app/PlugIns/X.appex/Icon@3x.png", png(4, 4, False, PIXELS * 4))
    ipa = tmp_path / "a.ipa"
    ipa.write_bytes(buf.getvalue())
    info, written = peek_ipa(ipa, tmp_path / "icon.png")
    assert info["CFBundleDisplayName"] == "Demo" and written
    assert decoded_pixels((tmp_path / "icon.png").read_bytes(), 2, 2) == PIXELS


def test_peek_tolerates_garbage(tmp_path):
    bad = tmp_path / "bad.ipa"
    bad.write_bytes(b"nope")
    assert peek_ipa(bad, tmp_path / "icon.png") == ({}, False)
