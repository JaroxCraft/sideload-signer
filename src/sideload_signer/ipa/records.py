"""Describing the fixed-size records inside app files in words.

App files and pictures store numbers in records of a fixed size, for example "a 4-byte width, then
a 4-byte height". :func:`record` takes such a description and returns a reader for it.
"""

from __future__ import annotations

import struct

FOUR_LETTERS = "four letters"  # a field holding a 4-letter label such as b"IHDR" instead of a number

# Python's ``struct`` module names number sizes with letters; this is the only place that needs them.
_CODE_FOR_SIZE: dict[int | str, str] = {1: "B", 4: "I", 8: "Q", FOUR_LETTERS: "4s"}


def record(*, largest_byte_first: bool, **field_sizes: int | str) -> struct.Struct:
    """A reader for a record made of the given fields, in the order given.

    Each field is a whole number of 1, 4 or 8 bytes, or ``FOUR_LETTERS``. Files store a number's bytes
    either largest first or smallest first; ``largest_byte_first`` says which.

    ``field_sizes`` is one keyword per field, name = size in bytes (for example ``width=4``). The names
    only document the record: reading it gives the values in the same order.
    """
    byte_order = ">" if largest_byte_first else "<"
    return struct.Struct(byte_order + "".join(_CODE_FOR_SIZE[size] for size in field_sizes.values()))
