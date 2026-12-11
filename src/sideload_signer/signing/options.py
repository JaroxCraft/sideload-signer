"""User-facing signing options.

Every option is optional. The defaults are chosen so that *any* IPA signs and installs: keep the
original bundle identifiers (needed for push), keep extensions, and drop only what can never work
with a personal Ad Hoc profile (watch apps, App Clips).
"""

from __future__ import annotations

import re
from dataclasses import asdict, dataclass, field, fields
from typing import Any

BUNDLE_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9.-]*[A-Za-z0-9]$")
VERSION_RE = re.compile(r"^\d+(\.\d+){0,3}$")
TWEAK_SUFFIXES = (".dylib", ".deb")
BUNDLE_ID_MODES = ("original", "app_id")
# Options remembered per app. Version and icon change with every release, attachments are per job.
REMEMBERED_FIELDS = (
    "display_name",
    "bundle_id_mode",
    "bundle_id",
    "minimum_os",
    "remove_extensions",
    "remove_all_extensions",
    "remove_watch_apps",
    "remove_app_clips",
    "inject_into_extensions",
    "remove_dylibs",
    "enable_file_sharing",
    "remove_device_restrictions",
    "zip_level",
)
ICON_SUFFIXES = (".png",)


class OptionsError(ValueError):
    """Invalid user input; the message names the offending field."""


@dataclass(slots=True)
class SigningOptions:
    # App identity
    display_name: str = ""
    # "original": keep the vendor's bundle IDs, so the vendor's push notifications arrive.
    # "app_id":   use the App ID (<bundle id>.<TEAMID>) as bundle ID, so features that look the app
    #             up by its App ID work (lock screen Now Playing, Handoff, some widgets), but the
    #             vendor's push notifications no longer reach it.
    bundle_id_mode: str = "original"
    bundle_id: str = ""  # replaces the app's bundle id; extensions are renamed along
    version: str = ""
    minimum_os: str = ""
    icon: str = ""  # uploaded PNG (file name inside the job's attachments)

    # Bundle contents
    remove_extensions: list[str] = field(default_factory=list)  # relative paths of nested bundles
    remove_all_extensions: bool = False
    remove_watch_apps: bool = True
    remove_app_clips: bool = True

    # Tweaks
    inject: list[str] = field(default_factory=list)  # uploaded .dylib/.deb file names
    inject_into_extensions: bool = False
    remove_dylibs: list[str] = field(default_factory=list)  # load commands to remove

    # Behaviour
    enable_file_sharing: bool = False
    remove_device_restrictions: bool = False
    zip_level: int | None = None  # 0 (store, fastest) .. 9 (smallest); default from settings

    @property
    def changes_bundle_id(self) -> bool:
        return bool(self.bundle_id)

    @property
    def is_default(self) -> bool:
        return self == SigningOptions()

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    def remembered(self) -> dict[str, Any]:
        """The part of the options worth reusing for the next version of the same app."""
        data = self.to_dict()
        return {k: data[k] for k in REMEMBERED_FIELDS}

    def summary(self) -> list[str]:
        """Human-readable list of non-default choices."""
        out: list[str] = []
        defaults = SigningOptions()
        labels = {
            "display_name": "Display name",
            "bundle_id_mode": "Bundle ID mode",
            "bundle_id": "Bundle ID",
            "version": "Version",
            "minimum_os": "Minimum iOS",
            "icon": "Custom icon",
            "remove_extensions": "Removed extensions",
            "remove_all_extensions": "Removed all extensions",
            "remove_watch_apps": "Remove watch apps",
            "remove_app_clips": "Remove App Clips",
            "inject": "Injected tweaks",
            "inject_into_extensions": "Inject into extensions",
            "remove_dylibs": "Removed libraries",
            "enable_file_sharing": "File sharing",
            "remove_device_restrictions": "Removed device restrictions",
            "zip_level": "Compression level",
        }
        for f in fields(self):
            value = getattr(self, f.name)
            if value != getattr(defaults, f.name):
                shown = (
                    ", ".join(value)
                    if isinstance(value, list)
                    else ("on" if value is True else "off" if value is False else value)
                )
                out.append(f"{labels.get(f.name, f.name)}: {shown}")
        return out

    @classmethod
    def from_dict(cls, data: dict[str, Any] | None) -> SigningOptions:
        data = dict(data or {})
        known = {f.name for f in fields(cls)}
        unknown = set(data) - known
        if unknown:
            raise OptionsError(f"Unknown option(s): {', '.join(sorted(unknown))}")
        opts = cls()
        for f in fields(cls):
            if f.name not in data or data[f.name] is None:
                continue
            value = data[f.name]
            default = getattr(opts, f.name)
            if isinstance(default, bool):
                if not isinstance(value, bool):
                    raise OptionsError(f"{f.name} must be true or false")
            elif isinstance(default, list):
                if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
                    raise OptionsError(f"{f.name} must be a list of strings")
                value = [v.strip() for v in value if v.strip()]
            elif f.name == "zip_level":
                if not isinstance(value, int) or not 0 <= value <= 9:
                    raise OptionsError("zip_level must be between 0 and 9")
            else:
                if not isinstance(value, str):
                    raise OptionsError(f"{f.name} must be text")
                value = value.strip()
            setattr(opts, f.name, value)
        opts.validate()
        return opts

    def validate(self) -> None:
        if self.bundle_id_mode not in BUNDLE_ID_MODES:
            raise OptionsError(f"bundle_id_mode must be one of: {', '.join(BUNDLE_ID_MODES)}")
        if self.bundle_id and self.bundle_id_mode != "original":
            raise OptionsError("Choose either a custom bundle ID or the App ID mode, not both")
        if self.bundle_id and not BUNDLE_ID_RE.match(self.bundle_id):
            raise OptionsError("bundle_id may only contain letters, digits, dots and hyphens")
        if self.version and not VERSION_RE.match(self.version):
            raise OptionsError("version must look like 1.2.3")
        if self.minimum_os and not VERSION_RE.match(self.minimum_os):
            raise OptionsError("minimum_os must look like 15.0")
        if len(self.display_name) > 64:
            raise OptionsError("display_name is too long (max. 64 characters)")
        for name in self.inject:
            if not name.lower().endswith(TWEAK_SUFFIXES):
                raise OptionsError(f"Unsupported tweak file {name!r} (use .dylib or .deb)")
        if self.icon and not self.icon.lower().endswith(ICON_SUFFIXES):
            raise OptionsError("The icon must be a PNG file")
        for value in (*self.remove_extensions, *self.inject, self.icon):
            if ".." in value or value.startswith("/"):
                raise OptionsError(f"Invalid path {value!r}")
