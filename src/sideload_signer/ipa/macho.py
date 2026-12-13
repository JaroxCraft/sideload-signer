"""Minimal Mach-O reader: just enough to inspect code signatures, encryption and linked libraries.

Mach-O is the file format of iOS programs. A "universal" (fat) file holds several of them, one per
processor type, called slices. Each slice starts with a header followed by a list of "load commands"
that say, among other things, which libraries to load and where the code signature is.

Handles thin 64-bit binaries and universal (fat) binaries. Anything unexpected is treated as "no
information" rather than an error, because real-world IPAs contain plenty of odd files.

FairPlay is Apple's copy protection on App Store downloads: such a program is encrypted and cannot
be re-signed until it has been decrypted. We only check whether that encryption is switched on.
"""

from __future__ import annotations

import plistlib
from collections.abc import Iterator
from dataclasses import dataclass, field
from typing import NamedTuple

from .records import record

# Numbers defined by Apple's file formats. Apple's own names (in <mach-o/loader.h>, <mach-o/fat.h> and
# <kern/cs_blobs.h>) are given after each one, for looking them up.

# Every file starts with a marker number that says what kind of file it is. The numbers are written in
# hexadecimal ("0x" followed by the digits 0-9 and the letters A-F), and Apple chose them to spell
# words in those letters: FEED FACE, CAFE BABE, FADE 0CC0.
PROGRAM_START_MARKER = 0xFEEDFACF  # MH_MAGIC_64: a 64-bit program
UNIVERSAL_FILE_MARKER = 0xCAFEBABE  # FAT_MAGIC: several programs in one file, one per processor type
LARGE_UNIVERSAL_FILE_MARKER = 0xCAFEBABF  # FAT_MAGIC_64: the same, for very large files
SIGNATURE_START_MARKER = 0xFADE0CC0  # CSMAGIC_EMBEDDED_SIGNATURE
ENTITLEMENTS_PART = 5  # CSSLOT_ENTITLEMENTS: the part of the signature that lists the app's permissions

# Sizes in bytes of the fixed parts of the file.
PROGRAM_HEADER_SIZE = 32  # mach_header_64
UNIVERSAL_HEADER_SIZE = 8  # fat_header
LOAD_COMMAND_HEADER_SIZE = 8  # load_command
SIGNATURE_HEADER_SIZE = 12  # CS_SuperBlob
SIGNATURE_PART_HEADER_SIZE = 8  # CS_GenericBlob

# The fixed-size records we read. Programs store numbers smallest byte first; the universal header
# and the signature store them largest byte first. Sizes are in bytes.
SLICE_ENTRY = record(  # fat_arch
    largest_byte_first=True, processor_type=4, processor_variant=4, start=4, size=4, alignment=4
)
LARGE_SLICE_ENTRY = record(  # fat_arch_64
    largest_byte_first=True, processor_type=4, processor_variant=4, start=8, size=8, alignment=4, reserved=4
)
COMMAND_START = record(largest_byte_first=False, kind=4, size=4)  # load_command
SIGNATURE_PART_ENTRY = record(largest_byte_first=True, kind=4, start=4)  # CS_BlobIndex
NUMBER_SMALLEST_BYTE_FIRST = record(largest_byte_first=False, number=4)
NUMBER_LARGEST_BYTE_FIRST = record(largest_byte_first=True, number=4)

# Positions (in bytes, counted from the start of the thing they belong to) of the numbers we read.
SLICE_COUNT_POSITION = 4  # in a universal file: right after the marker
COMMAND_COUNT_POSITION = 16  # in a program header: after marker, processor type and variant, file type
LIBRARY_NAME_POSITION = 8  # in a library command: after the command's kind and size
SIGNATURE_LOCATION_POSITION = 8  # in the signature command: after the command's kind and size
ENCRYPTION_ID_POSITION = 16  # in the encryption command: after kind, size, start and length
PART_COUNT_POSITION = 8  # in a signature: after the marker and the total length
PART_LENGTH_POSITION = 4  # in a signature part: right after the part's own marker

# Sanity limits: real files stay far below these, so anything larger is not what we think it is.
# Some unrelated files (Java class files) start with the same marker as universal files; for those,
# the number that should be a slice count is huge.
MAX_SLICES = 32
MAX_SIGNATURE_PARTS = 64

# Kinds of load command we read: where the signature is, whether the app is encrypted, and the
# libraries it loads (the "if present", "re-export" and "upward" variants load in slightly different ways).
COMMAND_SIGNATURE_LOCATION = 0x1D  # LC_CODE_SIGNATURE
COMMAND_ENCRYPTION_INFO = 0x2C  # LC_ENCRYPTION_INFO_64
MUST_BE_UNDERSTOOD = 0x80000000  # LC_REQ_DYLD: a flag added to commands every loader must know
COMMAND_LOAD_LIBRARY = 0x0C  # LC_LOAD_DYLIB
COMMAND_LOAD_LIBRARY_IF_PRESENT = 0x18 | MUST_BE_UNDERSTOOD  # LC_LOAD_WEAK_DYLIB
COMMAND_REEXPORT_LIBRARY = 0x1F | MUST_BE_UNDERSTOOD  # LC_REEXPORT_DYLIB
COMMAND_LOAD_UPWARD_LIBRARY = 0x23 | MUST_BE_UNDERSTOOD  # LC_LOAD_UPWARD_DYLIB
LIBRARY_COMMANDS = {
    COMMAND_LOAD_LIBRARY: "load",
    COMMAND_LOAD_LIBRARY_IF_PRESENT: "weak",
    COMMAND_REEXPORT_LIBRARY: "reexport",
    COMMAND_LOAD_UPWARD_LIBRARY: "upward",
}


class LoadCommand(NamedTuple):
    """One entry of a slice's list of load commands: its kind, and where it sits in the file."""

    kind: int
    offset: int
    size: int


@dataclass(slots=True)
class MachOInfo:
    """What we know about one executable (merged over all slices)."""

    is_macho: bool = False
    encrypted: bool = False
    entitlements: dict = field(default_factory=dict)
    entitlements_per_slice: list[dict] = field(default_factory=list)
    dylibs: list[str] = field(default_factory=list)


def _number_at(data: bytes, position: int, largest_byte_first: bool = False) -> int:
    """The 4-byte whole number stored at ``position``."""
    layout = NUMBER_LARGEST_BYTE_FIRST if largest_byte_first else NUMBER_SMALLEST_BYTE_FIRST
    return layout.unpack_from(data, position)[0]


def iter_slices(data: bytes) -> Iterator[int]:
    """Yield where each 64-bit program starts inside the file, for single and universal files alike."""
    if len(data) < UNIVERSAL_HEADER_SIZE:
        return
    marker = _number_at(data, 0, largest_byte_first=True)
    if marker in (UNIVERSAL_FILE_MARKER, LARGE_UNIVERSAL_FILE_MARKER):
        slice_count = _number_at(data, SLICE_COUNT_POSITION, largest_byte_first=True)
        if slice_count > MAX_SLICES:
            return
        for index in range(slice_count):
            offset = _slice_offset(data, index, is_64_bit=marker == LARGE_UNIVERSAL_FILE_MARKER)
            if offset + PROGRAM_HEADER_SIZE <= len(data):
                yield offset
    elif _number_at(data, 0) == PROGRAM_START_MARKER:
        yield 0


def _slice_offset(data: bytes, index: int, is_64_bit: bool) -> int:
    """Where slice number ``index`` starts, read from the universal file's list of slices."""
    if is_64_bit:
        entry = UNIVERSAL_HEADER_SIZE + index * LARGE_SLICE_ENTRY.size
        _processor, _variant, start, _size, _alignment, _reserved = LARGE_SLICE_ENTRY.unpack_from(data, entry)
    else:
        entry = UNIVERSAL_HEADER_SIZE + index * SLICE_ENTRY.size
        _processor, _variant, start, _size, _alignment = SLICE_ENTRY.unpack_from(data, entry)
    return start


def iter_load_commands(data: bytes, offset: int) -> Iterator[LoadCommand]:
    """Yield the load commands of the 64-bit slice that starts at ``offset``."""
    if _number_at(data, offset) != PROGRAM_START_MARKER:
        return
    command_count = _number_at(data, offset + COMMAND_COUNT_POSITION)
    position = offset + PROGRAM_HEADER_SIZE
    for _ in range(command_count):
        if position + LOAD_COMMAND_HEADER_SIZE > len(data):
            return
        kind, size = COMMAND_START.unpack_from(data, position)
        if size < LOAD_COMMAND_HEADER_SIZE:
            return
        yield LoadCommand(kind, position, size)
        position += size


def library_path_start(data: bytes, command: LoadCommand) -> int:
    """Where the library path of a dylib load command starts, counted from the command's start."""
    return _number_at(data, command.offset + LIBRARY_NAME_POSITION)


def library_path(data: bytes, command: LoadCommand) -> str:
    """The path of the library this command loads."""
    start = command.offset + library_path_start(data, command)
    raw = data[start : command.offset + command.size].split(b"\0", 1)[0]
    return raw.decode("utf-8", "replace")


def _entitlements_from_signature(data: bytes, slice_offset: int, signature_offset: int) -> dict | None:
    """The entitlements stored in a code signature, or None if there are none (or they are unreadable)."""
    signature_start = slice_offset + signature_offset
    if (
        signature_start + SIGNATURE_HEADER_SIZE > len(data)
        or _number_at(data, signature_start, largest_byte_first=True) != SIGNATURE_START_MARKER
    ):
        return None
    # The signature starts with marker, total length and number of parts, followed by a table of
    # contents: for each part its kind and where it starts.
    part_count = _number_at(data, signature_start + PART_COUNT_POSITION, largest_byte_first=True)
    for index in range(min(part_count, MAX_SIGNATURE_PARTS)):
        entry = signature_start + SIGNATURE_HEADER_SIZE + index * SIGNATURE_PART_ENTRY.size
        part_kind, part_offset = SIGNATURE_PART_ENTRY.unpack_from(data, entry)
        if part_kind != ENTITLEMENTS_PART:
            continue
        part_start = signature_start + part_offset
        part_length = _number_at(data, part_start + PART_LENGTH_POSITION, largest_byte_first=True)
        try:
            value = plistlib.loads(data[part_start + SIGNATURE_PART_HEADER_SIZE : part_start + part_length])
        except Exception:  # malformed entitlements are common in apps whose signature was faked by a tool
            return None
        return value if isinstance(value, dict) else None
    return None


def inspect_macho(data: bytes) -> MachOInfo:
    """Read code signature entitlements, FairPlay encryption and linked libraries.

    Entitlements must come from the code signature itself: many apps also embed their original
    entitlements as plain data, so searching the binary for ``<plist>`` gives wrong answers.
    """
    info = MachOInfo()
    for slice_offset in iter_slices(data):
        info.is_macho = True
        slice_entitlements: dict | None = None
        for command in iter_load_commands(data, slice_offset):
            if command.kind == COMMAND_SIGNATURE_LOCATION:
                signature_offset = _number_at(data, command.offset + SIGNATURE_LOCATION_POSITION)
                slice_entitlements = _entitlements_from_signature(data, slice_offset, signature_offset)
            elif command.kind == COMMAND_ENCRYPTION_INFO:
                encryption_id = _number_at(data, command.offset + ENCRYPTION_ID_POSITION)
                if encryption_id != 0:
                    info.encrypted = True
            elif command.kind in LIBRARY_COMMANDS:
                name = library_path(data, command)
                if name not in info.dylibs:
                    info.dylibs.append(name)
        info.entitlements_per_slice.append(slice_entitlements or {})
    if info.entitlements_per_slice:
        # Use the first slice that has entitlements.
        info.entitlements = next((found for found in info.entitlements_per_slice if found), {})
    return info
