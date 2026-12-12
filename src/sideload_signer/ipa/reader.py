"""Unpacking IPAs safely and inspecting the result.

Real-world IPAs are messy: wrong file name encodings, ``__MACOSX`` folders, leftover FairPlay data,
symlinks, binary plists, missing executables. Everything here is tolerant and records problems on the
model instead of raising, except when the IPA is unusable as a whole.
"""

from __future__ import annotations

import contextlib
import logging
import plistlib
import shutil
import stat
import zipfile
from collections.abc import Callable
from pathlib import Path, PurePosixPath

from .macho import inspect_macho
from .model import AppInfo, Bundle, BundleKind

log = logging.getLogger(__name__)

# Libraries injected by tweaks that redirect every app-group access into the bundle's first group.
APP_GROUP_REDIRECTORS = ("zxPluginsInject", "NoPluginsPatch")
_SYSTEM_PREFIXES = ("/System/", "/usr/lib/")
_JUNK_NAMES = {"__MACOSX", ".DS_Store"}

ProgressCallback = Callable[[int, int], None]


class IpaError(ValueError):
    """The upload cannot be used at all. The message is shown to the user."""


# --- extraction ---------------------------------------------------------------------------------


def _member_name(info: zipfile.ZipInfo) -> str:
    """Decode names written by tools that store UTF-8 without setting the UTF-8 flag."""
    name = info.filename
    if not info.flag_bits & 0x800:
        with contextlib.suppress(UnicodeEncodeError, UnicodeDecodeError):
            name = name.encode("cp437").decode("utf-8")
    return name


def _safe_target(root: Path, name: str) -> Path | None:
    parts = PurePosixPath(name.replace("\\", "/")).parts
    if not parts or any(p in ("..", "") for p in parts) or parts[0] in _JUNK_NAMES or parts[0] in {"/", "//"}:
        return None
    if any(p in _JUNK_NAMES for p in parts):
        return None
    return root.joinpath(*parts)


def _review_members(archive: zipfile.ZipFile, dest: Path) -> list[zipfile.ZipInfo]:
    """Select only bundle metadata and executables, regardless of archive order."""
    entries = {}
    bundles = set()
    for info in archive.infolist():
        path = _safe_target(dest, _member_name(info))
        if path is None:
            continue
        entries[path] = info
        directory = path if info.is_dir() else path.parent
        while directory != dest:
            if directory.suffix in {".app", ".appex"} and "Frameworks" not in directory.relative_to(dest).parts:
                bundles.add(directory)
            directory = directory.parent

    selected = []
    for bundle in sorted(bundles):
        # Keep broken extensions visible in review even when the plist is missing.
        bundle.mkdir(parents=True, exist_ok=True)
        plist = entries.get(bundle / "Info.plist")
        if not plist:
            continue
        selected.append(plist)
        try:
            info_dict = plistlib.loads(archive.read(plist))
        except Exception as exc:
            log.debug("Cannot read executable name from %s: %s", plist.filename, exc)
            continue
        if not isinstance(info_dict, dict):
            continue
        executable = info_dict.get("CFBundleExecutable")
        if isinstance(executable, str) and executable:
            binary = entries.get(bundle / executable)
            if binary:
                selected.append(binary)
    if any(stat.S_ISLNK(item.external_attr >> 16) for item in selected):
        return archive.infolist()  # A linked executable can depend on another archive member.
    return selected


def extract_ipa(ipa: Path, dest: Path, progress: ProgressCallback | None = None, *, review_only: bool = False) -> int:
    """Unpack ``ipa`` into ``dest`` (which must be empty), guarding against path traversal."""
    try:
        archive = zipfile.ZipFile(ipa)
    except zipfile.BadZipFile as exc:
        raise IpaError("The upload is not an IPA (not a ZIP archive).") from exc
    with archive:
        members = _review_members(archive, dest) if review_only else archive.infolist()
        total = sum(m.file_size for m in members) or 1
        done = 0
        for info in members:
            target = _safe_target(dest, _member_name(info))
            if target is None:
                continue
            mode = info.external_attr >> 16
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            if stat.S_ISLNK(mode):
                link = archive.read(info).decode("utf-8", "replace")
                resolved = (target.parent / link).resolve()
                if dest.resolve() in resolved.parents and not target.exists():
                    target.symlink_to(link)
                continue
            with archive.open(info) as src, target.open("wb") as out:
                shutil.copyfileobj(src, out, 1024 * 1024)
            if mode & 0o111:
                target.chmod(0o755)
            done += info.file_size
            if progress:
                progress(done, total)
        return done


# --- inspection ---------------------------------------------------------------------------------


def read_plist(path: Path) -> dict:
    try:
        with path.open("rb") as fh:
            value = plistlib.load(fh)
    except FileNotFoundError as exc:
        raise ValueError(f"{path.name} is missing") from exc
    except Exception as exc:
        raise ValueError(f"unreadable {path.name}: {exc}") from exc
    if not isinstance(value, dict):
        raise ValueError(f"{path.name} is not a dictionary")
    return value


def write_plist_like(path: Path, data: dict) -> None:
    """Write ``data`` back in the format the file had (binary or XML)."""
    fmt = plistlib.FMT_BINARY if path.read_bytes()[:6] == b"bplist" else plistlib.FMT_XML
    path.write_bytes(plistlib.dumps(data, fmt=fmt, sort_keys=False))


def find_app(root: Path) -> Path:
    payload = root / "Payload"
    candidates = sorted(payload.glob("*.app")) if payload.is_dir() else []
    if not candidates:
        # Some tools zip the .app without Payload/: normalise to the standard layout.
        loose = sorted(root.glob("*.app"))
        if loose:
            payload.mkdir(exist_ok=True)
            moved = payload / loose[0].name
            loose[0].rename(moved)
            candidates = [moved]
    candidates = [c for c in candidates if (c / "Info.plist").is_file()]
    if not candidates:
        raise IpaError("No app found: the IPA has no Payload/<Name>.app with an Info.plist.")
    if len(candidates) > 1:
        log.warning("IPA contains %d apps, using %s", len(candidates), candidates[0].name)
    return candidates[0]


def _kind_for(relpath: str) -> BundleKind:
    if relpath.endswith(".appex"):
        return BundleKind.EXTENSION
    top = relpath.split("/", 1)[0]
    if top == "Watch":
        return BundleKind.WATCH_APP
    if top == "AppClips":
        return BundleKind.APP_CLIP
    return BundleKind.EXTENSION


def _nested_bundle_paths(app: Path) -> list[Path]:
    """Every .appex and nested .app, at any depth (watch apps carry their own extensions)."""
    found: list[Path] = []
    for path in sorted(app.rglob("*")):
        if not path.is_dir() or path.is_symlink():
            continue
        if path.suffix in {".appex", ".app"} and path != app:
            rel_parts = path.relative_to(app).parts
            # Frameworks can contain helper apps that are not signed with a profile of their own.
            if "Frameworks" in rel_parts[:-1]:
                continue
            found.append(path)
    return found


def _read_bundle(app: Path, path: Path, kind: BundleKind) -> Bundle:
    relpath = "" if path == app else path.relative_to(app).as_posix()
    problems: list[str] = []
    try:
        info = read_plist(path / "Info.plist")
    except (OSError, ValueError) as exc:
        info = {}
        problems.append(f"Info.plist missing or unreadable ({exc})")
    executable = str(info.get("CFBundleExecutable") or "")
    bundle = Bundle(
        relpath=relpath,
        kind=kind,
        bundle_id=str(info.get("CFBundleIdentifier") or ""),
        executable=executable,
        name=str(info.get("CFBundleDisplayName") or info.get("CFBundleName") or path.stem),
        extension_point=str(
            (info.get("NSExtension") or {}).get("NSExtensionPointIdentifier")
            or (info.get("EXAppExtensionAttributes") or {}).get("EXExtensionPointIdentifier")
            or ""
        ),
        problems=problems,
    )
    if not bundle.bundle_id:
        problems.append("no CFBundleIdentifier")
    exe_path = path / executable if executable else None
    if exe_path is None or not exe_path.is_file():
        problems.append("executable missing")
        return bundle
    macho = inspect_macho(exe_path.read_bytes())
    if not macho.is_macho:
        problems.append("executable is not a 64-bit Mach-O")
    bundle.entitlements = macho.entitlements
    bundle.encrypted = macho.encrypted
    bundle.dylibs = macho.dylibs
    return bundle


def inspect_app(root: Path) -> AppInfo:
    """Inspect an unpacked IPA rooted at ``root`` (the folder that contains ``Payload/``)."""
    app = find_app(root)
    main_plist = read_plist(app / "Info.plist")
    main = _read_bundle(app, app, BundleKind.APP)
    if not main.bundle_id:
        raise IpaError("The app has no bundle identifier (CFBundleIdentifier).")
    if "executable missing" in main.problems:
        raise IpaError("The app's executable is missing from the IPA.")
    nested = [_read_bundle(app, p, _kind_for(p.relative_to(app).as_posix())) for p in _nested_bundle_paths(app)]

    injected = [d for d in main.dylibs if not d.startswith(_SYSTEM_PREFIXES)]
    all_dylib_names = {Path(d).name for b in [main, *nested] for d in b.dylibs}
    redirects = any(any(r in name for r in APP_GROUP_REDIRECTORS) for name in all_dylib_names)
    return AppInfo(
        root=root,
        app_path=app,
        name=main.name,
        bundle_id=main.bundle_id,
        version=str(main_plist.get("CFBundleShortVersionString") or main_plist.get("CFBundleVersion") or "1.0"),
        build=str(main_plist.get("CFBundleVersion") or ""),
        minimum_os=str(main_plist.get("MinimumOSVersion") or ""),
        bundles=[main, *nested],
        injected_dylibs=injected,
        redirects_app_groups=redirects,
    )
