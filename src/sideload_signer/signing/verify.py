"""Checking a signed IPA before it is offered for installation."""

from __future__ import annotations

import plistlib
import re
import zipfile
from dataclasses import asdict, dataclass, field
from pathlib import Path

from ..ipa.macho import MachOInfo, inspect_macho
from ..ipa.profile import ProfileError, ProfileInfo
from ..ipa.reader import IpaError

# The settings file of an app inside an IPA, such as "Payload/Demo.app/Info.plist".
APP_SETTINGS_FILE = r"Payload/[^/]+\.app/Info\.plist"


@dataclass(slots=True)
class BundleCheck:
    """The result of checking one signed bundle (the app or one of its extensions)."""

    relpath: str
    bundle_id: str
    app_id: str = ""
    profile_app_id: str = ""
    aps_environment: str | None = None
    first_app_group: str = ""
    # The main app's first app group, set only when this extension's first group differs and an app-group
    # redirect tweak makes that matter.
    main_app_group_if_different: str = ""
    errors: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)

    @property
    def ok(self) -> bool:
        return not self.errors


@dataclass(slots=True)
class VerifyReport:
    """The result of checking the whole signed app."""

    bundles: list[BundleCheck]

    @property
    def ok(self) -> bool:
        return bool(self.bundles) and all(check.ok for check in self.bundles)

    @property
    def failed_bundles(self) -> list[BundleCheck]:
        return [check for check in self.bundles if not check.ok]

    @property
    def warnings(self) -> list[str]:
        return [warning for check in self.bundles for warning in check.warnings]

    def to_dict(self) -> dict:
        return {"ok": self.ok, "bundles": [_saved_form(check) for check in self.bundles]}


def _saved_form(check: BundleCheck) -> dict:
    """A check as saved with the build. The saved data keeps the older name "app_group_differs_from"."""
    data = asdict(check)
    data["app_group_differs_from"] = data.pop("main_app_group_if_different")
    return data | {"ok": check.ok}


def _bundle_id_without_team(app_id: str) -> str:
    """Strip the team ID from both ends of an App ID.

    Example: ``ABCDE12345.com.vendor.app.ABCDE12345`` → ``com.vendor.app``.
    """
    team, _, rest = app_id.partition(".")
    return rest.replace("." + team, "")


def _nested_bundle_folders(names: set[str], app_folder: str) -> list[str]:
    """``.appex`` and nested ``.app`` folders inside the app (not helper bundles inside Frameworks)."""
    folders = []
    for name in sorted(names):
        is_nested_info_plist = (
            name.startswith(app_folder) and name.endswith("/Info.plist") and name != app_folder + "Info.plist"
        )
        if not is_nested_info_plist:
            continue
        folder = name[: -len("Info.plist")]
        parts = folder[len(app_folder) :].rstrip("/").split("/")
        if parts[-1].endswith((".appex", ".app")) and "Frameworks" not in parts[:-1]:
            folders.append(folder)
    return folders


def verify_signed(ipa: Path, redirects_app_groups: bool) -> VerifyReport:
    """Check every bundle of a signed IPA straight from the ZIP.

    A bundle fails when its signature and its embedded profile disagree, or when the App ID does
    not map back to the bundle's identifier (iOS refuses to install either). Differing first app
    groups are only a warning: they matter only for tweaks that redirect app groups.
    """
    with zipfile.ZipFile(ipa) as archive:
        names = set(archive.namelist())
        # The app's settings file (Info.plist), at its fixed place inside the IPA; its folder is the app's folder.
        app_folders = sorted(name[: -len("Info.plist")] for name in names if re.fullmatch(APP_SETTINGS_FILE, name))
        if not app_folders:
            raise IpaError("The signed IPA has no Payload/<Name>.app")
        app_folder = app_folders[0]

        checks: list[BundleCheck] = []
        app_first_group = ""
        for folder in [app_folder, *_nested_bundle_folders(names, app_folder)]:
            info = _read_info_plist(archive, folder)
            if info is None:
                continue
            relpath = folder[len(app_folder) :].rstrip("/")
            check = BundleCheck(relpath=relpath, bundle_id=str(info.get("CFBundleIdentifier", "")))
            executable = folder + str(info.get("CFBundleExecutable", ""))
            macho = inspect_macho(archive.read(executable)) if executable in names else None
            if macho is None or not macho.is_macho:
                check.errors.append("executable missing")
            else:
                _check_signature(check, macho, archive, folder)
                _check_push_and_app_groups(check, macho, app_first_group, redirects_app_groups)
                if not relpath:  # an empty relpath means this is the main app itself
                    app_first_group = check.first_app_group
            checks.append(check)
    return VerifyReport(checks)


def _read_info_plist(archive: zipfile.ZipFile, folder: str) -> dict | None:
    try:
        return plistlib.loads(archive.read(folder + "Info.plist"))
    except (KeyError, plistlib.InvalidFileException, ValueError):
        return None


def _check_signature(check: BundleCheck, macho: MachOInfo, archive: zipfile.ZipFile, folder: str) -> None:
    """Signature, embedded profile and bundle ID must all name the same App ID, or iOS refuses the app."""
    app_ids = {entitlements.get("application-identifier", "") for entitlements in macho.entitlements_per_slice}
    # All slices must agree on one non-empty App ID.
    if len(app_ids) != 1 or not next(iter(app_ids)):
        check.errors.append("not signed with an App ID (or the slices disagree)")
    check.app_id = next(iter(app_ids), "")
    try:
        profile = ProfileInfo.from_bytes(archive.read(folder + "embedded.mobileprovision"))
        check.profile_app_id = profile.application_identifier
    except (KeyError, ProfileError):
        check.errors.append("no provisioning profile embedded")
    if check.profile_app_id and check.app_id != check.profile_app_id:
        check.errors.append(f"signature ({check.app_id}) and profile ({check.profile_app_id}) disagree")
    if check.app_id and not _app_id_belongs_to(check.app_id, check.bundle_id):
        check.errors.append(f"App ID {check.app_id} does not belong to {check.bundle_id}")


def _app_id_belongs_to(app_id: str, bundle_id: str) -> bool:
    """Whether the App ID is one iOS accepts for this bundle identifier.

    Example: ``ABCDE12345.com.vendor.app`` belongs to ``com.vendor.app``; so does the
    team-suffixed form ``ABCDE12345.com.vendor.app.ABCDE12345`` that sideloading services use.
    """
    without_team_prefix = app_id.partition(".")[2]
    return bundle_id in (_bundle_id_without_team(app_id), without_team_prefix)


def _check_push_and_app_groups(
    check: BundleCheck, macho: MachOInfo, app_first_group: str, redirects_app_groups: bool
) -> None:
    """Check that push notifications and shared data will work for this part of the app."""
    check.aps_environment = macho.entitlements.get("aps-environment")
    groups = macho.entitlements.get("com.apple.security.application-groups") or []
    check.first_app_group = groups[0] if groups else ""
    is_main_app = not check.relpath  # an empty relpath means the main app itself
    if is_main_app:
        if check.aps_environment != "production":
            check.warnings.append("The app is not signed for production push; vendor notifications will not arrive.")
        return
    first_groups_differ = bool(check.first_app_group and app_first_group and check.first_app_group != app_first_group)
    if redirects_app_groups and first_groups_differ:
        # Not an error: the app installs and runs. The pipeline turns this into a guided fix.
        check.main_app_group_if_different = app_first_group
