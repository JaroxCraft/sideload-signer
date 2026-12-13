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

# Known tweak libraries that merge all app-sharing groups (app groups) into one: the first group of each bundle.
APP_GROUP_REDIRECTORS = ("zxPluginsInject", "NoPluginsPatch")
_SYSTEM_PREFIXES = ("/System/", "/usr/lib/")
_JUNK_NAMES = {"__MACOSX", ".DS_Store"}
ZIP_UTF8_FLAG = 0x800  # the ZIP says its names are UTF-8
ANY_EXECUTE_PERMISSION = 0o111  # permission numbers are written in octal: "anyone may run this file"
EXECUTABLE_FILE_MODE = 0o755  # owner may read, write and run; everyone else may read and run
COPY_CHUNK_BYTES = 1024 * 1024

ProgressCallback = Callable[[int, int], None]


class IpaError(ValueError):
    """The upload cannot be used at all. The message is shown to the user."""


def first_text(info: dict, *keys: str, default: str = "") -> str:
    """The first of ``keys`` that has a value in a plist, as text; ``default`` if none has."""
    for key in keys:
        if info.get(key):
            return str(info[key])
    return default


# Unpacking


def _member_name(info: zipfile.ZipInfo) -> str:
    """Decode names written by tools that store UTF-8 without setting the UTF-8 flag."""
    name = info.filename
    if not info.flag_bits & ZIP_UTF8_FLAG:
        # Repair: undo the old DOS (cp437) reading of the bytes, then read them as UTF-8 instead.
        with contextlib.suppress(UnicodeEncodeError, UnicodeDecodeError):
            name = name.encode("cp437").decode("utf-8")
    return name


def _safe_target(root: Path, name: str) -> Path | None:
    """Where a ZIP member goes inside ``root``, or None if it must be skipped (unsafe path or junk)."""
    parts = PurePosixPath(name.replace("\\", "/")).parts
    if not parts:
        return None
    leaves_the_folder = parts[0] in {"/", "//"} or any(part in ("..", "") for part in parts)
    is_junk = any(part in _JUNK_NAMES for part in parts)
    if leaves_the_folder or is_junk:
        return None
    return root.joinpath(*parts)


def _review_members(archive: zipfile.ZipFile, dest: Path) -> list[zipfile.ZipInfo]:
    """The files needed to review an app: each part's settings file and program, nothing else.

    Reviewing only needs to know what is in the app, so the pictures and other resources stay packed
    until the app is actually signed. The order of files in the archive does not matter.
    """
    member_by_path = {}
    bundle_folders = set()
    for member in archive.infolist():
        path = _safe_target(dest, _member_name(member))
        if path is None:
            continue
        member_by_path[path] = member
        folder = path if member.is_dir() else path.parent
        while folder != dest:
            # Apps and extensions, but not the helper libraries bundled in a Frameworks folder.
            if folder.suffix in {".app", ".appex"} and "Frameworks" not in folder.relative_to(dest).parts:
                bundle_folders.add(folder)
            folder = folder.parent

    needed = []
    for bundle in sorted(bundle_folders):
        # Keep broken extensions visible in review even when the plist is missing.
        bundle.mkdir(parents=True, exist_ok=True)
        settings_file = member_by_path.get(bundle / "Info.plist")
        if not settings_file:
            continue
        needed.append(settings_file)
        program = _program_member(archive, settings_file, bundle, member_by_path)
        if program:
            needed.append(program)
    if any(stat.S_ISLNK(member.external_attr >> 16) for member in needed):
        return archive.infolist()  # A program that is a shortcut can depend on any other file.
    return needed


def _program_member(
    archive: zipfile.ZipFile, settings_file: zipfile.ZipInfo, bundle: Path, member_by_path: dict
) -> zipfile.ZipInfo | None:
    """The archive member holding the bundle's program, as named in its settings file."""
    try:
        settings = plistlib.loads(archive.read(settings_file))
    except Exception as exc:
        log.debug("Cannot read executable name from %s: %s", settings_file.filename, exc)
        return None
    if not isinstance(settings, dict):
        return None
    executable = settings.get("CFBundleExecutable")
    if isinstance(executable, str) and executable:
        return member_by_path.get(bundle / executable)
    return None


def extract_ipa(ipa: Path, dest: Path, progress: ProgressCallback | None = None, *, review_only: bool = False) -> int:
    """Unpack ``ipa`` into ``dest`` (which must be empty), guarding against path traversal."""
    try:
        archive = zipfile.ZipFile(ipa)
    except zipfile.BadZipFile as exc:
        raise IpaError("The upload is not an IPA (not a ZIP archive).") from exc
    with archive:
        members = _review_members(archive, dest) if review_only else archive.infolist()
        total = sum(member.file_size for member in members) or 1
        done = 0
        for info in members:
            target = _safe_target(dest, _member_name(info))
            if target is None:
                continue
            unix_mode = info.external_attr >> 16  # the file's permission bits stored in the ZIP
            if info.is_dir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            if stat.S_ISLNK(unix_mode):  # is it a shortcut (symbolic link)?
                _extract_symlink(archive, info, target, dest)
                continue
            with archive.open(info) as source, target.open("wb") as output:
                shutil.copyfileobj(source, output, COPY_CHUNK_BYTES)
            if unix_mode & ANY_EXECUTE_PERMISSION:
                target.chmod(EXECUTABLE_FILE_MODE)
            done += info.file_size
            if progress:
                progress(done, total)
        return done


def _extract_symlink(archive: zipfile.ZipFile, info: zipfile.ZipInfo, target: Path, dest: Path) -> None:
    """Recreate a symbolic link, but only if it points somewhere inside ``dest``."""
    link = archive.read(info).decode("utf-8", "replace")
    resolved = (target.parent / link).resolve()
    if dest.resolve() in resolved.parents and not target.exists():
        target.symlink_to(link)


# Reading the unpacked app


def read_plist(path: Path) -> dict:
    """A property list file (binary or XML) that must contain a dictionary; ValueError otherwise."""
    try:
        with path.open("rb") as plist_file:
            value = plistlib.load(plist_file)
    except FileNotFoundError as exc:
        raise ValueError(f"{path.name} is missing") from exc
    except Exception as exc:
        raise ValueError(f"unreadable {path.name}: {exc}") from exc
    if not isinstance(value, dict):
        raise ValueError(f"{path.name} is not a dictionary")
    return value


def write_plist_like(path: Path, data: dict) -> None:
    """Write ``data`` back in the format the file had (binary or XML)."""
    # Binary settings files start with "bplist".
    file_format = plistlib.FMT_BINARY if path.read_bytes()[:6] == b"bplist" else plistlib.FMT_XML
    path.write_bytes(plistlib.dumps(data, fmt=file_format, sort_keys=False))


def find_app(root: Path) -> Path:
    """The ``Payload/<Name>.app`` folder of an unpacked IPA."""
    payload = root / "Payload"
    candidates = sorted(payload.glob("*.app")) if payload.is_dir() else []
    if not candidates:
        candidates = _move_loose_app_into_payload(root, payload)
    candidates = [candidate for candidate in candidates if (candidate / "Info.plist").is_file()]
    if not candidates:
        raise IpaError("No app found: the IPA has no Payload/<Name>.app with an Info.plist.")
    if len(candidates) > 1:
        log.warning("IPA contains %d apps, using %s", len(candidates), candidates[0].name)
    return candidates[0]


def _move_loose_app_into_payload(root: Path, payload: Path) -> list[Path]:
    """Some tools zip the .app without Payload/: normalise to the standard layout."""
    loose = sorted(root.glob("*.app"))
    if not loose:
        return []
    payload.mkdir(exist_ok=True)
    moved = payload / loose[0].name
    loose[0].rename(moved)
    return [moved]


def _kind_for(relpath: str) -> BundleKind:
    """What kind of part a bundle is, judged by where it sits inside the app."""
    if relpath.endswith(".appex"):
        return BundleKind.EXTENSION
    top_folder = relpath.split("/", 1)[0]
    if top_folder == "Watch":
        return BundleKind.WATCH_APP
    if top_folder == "AppClips":
        return BundleKind.APP_CLIP
    return BundleKind.EXTENSION


def _nested_bundle_paths(app: Path) -> list[Path]:
    """Every .appex and nested .app, at any depth (watch apps carry their own extensions)."""
    found: list[Path] = []
    for path in sorted(app.rglob("*")):
        if not path.is_dir() or path.is_symlink():
            continue
        if path.suffix in {".appex", ".app"} and path != app:
            folders_above = path.relative_to(app).parts[:-1]
            # Frameworks can contain helper apps that are not signed with a profile of their own.
            if "Frameworks" in folders_above:
                continue
            found.append(path)
    return found


def _read_bundle(app: Path, path: Path, kind: BundleKind) -> Bundle:
    """Read one part of the app: its identity from Info.plist and what its program file says."""
    relpath = "" if path == app else path.relative_to(app).as_posix()
    problems: list[str] = []
    try:
        info = read_plist(path / "Info.plist")
    except (OSError, ValueError) as exc:
        info = {}
        problems.append(f"Info.plist missing or unreadable ({exc})")
    executable = first_text(info, "CFBundleExecutable")
    bundle = Bundle(
        relpath=relpath,
        kind=kind,
        bundle_id=first_text(info, "CFBundleIdentifier"),
        executable=executable,
        name=first_text(info, "CFBundleDisplayName", "CFBundleName", default=path.stem),
        extension_point=_extension_point(info),
        problems=problems,
    )
    if not bundle.bundle_id:
        problems.append("no CFBundleIdentifier")
    executable_path = path / executable if executable else None
    if executable_path is None or not executable_path.is_file():
        problems.append("executable missing")
        return bundle
    macho = inspect_macho(executable_path.read_bytes())
    if not macho.is_macho:
        problems.append("executable is not a 64-bit Mach-O")
    bundle.entitlements = macho.entitlements
    bundle.encrypted = macho.encrypted
    bundle.dylibs = macho.dylibs
    return bundle


def _extension_point(info: dict) -> str:
    """What kind of extension this is (widget, share sheet, ...), in the old or the new plist format."""
    old_style = (info.get("NSExtension") or {}).get("NSExtensionPointIdentifier")
    new_style = (info.get("EXAppExtensionAttributes") or {}).get("EXExtensionPointIdentifier")
    return str(old_style or new_style or "")


def _uses_app_group_redirector(bundles: list[Bundle]) -> bool:
    library_names = {Path(dylib).name for bundle in bundles for dylib in bundle.dylibs}
    return any(redirector in name for name in library_names for redirector in APP_GROUP_REDIRECTORS)


def inspect_app(root: Path) -> AppInfo:
    """Inspect an unpacked IPA rooted at ``root`` (the folder that contains ``Payload/``)."""
    app = find_app(root)
    main_plist = read_plist(app / "Info.plist")
    main = _read_bundle(app, app, BundleKind.APP)
    if not main.bundle_id:
        raise IpaError("The app has no bundle identifier (CFBundleIdentifier).")
    if "executable missing" in main.problems:
        raise IpaError("The app's executable is missing from the IPA.")
    nested = [
        _read_bundle(app, path, _kind_for(path.relative_to(app).as_posix())) for path in _nested_bundle_paths(app)
    ]
    bundles = [main, *nested]
    return AppInfo(
        root=root,
        app_path=app,
        name=main.name,
        bundle_id=main.bundle_id,
        version=first_text(main_plist, "CFBundleShortVersionString", "CFBundleVersion", default="1.0"),
        build=first_text(main_plist, "CFBundleVersion"),
        minimum_os=first_text(main_plist, "MinimumOSVersion"),
        bundles=bundles,
        injected_dylibs=[dylib for dylib in main.dylibs if not dylib.startswith(_SYSTEM_PREFIXES)],
        redirects_app_groups=_uses_app_group_redirector(bundles),
    )
