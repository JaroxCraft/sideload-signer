"""Changes made to the unpacked app before signing.

Two kinds of changes happen here:

* **Repairs** that always run, so odd IPAs still install (leftover FairPlay data, extensions whose
  bundle ID is not prefixed by the app's, bundles that can never work with an Ad Hoc profile).
* **User options** from :class:`SigningOptions` (rename, remove extensions, file sharing, ...).
"""

from __future__ import annotations

import logging
import plistlib
import re
import shutil
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

from ..ipa.model import AppInfo, Bundle, BundleKind
from ..ipa.reader import read_plist, write_plist_like
from .options import SigningOptions

log = logging.getLogger(__name__)

DISPLAY_NAME_RE = re.compile(r'("?CFBundleDisplayName"?\s*=\s*)"(?:[^"\\]|\\.)*"')
_JUNK = ("SC_Info", "iTunesMetadata.plist", "iTunesArtwork", "META-INF")


@dataclass(slots=True)
class PrepareReport:
    removed: list[str] = field(default_factory=list)  # relpaths of nested bundles removed
    renamed: dict[str, str] = field(default_factory=dict)  # old bundle id -> new bundle id
    notes: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)


def _remove_bundle(app: AppInfo, bundle: Bundle, report: PrepareReport, reason: str) -> None:
    path = app.app_path / bundle.relpath
    if path.exists():
        shutil.rmtree(path)
    report.removed.append(bundle.relpath)
    report.notes.append(f"Removed {bundle.relpath} ({reason})")
    log.info("Removed %s: %s", bundle.relpath, reason)


def _set_bundle_id(app: AppInfo, bundle: Bundle, new_id: str, report: PrepareReport) -> None:
    plist_path = app.app_path / bundle.relpath / "Info.plist"
    info = read_plist(plist_path)
    info["CFBundleIdentifier"] = new_id
    # Watch apps point back to their companion app; keep that link intact.
    if "WKCompanionAppBundleIdentifier" in info:
        info["WKCompanionAppBundleIdentifier"] = report.renamed.get(
            str(info["WKCompanionAppBundleIdentifier"]), info["WKCompanionAppBundleIdentifier"]
        )
    write_plist_like(plist_path, info)
    report.renamed[bundle.bundle_id] = new_id
    bundle.bundle_id = new_id


def _strings_replacement(value: str) -> Callable[[re.Match[str]], str]:
    """Replacement for DISPLAY_NAME_RE that writes ``value`` as an escaped .strings literal."""
    escaped = value.replace("\\", "\\\\").replace('"', '\\"')
    return lambda match: f'{match.group(1)}"{escaped}"'


def _set_display_name(app_path: Path, name: str) -> None:
    info_path = app_path / "Info.plist"
    info = read_plist(info_path)
    info["CFBundleDisplayName"] = name
    write_plist_like(info_path, info)
    # Localised names win over Info.plist, so update every InfoPlist.strings too.
    for strings in app_path.glob("*.lproj/InfoPlist.strings"):
        raw = strings.read_bytes()
        if raw.startswith(b"bplist"):
            data = plistlib.loads(raw)
            if "CFBundleDisplayName" in data or "CFBundleName" in data:
                data["CFBundleDisplayName"] = name
                strings.write_bytes(plistlib.dumps(data, fmt=plistlib.FMT_BINARY))
            continue
        encoding = "utf-16" if raw[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8"
        text = raw.decode(encoding, "replace")
        new = DISPLAY_NAME_RE.sub(_strings_replacement(name), text)
        if new != text:
            strings.write_bytes(new.encode(encoding))


def _update_main_plist(app_path: Path, changes: dict, removals: tuple[str, ...] = ()) -> None:
    info_path = app_path / "Info.plist"
    info = read_plist(info_path)
    info.update(changes)
    for key in removals:
        info.pop(key, None)
    write_plist_like(info_path, info)


def target_bundle_id(original: str, options: SigningOptions, team_id: str) -> str:
    """The app's bundle ID after applying ``options`` (unchanged by default)."""
    if options.bundle_id:
        return options.bundle_id
    if options.bundle_id_mode == "app_id" and not original.endswith("." + team_id):
        return f"{original}.{team_id}"
    return original


def prepare(app: AppInfo, options: SigningOptions, team_id: str = "") -> PrepareReport:
    """Apply repairs and user options to the unpacked app in place. Updates ``app.bundles``."""
    report = PrepareReport()

    for junk in _JUNK:
        target = app.app_path / junk
        if target.is_dir():
            shutil.rmtree(target)
        elif target.exists():
            target.unlink()

    # 1. Drop bundles that cannot or should not be signed.
    removed_paths: set[str] = set()
    for bundle in app.nested:
        if any(bundle.relpath.startswith(p + "/") for p in removed_paths):
            removed_paths.add(bundle.relpath)  # parent already removed
            continue
        reason = None
        if bundle.kind is BundleKind.WATCH_APP and options.remove_watch_apps:
            reason = "watch apps need profiles for a paired Apple Watch"
        elif bundle.kind is BundleKind.APP_CLIP and options.remove_app_clips:
            reason = "App Clips cannot be installed with an Ad Hoc profile"
        elif bundle.kind is BundleKind.EXTENSION and (
            options.remove_all_extensions or bundle.relpath in options.remove_extensions
        ):
            reason = "removed on request"
        elif bundle.problems:
            reason = "broken: " + "; ".join(bundle.problems)
            report.warnings.append(f"{bundle.relpath} was removed because it is broken ({'; '.join(bundle.problems)}).")
        elif bundle.encrypted:
            reason = "still FairPlay-encrypted"
            report.warnings.append(f"{bundle.relpath} was removed because it is still encrypted and would crash.")
        if reason:
            _remove_bundle(app, bundle, report, reason)
            removed_paths.add(bundle.relpath)
    app.bundles = [b for b in app.bundles if b.relpath not in removed_paths]

    # 2. Bundle identifiers.
    main = app.main
    old_main_id = main.bundle_id
    new_main_id = target_bundle_id(old_main_id, options, team_id)
    if new_main_id != old_main_id:
        _set_bundle_id(app, main, new_main_id, report)
        if options.bundle_id:
            report.warnings.append(
                "The bundle ID was changed. The app installs next to the original, but the vendor's push "
                "notifications will not reach it."
            )
        else:
            report.notes.append(
                f"Bundle ID set to the App ID {new_main_id} (lock screen and Handoff work, vendor push does not)"
            )
    for bundle in app.nested:
        new_id = bundle.bundle_id
        if new_id.startswith(old_main_id + "."):
            new_id = main.bundle_id + new_id[len(old_main_id) :]
        elif not new_id.startswith(main.bundle_id + "."):
            # iOS refuses extensions whose identifier is not prefixed by the app's.
            new_id = f"{main.bundle_id}.{new_id.rsplit('.', 1)[-1] or 'extension'}"
            report.notes.append(f"Renamed {bundle.relpath} to {new_id} (must be prefixed by the app's bundle ID)")
        if new_id != bundle.bundle_id:
            _set_bundle_id(app, bundle, new_id, report)
    seen: dict[str, str] = {}
    for bundle in app.nested:
        if bundle.bundle_id in seen:
            unique = f"{bundle.bundle_id}{len(seen)}"
            report.notes.append(
                f"{bundle.relpath} had the same bundle ID as {seen[bundle.bundle_id]}; renamed to {unique}"
            )
            _set_bundle_id(app, bundle, unique, report)
        seen[bundle.bundle_id] = bundle.relpath

    # 3. Other options.
    if options.display_name:
        _set_display_name(app.app_path, options.display_name)
        app.name = options.display_name
    plist_changes: dict = {}
    removals: tuple[str, ...] = ()
    if options.version:
        plist_changes["CFBundleShortVersionString"] = options.version
        app.version = options.version
    if options.minimum_os:
        plist_changes["MinimumOSVersion"] = options.minimum_os
        app.minimum_os = options.minimum_os
    if options.enable_file_sharing:
        plist_changes |= {"UIFileSharingEnabled": True, "UISupportsDocumentBrowser": True}
    if options.remove_device_restrictions:
        removals = ("UISupportedDevices",)
    if plist_changes or removals:
        _update_main_plist(app.app_path, plist_changes, removals)
    app.bundle_id = main.bundle_id
    return report
