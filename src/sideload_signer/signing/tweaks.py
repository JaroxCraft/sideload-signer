"""Turning user-supplied tweak files into dylibs zsign can inject.

Supported inputs:

* ``.dylib`` – injected as is.
* ``.deb``   – jailbreak tweak packages. Dylibs from ``Library/MobileSubstrate/DynamicLibraries`` (or the
  rootless ``var/jb/...`` equivalent) are injected; ``*.framework`` and ``*.bundle`` folders are copied
  into the app so the dylibs can find their resources and dependencies.

A tweak adds extra code to an app. A dylib is a library file of code that a program loads when it
starts. Jailbreak tweaks expect a helper library (Cydia Substrate) at a place that does not exist on
normal phones, so we repoint them to the copy inside the app. ``@rpath`` is the iOS way of saying
"look inside the app's own folders", and "rootless" jailbreaks keep their files under ``/var/jb``.

When the app ships its own substrate (``Frameworks/CydiaSubstrate.framework``, which most tweaked
IPAs do), those load commands are rewritten to ``@rpath``. Otherwise a warning is recorded.
"""

from __future__ import annotations

import io
import logging
import shutil
import subprocess
import tarfile
from dataclasses import dataclass, field
from pathlib import Path

from ..ipa.macho import LIBRARY_COMMANDS, iter_load_commands, iter_slices, library_path_start

log = logging.getLogger(__name__)

# Where jailbreak tweaks expect the Substrate helper library; these paths are pointed to the app's own copy.
SUBSTRATE_PATHS = (
    "/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/usr/lib/libsubstrate.dylib",
    "@rpath/libsubstrate.dylib",
    "/var/jb/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/var/jb/usr/lib/libsubstrate.dylib",
)
SUBSTRATE_RPATH = "@rpath/CydiaSubstrate.framework/CydiaSubstrate"
# Folders in which a tweak package keeps its library files.
DYLIB_DIRS = (
    "Library/MobileSubstrate/DynamicLibraries",
    "var/jb/Library/MobileSubstrate/DynamicLibraries",
    "Library/TweakInject",
    "var/jb/Library/TweakInject",
    "usr/lib/TweakInject",
    "var/jb/usr/lib/TweakInject",
)
# Folders a tweak package brings along for its libraries: frameworks go to Frameworks/, bundles next to the app.
RESOURCE_SUFFIXES = {".framework", ".bundle"}

# A .deb file is an "ar" archive (the package's outer wrapper format): a fixed start, then the files it
# holds, each after a 60-byte label that gives (among other things) the file's name and its size,
# written out as text.
DEB_FILE_START = b"!<arch>\n"
DEB_MEMBER_HEADER_SIZE = 60
NAME_IN_LABEL = slice(0, 16)  # characters 0-15 of the label
SIZE_IN_LABEL = slice(48, 58)  # characters 48-57 of the label


class TweakError(ValueError):
    """A tweak file could not be used; the message says why."""


@dataclass(slots=True)
class PreparedTweaks:
    """The result of :func:`prepare_tweaks`."""

    dylibs: list[Path] = field(default_factory=list)
    copied: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)


def _files_in_deb(data: bytes) -> dict[str, bytes]:
    """The files inside a .deb package, by name."""
    if not data.startswith(DEB_FILE_START):
        raise TweakError("not a Debian package (missing ar header)")
    position, files = len(DEB_FILE_START), {}
    while position + DEB_MEMBER_HEADER_SIZE <= len(data):
        label = data[position : position + DEB_MEMBER_HEADER_SIZE]
        name = label[NAME_IN_LABEL].decode("ascii", "replace").strip().rstrip("/")
        size = int(label[SIZE_IN_LABEL].decode("ascii").strip() or 0)
        position += DEB_MEMBER_HEADER_SIZE
        files[name] = data[position : position + size]
        # A quirk of the wrapper format: odd-sized files are followed by one filler byte.
        position += size + (size % 2)
    return files


def _open_data_tar(name: str, blob: bytes) -> tarfile.TarFile:
    """Open the compressed folder of files inside a tweak package."""
    if name.endswith(".zst"):
        if not shutil.which("zstd"):
            raise TweakError("the package is zstd-compressed but zstd is not installed")
        # Use the zstd program to unpack this newer compression.
        blob = subprocess.run(["zstd", "-dc"], input=blob, capture_output=True, check=True).stdout
        return tarfile.open(fileobj=io.BytesIO(blob), mode="r:")
    return tarfile.open(fileobj=io.BytesIO(blob), mode="r:*")


def extract_deb(deb: Path, dest: Path) -> Path:
    """Extract the data archive of ``deb`` into ``dest`` and return ``dest``."""
    members = _files_in_deb(deb.read_bytes())
    data_name = next((name for name in members if name.startswith("data.tar")), None)
    if not data_name:
        raise TweakError(f"{deb.name}: no data.tar inside")
    with _open_data_tar(data_name, members[data_name]) as tar:
        tar.extractall(dest, filter="data")
    return dest


def rewrite_load_paths(data: bytes, mapping: dict[str, str]) -> tuple[bytes, list[str]]:
    """Replace library paths the program loads (old path → new path in ``mapping``).

    Each library name is stored in a fixed-size space inside its load command, so the new path is only
    written when it fits into the room the old one had; the rest of the room is filled with zeros.
    Returns the changed program and the old paths that were replaced.
    """
    changed_data = bytearray(data)
    replaced: list[str] = []
    for slice_offset in iter_slices(data):
        for command in iter_load_commands(data, slice_offset):
            if command.kind not in LIBRARY_COMMANDS:
                continue
            name_offset = library_path_start(data, command)
            start, end = command.offset + name_offset, command.offset + command.size
            current = bytes(changed_data[start:end]).split(b"\0", 1)[0].decode("utf-8", "replace")
            new = mapping.get(current)
            if new is None:
                continue
            encoded = new.encode() + b"\0"
            room = command.size - name_offset
            if len(encoded) > room:
                log.warning("Cannot rewrite %s: new path is longer than the load command", current)
                continue
            changed_data[start:end] = encoded + b"\0" * (room - len(encoded))
            replaced.append(current)
    return bytes(changed_data), replaced


def prepare_tweaks(files: list[Path], app: Path, scratch: Path) -> PreparedTweaks:
    """Unpack tweak files, copy their resources into ``app`` and return the dylibs to inject."""
    result = PreparedTweaks()
    libraries: list[Path] = []
    for file in files:
        if file.suffix.lower() == ".dylib":
            libraries.append(file)
        else:
            libraries += _unpack_deb(file, app, scratch, result)

    app_has_substrate = (app / "Frameworks" / "CydiaSubstrate.framework").is_dir()
    output_folder = scratch / "inject"
    output_folder.mkdir(parents=True, exist_ok=True)
    for library in libraries:
        data = library.read_bytes()
        mapping = {path: SUBSTRATE_RPATH for path in SUBSTRATE_PATHS} if app_has_substrate else {}
        data, replaced = rewrite_load_paths(data, mapping)
        if not app_has_substrate and _needs_substrate(data):
            result.warnings.append(
                f"{library.name} needs Cydia Substrate, which this app does not include. "
                "It will most likely crash on launch."
            )
        target = output_folder / library.name
        target.write_bytes(data)
        if replaced:
            log.info("Rewrote substrate load paths in %s", library.name)
        result.dylibs.append(target)
    return result


def _unpack_deb(deb: Path, app: Path, scratch: Path, result: PreparedTweaks) -> list[Path]:
    """Unpack a tweak package, copy its resource folders into the app, and return its libraries."""
    root = extract_deb(deb, scratch / deb.stem)
    libraries = [library for folder in DYLIB_DIRS for library in sorted((root / folder).glob("*.dylib"))]
    if not libraries:
        result.warnings.append(f"{deb.name}: no tweak library found in the package")
    for folder in sorted(root.rglob("*")):
        if _is_outermost_resource_folder(folder):
            target_folder = app / "Frameworks" if folder.suffix == ".framework" else app
            target_folder.mkdir(exist_ok=True)
            target = target_folder / folder.name
            if not target.exists():
                shutil.copytree(folder, target, symlinks=True)
                result.copied.append(target.relative_to(app).as_posix())
    return libraries


def _is_outermost_resource_folder(path: Path) -> bool:
    """A .framework or .bundle folder that is not itself inside another one."""
    return (
        path.is_dir()
        and path.suffix in RESOURCE_SUFFIXES
        and not any(parent.suffix in RESOURCE_SUFFIXES for parent in path.parents)
    )


def _needs_substrate(data: bytes) -> bool:
    """Whether the program still refers to Cydia Substrate at one of its jailbreak-only locations."""
    return any(path.encode() in data for path in SUBSTRATE_PATHS)
