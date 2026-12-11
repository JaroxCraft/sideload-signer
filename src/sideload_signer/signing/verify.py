"""Checking a signed IPA before it is offered for installation."""

from __future__ import annotations

import plistlib
import re
import zipfile
from dataclasses import asdict, dataclass, field
from pathlib import Path

from ..ipa.macho import inspect_macho
from ..ipa.profile import ProfileError, ProfileInfo
from ..ipa.reader import IpaError


@dataclass(slots=True)
class BundleCheck:
    relpath: str
    bundle_id: str
    app_id: str = ""
    profile_app_id: str = ""
    aps_environment: str | None = None
    first_app_group: str = ""
    errors: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)

    @property
    def ok(self) -> bool:
        return not self.errors


@dataclass(slots=True)
class VerifyReport:
    bundles: list[BundleCheck]

    @property
    def ok(self) -> bool:
        return bool(self.bundles) and all(b.ok for b in self.bundles)

    @property
    def failed_bundles(self) -> list[BundleCheck]:
        return [b for b in self.bundles if not b.ok]

    @property
    def warnings(self) -> list[str]:
        return [w for b in self.bundles for w in b.warnings]

    def to_dict(self) -> dict:
        return {"ok": self.ok, "bundles": [asdict(b) | {"ok": b.ok} for b in self.bundles]}


def _team_free(app_id: str) -> str:
    team, _, rest = app_id.partition(".")
    return rest.replace("." + team, "")


def _nested_roots(names: set[str], app: str) -> list[str]:
    """``.appex`` and nested ``.app`` folders inside ``app`` (not helper bundles inside Frameworks)."""
    roots = []
    for name in sorted(names):
        if not name.startswith(app) or not name.endswith("/Info.plist") or name == app + "Info.plist":
            continue
        root = name[: -len("Info.plist")]
        parts = root[len(app) :].rstrip("/").split("/")
        if parts[-1].endswith((".appex", ".app")) and "Frameworks" not in parts[:-1]:
            roots.append(root)
    return roots


def verify_signed(ipa: Path, redirects_app_groups: bool) -> VerifyReport:
    """Check every bundle of a signed IPA straight from the ZIP.

    A bundle fails when its signature and its embedded profile disagree, or when the App ID does
    not map back to the bundle's identifier (iOS refuses to install either). Differing first app
    groups are only a warning: they matter only for tweaks that redirect app groups.
    """
    with zipfile.ZipFile(ipa) as archive:
        names = set(archive.namelist())
        apps = sorted(n[: -len("Info.plist")] for n in names if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", n))
        if not apps:
            raise IpaError("The signed IPA has no Payload/<Name>.app")
        app = apps[0]
        bundle_roots = [app, *_nested_roots(names, app)]

        checks: list[BundleCheck] = []
        app_first_group = ""
        for root in bundle_roots:
            relpath = root[len(app) :].rstrip("/")
            try:
                info = plistlib.loads(archive.read(root + "Info.plist"))
            except (KeyError, plistlib.InvalidFileException, ValueError):
                continue
            check = BundleCheck(relpath=relpath, bundle_id=str(info.get("CFBundleIdentifier", "")))
            exe_name = root + str(info.get("CFBundleExecutable", ""))
            macho = inspect_macho(archive.read(exe_name)) if exe_name in names else None
            if macho is None or not macho.is_macho:
                check.errors.append("executable missing")
                checks.append(check)
                continue
            app_ids = {e.get("application-identifier", "") for e in macho.entitlements_per_slice}
            if len(app_ids) != 1 or not next(iter(app_ids)):
                check.errors.append("not signed with an App ID (or the slices disagree)")
            check.app_id = next(iter(app_ids), "")
            try:
                profile = ProfileInfo.from_bytes(archive.read(root + "embedded.mobileprovision"))
                check.profile_app_id = profile.application_identifier
            except (KeyError, ProfileError):
                check.errors.append("no provisioning profile embedded")
            if check.profile_app_id and check.app_id != check.profile_app_id:
                check.errors.append(f"signature ({check.app_id}) and profile ({check.profile_app_id}) disagree")
            if check.app_id and _team_free(check.app_id) != check.bundle_id:
                check.errors.append(f"App ID {check.app_id} does not belong to {check.bundle_id}")
            check.aps_environment = macho.entitlements.get("aps-environment")
            groups = macho.entitlements.get("com.apple.security.application-groups") or []
            check.first_app_group = groups[0] if groups else ""
            if not relpath:
                app_first_group = check.first_app_group
                if check.aps_environment != "production":
                    check.warnings.append(
                        "The app is not signed for production push; vendor notifications will not arrive."
                    )
            elif (
                redirects_app_groups
                and check.first_app_group
                and app_first_group
                and check.first_app_group != app_first_group
            ):
                check.warnings.append(
                    f"{relpath} uses app group {check.first_app_group}, the app uses {app_first_group}. "
                    "This tweak redirects app groups, so the extension will not see the app's data "
                    "(for example empty notification previews). Add the app's group to this extension's "
                    "App ID in the developer portal and sign again."
                )
            checks.append(check)
    return VerifyReport(checks)
