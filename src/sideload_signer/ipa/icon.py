"""Finding the app's icon and making it viewable in a web browser.

When an app is built, Apple's tools repack its pictures into "CgBI", Apple's iPhone-only variant of
PNG, which only iPhones can show: the colours are stored in a different order, see-through pixels are stored
pre-darkened, and the compressed data lacks its usual header. :func:`decode_cgbi` turns such a picture
back into an ordinary PNG. Icons that only exist inside ``Assets.car`` (Apple's packed picture
catalogue) are not supported.

A PNG file is a signature followed by "chunks": small labelled blocks such as the picture size
(IHDR), the compressed pixels (IDAT) and the end marker (IEND).
"""

from __future__ import annotations

import logging
import plistlib
import re
import zipfile
import zlib
from pathlib import Path
from typing import Any

from .reader import read_plist
from .records import FOUR_LETTERS, record

log = logging.getLogger(__name__)
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
# The fixed-size records we read and write. PNG stores numbers largest byte first; sizes are in bytes.
CHUNK_START = record(largest_byte_first=True, data_length=4, kind=FOUR_LETTERS)
PICTURE_SIZE = record(largest_byte_first=True, width=4, height=4)  # the start of the IHDR chunk
PICTURE_HEADER = record(  # the start of the IHDR chunk; more fields follow
    largest_byte_first=True, width=4, height=4, bits_per_colour=1, colour_type=1
)
NUMBER = record(largest_byte_first=True, number=4)
PNG_CHUNK_HEADER_SIZE = CHUNK_START.size
PNG_CHUNK_OVERHEAD = 12  # the chunk start, plus a 4-byte checksum after the chunk's data
PNG_HEAD_BYTES = 64  # enough of a PNG to read its size
DEFAULT_ICON_NAMES = ["AppIcon", "Icon"]
MAX_COMPRESSION = 9  # zlib's highest compression level
# The app's settings file (Info.plist), at its fixed place inside the IPA: Payload/<name>.app/Info.plist
# (some IPAs leave out the Payload folder, so it is optional here).
MAIN_INFO_PLIST = re.compile(r"(?:Payload/)?[^/]+\.app/Info\.plist")

# PNG colour types, and the "filters" that store each row of pixels as differences from its
# neighbours so it compresses better (see the PNG specification).
COLOR_RGB = 2
COLOR_RGBA = 6
# The five ways a row can be stored: as it is, or as differences from the pixel to the left, the one
# above, their average, or whichever of left, above and above-left is closest ("Paeth").
FILTER_NONE = 0
FILTER_SUB = 1
FILTER_UP = 2
FILTER_AVERAGE = 3
FILTER_PAETH = 4
COMPRESSED_WITHOUT_HEADER = -15  # a code that tells the unzipper there is no standard header (zlib "window bits")


def icon_names(info: dict) -> list[str]:
    """Icon file name prefixes from Info.plist, in Apple's order of preference."""
    names: list[str] = []
    for key in ("CFBundleIcons", "CFBundleIcons~ipad"):
        primary = (info.get(key) or {}).get("CFBundlePrimaryIcon") or {}
        if isinstance(primary, dict):
            names += _texts_only(primary.get("CFBundleIconFiles"))
            if isinstance(primary.get("CFBundleIconName"), str):
                names.append(primary["CFBundleIconName"])
    names += _texts_only(info.get("CFBundleIconFiles"))
    if isinstance(info.get("CFBundleIconFile"), str):
        names.append(info["CFBundleIconFile"])
    unique: list[str] = []
    for name in names:
        name = name.removesuffix(".png")
        if name and name not in unique:
            unique.append(name)
    return unique


def _texts_only(values: Any) -> list[str]:
    return [value for value in values or [] if isinstance(value, str)]


def _png_pixel_count(data: bytes) -> int:
    """Width × height of a PNG, read from its first bytes; 0 if unknown."""
    if not data.startswith(PNG_SIGNATURE):
        return 0
    # The IHDR chunk with the size follows the signature, or a CgBI chunk and then IHDR.
    position = len(PNG_SIGNATURE)
    # The size block (IHDR) is either the first chunk, or the second after Apple's extra CgBI block.
    for _first_two_chunks in range(2):
        length, kind = CHUNK_START.unpack(data[position : position + PNG_CHUNK_HEADER_SIZE])
        if kind == b"IHDR":
            picture_start = position + PNG_CHUNK_HEADER_SIZE
            width, height = PICTURE_SIZE.unpack(data[picture_start : picture_start + PICTURE_SIZE.size])
            return width * height
        position += PNG_CHUNK_OVERHEAD + length
    return 0


def _best_icon(info: dict, candidates: dict[str, bytes]) -> str | None:
    """Pick the largest candidate PNG (name -> first bytes) matching the declared icon names."""
    prefixes = icon_names(info) or DEFAULT_ICON_NAMES
    matching = [
        name for name in candidates if name.endswith(".png") and any(name.startswith(prefix) for prefix in prefixes)
    ]
    return max(matching, key=lambda name: _png_pixel_count(candidates[name]), default=None)


def find_icon(app_path: Path) -> Path | None:
    """The largest PNG in the app folder whose name starts with one of the declared icon names."""
    try:
        info = read_plist(app_path / "Info.plist")
    except (OSError, ValueError):
        return None
    candidates = {path.name: _first_bytes(path) for path in app_path.glob("*.png")}
    name = _best_icon(info, candidates)
    return app_path / name if name else None


def _first_bytes(path: Path) -> bytes:
    with path.open("rb") as file:
        return file.read(PNG_HEAD_BYTES)


def _read_chunks(data: bytes) -> list[tuple[bytes, bytes]]:
    """The ``(type, data)`` chunks a PNG is made of, up to the end marker."""
    position, chunks = len(PNG_SIGNATURE), []
    while position + PNG_CHUNK_HEADER_SIZE <= len(data):
        length, kind = CHUNK_START.unpack(data[position : position + PNG_CHUNK_HEADER_SIZE])
        start = position + PNG_CHUNK_HEADER_SIZE
        chunks.append((kind, data[start : start + length]))
        position += PNG_CHUNK_OVERHEAD + length
        if kind == b"IEND":
            break
    return chunks


def _build_chunk(kind: bytes, payload: bytes) -> bytes:
    checksum = zlib.crc32(kind + payload)
    return NUMBER.pack(len(payload)) + kind + payload + NUMBER.pack(checksum)


def _paeth_predictor(left: int, up: int, up_left: int) -> int:
    """Whichever neighbour is closest to ``left + up - up_left`` (PNG's "Paeth" filter)."""
    estimate = left + up - up_left
    distance_left, distance_up, distance_up_left = abs(estimate - left), abs(estimate - up), abs(estimate - up_left)
    if distance_left <= distance_up and distance_left <= distance_up_left:
        return left
    if distance_up <= distance_up_left:
        return up
    return up_left


def _unfilter(raw: bytes, width: int, height: int, bytes_per_pixel: int) -> list[bytearray]:
    """Undo PNG's per-row filters, which store each byte as a difference to its neighbours.

    Adding the difference back can go past 255, the largest value of a byte; ``& 0xFF`` wraps the
    sum around to stay within one byte, as the PNG specification requires.
    """
    row_length = width * bytes_per_pixel
    rows: list[bytearray] = []
    previous_row = bytearray(row_length)
    position = 0
    for _ in range(height):
        row_filter = raw[position]
        row = bytearray(raw[position + 1 : position + 1 + row_length])
        position += 1 + row_length
        for byte_index in range(row_length):
            # Each byte is stored as a difference to its neighbours: the byte of the same colour
            # in the pixel to the left ("left"), and the one directly above in the previous row ("up").
            left = row[byte_index - bytes_per_pixel] if byte_index >= bytes_per_pixel else 0
            up = previous_row[byte_index]
            if row_filter == FILTER_SUB:
                row[byte_index] = (row[byte_index] + left) & 0xFF
            elif row_filter == FILTER_UP:
                row[byte_index] = (row[byte_index] + up) & 0xFF
            elif row_filter == FILTER_AVERAGE:
                row[byte_index] = (row[byte_index] + ((left + up) // 2)) & 0xFF
            elif row_filter == FILTER_PAETH:
                up_left = previous_row[byte_index - bytes_per_pixel] if byte_index >= bytes_per_pixel else 0
                row[byte_index] = (row[byte_index] + _paeth_predictor(left, up, up_left)) & 0xFF
        rows.append(row)
        previous_row = row
    return rows


def _undo_premultiplied_alpha(red: int, green: int, blue: int, alpha: int) -> tuple[int, int, int]:
    """Restore true colours for see-through pixels.

    CgBI stores colours already multiplied by their transparency; normal PNGs do not.
    """
    if not 0 < alpha < 255:
        return red, green, blue

    def unmultiplied(channel: int) -> int:
        return min(255, channel * 255 // alpha)

    return unmultiplied(red), unmultiplied(green), unmultiplied(blue)


def decode_cgbi(data: bytes) -> bytes | None:
    """Convert an Apple CgBI PNG to a standard PNG. Returns ``None`` if ``data`` is not CgBI."""
    if not data.startswith(PNG_SIGNATURE):
        return None
    chunks = _read_chunks(data)
    if not chunks or chunks[0][0] != b"CgBI":
        return None
    header = next((payload for kind, payload in chunks if kind == b"IHDR"), None)
    if header is None:
        return None
    width, height, bit_depth, color_type = PICTURE_HEADER.unpack(header[: PICTURE_HEADER.size])
    if bit_depth != 8 or color_type not in (COLOR_RGB, COLOR_RGBA):
        return None
    has_alpha = color_type == COLOR_RGBA
    bytes_per_pixel = 4 if has_alpha else 3  # red, green, blue, and see-through if present
    image_data = b"".join(payload for kind, payload in chunks if kind == b"IDAT")
    try:
        raw = zlib.decompress(image_data, COMPRESSED_WITHOUT_HEADER)
    except zlib.error:
        return None
    pixels = bytearray()
    for row in _unfilter(raw, width, height, bytes_per_pixel):
        pixels.append(FILTER_NONE)
        for pixel_start in range(0, len(row), bytes_per_pixel):
            blue, green, red = (
                row[pixel_start],
                row[pixel_start + 1],
                row[pixel_start + 2],
            )  # CgBI stores BGR(A), PNG wants RGB(A)
            if has_alpha:
                alpha = row[pixel_start + 3]
                red, green, blue = _undo_premultiplied_alpha(red, green, blue, alpha)
                pixels += bytes((red, green, blue, alpha))
            else:
                pixels += bytes((red, green, blue))
    png = (
        PNG_SIGNATURE
        + _build_chunk(b"IHDR", header)
        + _build_chunk(b"IDAT", zlib.compress(bytes(pixels), MAX_COMPRESSION))
    )
    return png + _build_chunk(b"IEND", b"")


def _write_icon(data: bytes, target: Path, label: str) -> bool:
    """Save an icon as a normal PNG. Returns False, with a warning, if it could not be decoded."""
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
            plist_name = next((name for name in names if MAIN_INFO_PLIST.fullmatch(name)), None)
            if plist_name is None:
                return {}, False
            info = plistlib.loads(archive.read(plist_name))
            if not isinstance(info, dict):
                return {}, False
            app_folder = plist_name[: -len("Info.plist")]  # the app's folder inside the ZIP
            candidates = {}
            for name in names:
                name_in_app = name[len(app_folder) :]
                if name.startswith(app_folder) and "/" not in name_in_app and name_in_app.endswith(".png"):
                    with archive.open(name) as png:
                        candidates[name_in_app] = png.read(PNG_HEAD_BYTES)
            best = _best_icon(info, candidates)
            written = _write_icon(archive.read(app_folder + best), icon_target, best) if best else False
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
