"""Turning user-supplied tweak files into dylibs zsign can inject.

Supported inputs:

* ``.dylib`` – injected as is.
* ``.deb``   – jailbreak tweak packages. Dylibs from ``Library/MobileSubstrate/DynamicLibraries`` (or the
  rootless ``var/jb/...`` equivalent) are injected; ``*.framework`` and ``*.bundle`` folders are copied
  into the app so the dylibs can find their resources and dependencies.

Tweaks built for jailbroken devices load Cydia Substrate from an absolute path that does not exist on a
stock device. When the app ships its own substrate (``Frameworks/CydiaSubstrate.framework``, which most
tweaked IPAs do), those load commands are rewritten to ``@rpath``. Otherwise a warning is recorded.
"""

from __future__ import annotations

import io
import logging
import shutil
import struct
import subprocess
import tarfile
from dataclasses import dataclass, field
from pathlib import Path

from ..ipa.macho import DYLIB_COMMANDS, iter_load_commands, iter_slices

log = logging.getLogger(__name__)

SUBSTRATE_PATHS = (
    "/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/usr/lib/libsubstrate.dylib",
    "@rpath/libsubstrate.dylib",
    "/var/jb/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate",
    "/var/jb/usr/lib/libsubstrate.dylib",
)
SUBSTRATE_RPATH = "@rpath/CydiaSubstrate.framework/CydiaSubstrate"
DYLIB_DIRS = (
    "Library/MobileSubstrate/DynamicLibraries",
    "var/jb/Library/MobileSubstrate/DynamicLibraries",
    "Library/TweakInject",
    "var/jb/Library/TweakInject",
    "usr/lib/TweakInject",
    "var/jb/usr/lib/TweakInject",
)


class TweakError(ValueError):
    pass


@dataclass(slots=True)
class PreparedTweaks:
    dylibs: list[Path] = field(default_factory=list)
    copied: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)


# --- .deb --------------------------------------------------------------------------------------


def _ar_members(data: bytes) -> dict[str, bytes]:
    if not data.startswith(b"!<arch>\n"):
        raise TweakError("not a Debian package (missing ar header)")
    pos, out = 8, {}
    while pos + 60 <= len(data):
        header = data[pos : pos + 60]
        name = header[:16].decode("ascii", "replace").strip().rstrip("/")
        size = int(header[48:58].decode("ascii").strip() or 0)
        pos += 60
        out[name] = data[pos : pos + size]
        pos += size + (size % 2)
    return out


def _open_data_tar(name: str, blob: bytes) -> tarfile.TarFile:
    if name.endswith(".zst"):
        if not shutil.which("zstd"):
            raise TweakError("the package is zstd-compressed but zstd is not installed")
        blob = subprocess.run(["zstd", "-dc"], input=blob, capture_output=True, check=True).stdout
        return tarfile.open(fileobj=io.BytesIO(blob), mode="r:")
    return tarfile.open(fileobj=io.BytesIO(blob), mode="r:*")


def extract_deb(deb: Path, dest: Path) -> Path:
    """Extract the data archive of ``deb`` into ``dest`` and return ``dest``."""
    members = _ar_members(deb.read_bytes())
    data_name = next((n for n in members if n.startswith("data.tar")), None)
    if not data_name:
        raise TweakError(f"{deb.name}: no data.tar inside")
    with _open_data_tar(data_name, members[data_name]) as tar:
        tar.extractall(dest, filter="data")
    return dest


# --- Mach-O load path rewriting ------------------------------------------------------------------


def rewrite_load_paths(data: bytes, mapping: dict[str, str]) -> tuple[bytes, list[str]]:
    """Replace dylib load paths in place when the new path fits the existing load command."""
    buf = bytearray(data)
    changed: list[str] = []
    for offset in iter_slices(data):
        for cmd, pos, size in iter_load_commands(data, offset):
            if cmd not in DYLIB_COMMANDS:
                continue
            name_offset = struct.unpack_from("<I", data, pos + 8)[0]
            start = pos + name_offset
            current = bytes(buf[start : pos + size]).split(b"\0", 1)[0].decode("utf-8", "replace")
            new = mapping.get(current)
            if new is None:
                continue
            encoded = new.encode() + b"\0"
            room = size - name_offset
            if len(encoded) > room:
                log.warning("Cannot rewrite %s: new path is longer than the load command", current)
                continue
            buf[start : pos + size] = encoded + b"\0" * (room - len(encoded))
            changed.append(current)
    return bytes(buf), changed


# --- orchestration -------------------------------------------------------------------------------


def prepare_tweaks(files: list[Path], app: Path, scratch: Path) -> PreparedTweaks:
    """Unpack tweak files, copy their resources into ``app`` and return the dylibs to inject."""
    result = PreparedTweaks()
    candidates: list[Path] = []
    for file in files:
        if file.suffix.lower() == ".dylib":
            candidates.append(file)
            continue
        root = extract_deb(file, scratch / file.stem)
        found = [p for d in DYLIB_DIRS for p in sorted((root / d).glob("*.dylib"))]
        if not found:
            result.warnings.append(f"{file.name}: no tweak library found in the package")
        candidates += found
        for bundle in sorted(root.rglob("*")):
            if (
                bundle.is_dir()
                and bundle.suffix in {".framework", ".bundle"}
                and not any(p.suffix in {".framework", ".bundle"} for p in bundle.parents)
            ):
                target_dir = app / "Frameworks" if bundle.suffix == ".framework" else app
                target_dir.mkdir(exist_ok=True)
                target = target_dir / bundle.name
                if not target.exists():
                    shutil.copytree(bundle, target, symlinks=True)
                    result.copied.append(target.relative_to(app).as_posix())

    has_substrate = (app / "Frameworks" / "CydiaSubstrate.framework").is_dir()
    out_dir = scratch / "inject"
    out_dir.mkdir(parents=True, exist_ok=True)
    for dylib in candidates:
        data = dylib.read_bytes()
        mapping = {p: SUBSTRATE_RPATH for p in SUBSTRATE_PATHS} if has_substrate else {}
        data, changed = rewrite_load_paths(data, mapping)
        if not has_substrate and any(p in data.decode("latin-1") for p in SUBSTRATE_PATHS):
            result.warnings.append(
                f"{dylib.name} needs Cydia Substrate, which this app does not include. "
                "It will most likely crash on launch."
            )
        target = out_dir / dylib.name
        target.write_bytes(data)
        if changed:
            log.info("Rewrote substrate load paths in %s", dylib.name)
        result.dylibs.append(target)
    return result
