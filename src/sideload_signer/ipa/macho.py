"""Minimal Mach-O reader: just enough to inspect code signatures, encryption and linked libraries.

Handles thin 64-bit binaries and universal (fat) binaries. Anything unexpected is treated as "no
information" rather than an error, because real-world IPAs contain plenty of odd files.
"""

from __future__ import annotations

import plistlib
import struct
from collections.abc import Iterator
from dataclasses import dataclass, field

MH_MAGIC_64 = 0xFEEDFACF
FAT_MAGIC = 0xCAFEBABE
FAT_MAGIC_64 = 0xCAFEBABF
CSMAGIC_EMBEDDED_SIGNATURE = 0xFADE0CC0
CSSLOT_ENTITLEMENTS = 5

LC_CODE_SIGNATURE = 0x1D
LC_ENCRYPTION_INFO_64 = 0x2C
LC_REQ_DYLD = 0x80000000
DYLIB_COMMANDS = {
    0x0C: "load",  # LC_LOAD_DYLIB
    0x18 | LC_REQ_DYLD: "weak",  # LC_LOAD_WEAK_DYLIB
    0x1F | LC_REQ_DYLD: "reexport",  # LC_REEXPORT_DYLIB
    0x23 | LC_REQ_DYLD: "upward",  # LC_LOAD_UPWARD_DYLIB
}


@dataclass(slots=True)
class MachOInfo:
    """What we know about one executable (merged over all slices)."""

    is_macho: bool = False
    encrypted: bool = False
    entitlements: dict = field(default_factory=dict)
    entitlements_per_slice: list[dict] = field(default_factory=list)
    dylibs: list[str] = field(default_factory=list)


def iter_slices(data: bytes) -> Iterator[int]:
    if len(data) < 8:
        return
    magic_be = struct.unpack_from(">I", data, 0)[0]
    if magic_be in (FAT_MAGIC, FAT_MAGIC_64):
        count = struct.unpack_from(">I", data, 4)[0]
        if count > 32:  # not a real fat header (Java class files share the magic)
            return
        for i in range(count):
            if magic_be == FAT_MAGIC:
                offset = struct.unpack_from(">IIIII", data, 8 + i * 20)[2]
            else:
                offset = struct.unpack_from(">IIQQII", data, 8 + i * 32)[2]
            if offset + 32 <= len(data):
                yield offset
    elif struct.unpack_from("<I", data, 0)[0] == MH_MAGIC_64:
        yield 0


def iter_load_commands(data: bytes, offset: int) -> Iterator[tuple[int, int, int]]:
    """Yield ``(cmd, cmd_offset, cmd_size)`` for one 64-bit slice."""
    if struct.unpack_from("<I", data, offset)[0] != MH_MAGIC_64:
        return
    ncmds = struct.unpack_from("<I", data, offset + 16)[0]
    pos = offset + 32
    for _ in range(ncmds):
        if pos + 8 > len(data):
            return
        cmd, size = struct.unpack_from("<II", data, pos)
        if size < 8:
            return
        yield cmd, pos, size
        pos += size


def _entitlements_from_signature(data: bytes, slice_offset: int, dataoff: int) -> dict | None:
    sb = slice_offset + dataoff
    if sb + 12 > len(data) or struct.unpack_from(">I", data, sb)[0] != CSMAGIC_EMBEDDED_SIGNATURE:
        return None
    count = struct.unpack_from(">I", data, sb + 8)[0]
    for i in range(min(count, 64)):
        slot, blob_offset = struct.unpack_from(">II", data, sb + 12 + i * 8)
        if slot != CSSLOT_ENTITLEMENTS:
            continue
        start = sb + blob_offset
        length = struct.unpack_from(">I", data, start + 4)[0]
        try:
            value = plistlib.loads(data[start + 8 : start + length])
        except Exception:  # malformed entitlements are common in "fakesigned" IPAs
            return None
        return value if isinstance(value, dict) else None
    return None


def inspect_macho(data: bytes) -> MachOInfo:
    """Read code signature entitlements, FairPlay encryption and linked libraries.

    Entitlements must come from the code signature blob: many apps also embed their original
    entitlements as plain data, so searching the binary for ``<plist>`` gives wrong answers.
    """
    info = MachOInfo()
    for offset in iter_slices(data):
        info.is_macho = True
        slice_ents: dict | None = None
        for cmd, pos, _size in iter_load_commands(data, offset):
            if cmd == LC_CODE_SIGNATURE:
                dataoff = struct.unpack_from("<I", data, pos + 8)[0]
                slice_ents = _entitlements_from_signature(data, offset, dataoff)
            elif cmd == LC_ENCRYPTION_INFO_64:
                cryptid = struct.unpack_from("<I", data, pos + 16)[0]
                info.encrypted |= cryptid != 0
            elif cmd in DYLIB_COMMANDS:
                name_offset = struct.unpack_from("<I", data, pos + 8)[0]
                raw = data[pos + name_offset : pos + _size].split(b"\0", 1)[0]
                name = raw.decode("utf-8", "replace")
                if name not in info.dylibs:
                    info.dylibs.append(name)
        info.entitlements_per_slice.append(slice_ents or {})
    if info.entitlements_per_slice:
        info.entitlements = next((e for e in info.entitlements_per_slice if e), {})
    return info


def is_macho(data: bytes) -> bool:
    return any(True for _ in iter_slices(data))
