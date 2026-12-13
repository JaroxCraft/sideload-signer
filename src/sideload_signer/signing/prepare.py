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
from .options import USE_APP_ID_AS_BUNDLE_ID, SigningOptions

log = logging.getLogger(__name__)

# Matches the app-name line ``CFBundleDisplayName = "..."`` in a .strings (text) file;
# group 1 is everything up to the value.
DISPLAY_NAME_RE = re.compile(r'("?CFBundleDisplayName"?\s*=\s*)"(?:[^"\\]|\\.)*"')
# Leftovers from the App Store and from packaging tools that must not be signed along.
LEFTOVER_FILES = ("SC_Info", "iTunesMetadata.plist", "iTunesArtwork", "META-INF")
# The first two bytes of a text file that tell it is written in UTF-16 (either byte order).
UTF16_BYTE_ORDER_MARKS = (b"\xff\xfe", b"\xfe\xff")


@dataclass(slots=True)
class PrepareReport:
    """What :func:`prepare` changed, for the job log and the build's "what we changed" list."""

    removed: list[str] = field(default_factory=list)  # relpaths of nested bundles removed
    renamed: dict[str, str] = field(default_factory=dict)  # old bundle id -> new bundle id
    notes: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)


def _remove_bundle(app: AppInfo, bundle: Bundle, report: PrepareReport, reason: str) -> None:
    """Delete a part of the app and note why."""
    path = app.app_path / bundle.relpath
    if path.exists():
        shutil.rmtree(path)
    report.removed.append(bundle.relpath)
    report.notes.append(f"Removed {bundle.relpath} ({reason})")
    log.info("Removed %s: %s", bundle.relpath, reason)


def _set_bundle_id(app: AppInfo, bundle: Bundle, new_id: str, report: PrepareReport) -> None:
    """Give a part of the app a new bundle ID, keeping a watch app's link to its iPhone app."""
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
    """Build the text that replaces a match of DISPLAY_NAME_RE: the same start, with ``value`` as the new name.

    Backslashes and quotes in the name are escaped so the .strings file stays valid.
    """
    escaped = value.replace("\\", "\\\\").replace('"', '\\"')
    return lambda match: f'{match.group(1)}"{escaped}"'


def _set_display_name(app_path: Path, name: str) -> None:
    _update_main_plist(app_path, {"CFBundleDisplayName": name})
    # Localised names win over Info.plist, so update every InfoPlist.strings too.
    for strings_file in app_path.glob("*.lproj/InfoPlist.strings"):
        _set_display_name_in_strings_file(strings_file, name)


def _set_display_name_in_strings_file(path: Path, name: str) -> None:
    """A .strings file is either a binary plist or text (UTF-8 or UTF-16) with ``"key" = "value";`` lines."""
    raw = path.read_bytes()
    if raw.startswith(b"bplist"):
        data = plistlib.loads(raw)
        if "CFBundleDisplayName" in data or "CFBundleName" in data:
            data["CFBundleDisplayName"] = name
            path.write_bytes(plistlib.dumps(data, fmt=plistlib.FMT_BINARY))
        return
    encoding = "utf-16" if raw[:2] in UTF16_BYTE_ORDER_MARKS else "utf-8"
    text = raw.decode(encoding, "replace")
    changed = DISPLAY_NAME_RE.sub(_strings_replacement(name), text)
    if changed != text:
        path.write_bytes(changed.encode(encoding))


def _update_main_plist(app_path: Path, changes: dict[str, object], keys_to_remove: tuple[str, ...] = ()) -> None:
    """Change and remove settings in the app's main Info.plist."""
    info_path = app_path / "Info.plist"
    info = read_plist(info_path)
    info.update(changes)
    for key in keys_to_remove:
        info.pop(key, None)
    write_plist_like(info_path, info)


def target_bundle_id(original: str, options: SigningOptions, team_id: str) -> str:
    """The app's bundle ID after applying ``options`` (unchanged by default)."""
    if options.bundle_id:
        return options.bundle_id
    if options.bundle_id_mode == USE_APP_ID_AS_BUNDLE_ID and not original.endswith("." + team_id):
        return f"{original}.{team_id}"
    return original


def prepare(app: AppInfo, options: SigningOptions, team_id: str = "") -> PrepareReport:
    """Apply repairs and user options to the unpacked app in place. Updates ``app.bundles``."""
    report = PrepareReport()
    _delete_leftover_files(app.app_path)
    _remove_unwanted_bundles(app, options, report)
    _update_bundle_ids(app, options, team_id, report)
    _apply_other_options(app, options)
    return report


def _delete_leftover_files(app_path: Path) -> None:
    """Delete files left over from earlier signing, which would get in the way."""
    for name in LEFTOVER_FILES:
        target = app_path / name
        if target.is_dir():
            shutil.rmtree(target)
        elif target.exists():
            target.unlink()


def _remove_unwanted_bundles(app: AppInfo, options: SigningOptions, report: PrepareReport) -> None:
    """Drop nested bundles that cannot or should not be signed, together with everything inside them."""
    removed_paths: set[str] = set()
    for bundle in app.nested:
        inside_removed_bundle = any(bundle.relpath.startswith(path + "/") for path in removed_paths)
        if inside_removed_bundle:
            removed_paths.add(bundle.relpath)
            continue
        reason = _reason_to_remove(bundle, options, report)
        if reason:
            _remove_bundle(app, bundle, report, reason)
            removed_paths.add(bundle.relpath)
    app.bundles = [bundle for bundle in app.bundles if bundle.relpath not in removed_paths]


def _reason_to_remove(bundle: Bundle, options: SigningOptions, report: PrepareReport) -> str | None:
    """Why ``bundle`` has to go, or None to keep it. Removals the user did not ask for add a warning."""
    if bundle.kind is BundleKind.WATCH_APP and options.remove_watch_apps:
        return "watch apps need profiles for a paired Apple Watch"
    if bundle.kind is BundleKind.APP_CLIP and options.remove_app_clips:
        return "App Clips cannot be installed with an Ad Hoc profile"
    if bundle.kind is BundleKind.EXTENSION and (
        options.remove_all_extensions or bundle.relpath in options.remove_extensions
    ):
        return "removed on request"
    if bundle.problems:
        problems = "; ".join(bundle.problems)
        report.warnings.append(f"{bundle.relpath} was removed because it is broken ({problems}).")
        return "broken: " + problems
    if bundle.encrypted:
        report.warnings.append(f"{bundle.relpath} was removed because it is still encrypted and would crash.")
        return "still FairPlay-encrypted"
    return None


def _update_bundle_ids(app: AppInfo, options: SigningOptions, team_id: str, report: PrepareReport) -> None:
    """Change the bundle IDs of the app and its parts as the settings ask."""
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
        new_id = _nested_bundle_id(bundle, old_main_id, main.bundle_id, report)
        if new_id != bundle.bundle_id:
            _set_bundle_id(app, bundle, new_id, report)
    _make_bundle_ids_unique(app, report)
    app.bundle_id = main.bundle_id


def _nested_bundle_id(bundle: Bundle, old_main_id: str, main_id: str, report: PrepareReport) -> str:
    """The bundle ID an extension needs so that it sits under the app's bundle ID."""
    if bundle.bundle_id.startswith(old_main_id + "."):
        return main_id + bundle.bundle_id[len(old_main_id) :]
    if bundle.bundle_id.startswith(main_id + "."):
        return bundle.bundle_id
    # iOS refuses extensions whose identifier is not prefixed by the app's.
    last_part = bundle.bundle_id.rsplit(".", 1)[-1] or "extension"
    new_id = f"{main_id}.{last_part}"
    report.notes.append(f"Renamed {bundle.relpath} to {new_id} (must be prefixed by the app's bundle ID)")
    return new_id


def _make_bundle_ids_unique(app: AppInfo, report: PrepareReport) -> None:
    """Rename parts that share a bundle ID, because Apple needs one ID per part."""
    relpath_by_bundle_id: dict[str, str] = {}
    for bundle in app.nested:
        if bundle.bundle_id in relpath_by_bundle_id:
            unique_id = f"{bundle.bundle_id}{len(relpath_by_bundle_id)}"
            report.notes.append(
                f"{bundle.relpath} had the same bundle ID as {relpath_by_bundle_id[bundle.bundle_id]}; "
                f"renamed to {unique_id}"
            )
            _set_bundle_id(app, bundle, unique_id, report)
        relpath_by_bundle_id[bundle.bundle_id] = bundle.relpath


def _apply_other_options(app: AppInfo, options: SigningOptions) -> None:
    """Display name, version, minimum iOS, file sharing and device restrictions."""
    if options.display_name:
        _set_display_name(app.app_path, options.display_name)
        app.name = options.display_name
    changes: dict[str, object] = {}
    keys_to_remove: tuple[str, ...] = ()
    if options.version:
        changes["CFBundleShortVersionString"] = options.version
        app.version = options.version
    if options.minimum_os:
        changes["MinimumOSVersion"] = options.minimum_os
        app.minimum_os = options.minimum_os
    if options.enable_file_sharing:
        # UIFileSharingEnabled: the app's files show up in the Files app and iTunes/Finder;
        # UISupportsDocumentBrowser: the app lets people browse its documents.
        changes |= {"UIFileSharingEnabled": True, "UISupportsDocumentBrowser": True}
    if options.remove_device_restrictions:
        keys_to_remove = ("UISupportedDevices",)  # the list of device models the app says it runs on
    if changes or keys_to_remove:
        _update_main_plist(app.app_path, changes, keys_to_remove)
