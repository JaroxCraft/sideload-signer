"""Finding the app icon in an unpacked app and turning it into a normal PNG.

Xcode runs ``pngcrush -iphone`` on bundled PNGs. The result ("CgBI" PNG) has an extra chunk, raw
deflate data without zlib header, BGRA byte order and premultiplied alpha, which browsers cannot show.
:func:`decode_cgbi` converts it back. Icons that only live in ``Assets.car`` are not supported.
"""

from __future__ import annotations

import logging
import plistlib
import re
import struct
import zipfile
import zlib
from pathlib import Path

from .reader import read_plist

log = logging.getLogger(__name__)
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def icon_names(info: dict) -> list[str]:
    """Icon file name prefixes from Info.plist, in Apple's order of preference."""
    names: list[str] = []
    for key in ("CFBundleIcons", "CFBundleIcons~ipad"):
        primary = (info.get(key) or {}).get("CFBundlePrimaryIcon") or {}
        if isinstance(primary, dict):
            names += [n for n in primary.get("CFBundleIconFiles") or [] if isinstance(n, str)]
            if isinstance(primary.get("CFBundleIconName"), str):
                names.append(primary["CFBundleIconName"])
    names += [n for n in info.get("CFBundleIconFiles") or [] if isinstance(n, str)]
    if isinstance(info.get("CFBundleIconFile"), str):
        names.append(info["CFBundleIconFile"])
    unique: list[str] = []
    for name in names:
        name = name.removesuffix(".png")
        if name and name not in unique:
            unique.append(name)
    return unique


def _png_size(data: bytes) -> int:
    if not data.startswith(PNG_SIGNATURE):
        return 0
    # IHDR follows the signature, or a CgBI chunk and then IHDR.
    pos = 8
    for _ in range(2):
        length, kind = struct.unpack(">I4s", data[pos : pos + 8])
        if kind == b"IHDR":
            width, height = struct.unpack(">II", data[pos + 8 : pos + 16])
            return width * height
        pos += 12 + length
    return 0


def _best_icon(info: dict, candidates: dict[str, bytes]) -> str | None:
    """Pick the largest candidate PNG (name -> first bytes) matching the declared icon names."""
    prefixes = icon_names(info) or ["AppIcon", "Icon"]
    best: tuple[int, str] | None = None
    for name, head in candidates.items():
        if not name.endswith(".png") or not any(name.startswith(prefix) for prefix in prefixes):
            continue
        size = _png_size(head)
        if best is None or size > best[0]:
            best = (size, name)
    return best[1] if best else None


def find_icon(app_path: Path) -> Path | None:
    """The largest PNG in the app folder whose name starts with one of the declared icon names."""
    try:
        info = read_plist(app_path / "Info.plist")
    except (OSError, ValueError):
        return None
    candidates = {path.name: path.read_bytes()[:64] for path in app_path.glob("*.png")}
    name = _best_icon(info, candidates)
    return app_path / name if name else None


def _chunks(data: bytes) -> list[tuple[bytes, bytes]]:
    pos, out = 8, []
    while pos + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[pos : pos + 8])
        out.append((kind, data[pos + 8 : pos + 8 + length]))
        pos += 12 + length
        if kind == b"IEND":
            break
    return out


def _chunk(kind: bytes, payload: bytes) -> bytes:
    return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload))


def _unfilter(raw: bytes, width: int, height: int, bpp: int) -> list[bytearray]:
    stride = width * bpp
    rows: list[bytearray] = []
    prev = bytearray(stride)
    pos = 0
    for _ in range(height):
        kind = raw[pos]
        line = bytearray(raw[pos + 1 : pos + 1 + stride])
        pos += 1 + stride
        for i in range(stride):
            left = line[i - bpp] if i >= bpp else 0
            up = prev[i]
            if kind == 1:
                line[i] = (line[i] + left) & 0xFF
            elif kind == 2:
                line[i] = (line[i] + up) & 0xFF
            elif kind == 3:
                line[i] = (line[i] + ((left + up) >> 1)) & 0xFF
            elif kind == 4:
                upleft = prev[i - bpp] if i >= bpp else 0
                p = left + up - upleft
                pa, pb, pc = abs(p - left), abs(p - up), abs(p - upleft)
                pred = left if pa <= pb and pa <= pc else up if pb <= pc else upleft
                line[i] = (line[i] + pred) & 0xFF
        rows.append(line)
        prev = line
    return rows


def decode_cgbi(data: bytes) -> bytes | None:
    """Convert an Apple CgBI PNG to a standard PNG. Returns ``None`` if ``data`` is not CgBI."""
    if not data.startswith(PNG_SIGNATURE):
        return None
    chunks = _chunks(data)
    if not chunks or chunks[0][0] != b"CgBI":
        return None
    ihdr = next((payload for kind, payload in chunks if kind == b"IHDR"), None)
    if ihdr is None:
        return None
    width, height, depth, color = struct.unpack(">IIBB", ihdr[:10])
    if depth != 8 or color not in (2, 6):
        return None
    bpp = 4 if color == 6 else 3
    try:
        raw = zlib.decompress(b"".join(p for k, p in chunks if k == b"IDAT"), -15)
    except zlib.error:
        return None
    rows = _unfilter(raw, width, height, bpp)
    out = bytearray()
    for line in rows:
        out.append(0)  # filter type "none"
        for i in range(0, len(line), bpp):
            b, g, r = line[i], line[i + 1], line[i + 2]
            if bpp == 4:
                a = line[i + 3]
                if 0 < a < 255:  # undo premultiplied alpha
                    r, g, b = (min(255, c * 255 // a) for c in (r, g, b))
                out += bytes((r, g, b, a))
            else:
                out += bytes((r, g, b))
    png = PNG_SIGNATURE + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", zlib.compress(bytes(out), 9))
    return png + _chunk(b"IEND", b"")


def _write_icon(data: bytes, target: Path, label: str) -> bool:
    try:
        data = decode_cgbi(data) or data
    except Exception as exc:  # a broken icon must never break a job
        log.warning("Could not decode icon %s: %s", label, exc)
        return False
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(data)
    return True


def peek_ipa(ipa: Path, icon_target: Path) -> tuple[dict, bool]:
    """Read the app's Info.plist and icon straight from the ZIP, before unpacking everything.

    Returns ``(info, icon_written)``. Lets the UI show name, version and icon seconds after the
    upload. Any problem simply returns ``({}, False)``; the full inspection follows anyway.
    """
    try:
        with zipfile.ZipFile(ipa) as archive:
            names = archive.namelist()
            plist_name = next((n for n in names if re.fullmatch(r"(?:Payload/)?[^/]+\.app/Info\.plist", n)), None)
            if plist_name is None:
                return {}, False
            info = plistlib.loads(archive.read(plist_name))
            if not isinstance(info, dict):
                return {}, False
            app = plist_name[: -len("Info.plist")]
            candidates = {}
            for name in names:
                rest = name[len(app) :]
                if name.startswith(app) and "/" not in rest and rest.endswith(".png"):
                    with archive.open(name) as fh:
                        candidates[rest] = fh.read(64)
            best = _best_icon(info, candidates)
            written = _write_icon(archive.read(app + best), icon_target, best) if best else False
            return info, written
    except Exception as exc:  # zipfile and plistlib raise many types; the full inspection reports real errors
        log.debug("Quick look at %s failed: %s", ipa.name, exc)
        return {}, False


def extract_icon(app_path: Path, target: Path) -> bool:
    """Write the app's icon as a standard PNG to ``target``. Returns whether an icon was found."""
    source = find_icon(app_path)
    if source is None:
        return False
    return _write_icon(source.read_bytes(), target, source.name)
