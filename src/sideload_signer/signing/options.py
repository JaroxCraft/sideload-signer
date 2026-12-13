"""User-facing signing options.

Every option is optional. The defaults are chosen so that *any* IPA signs and installs: keep the
original bundle identifiers (needed for push), keep extensions, and drop only what can never work
with a personal Ad Hoc profile (watch apps, App Clips).
"""

from __future__ import annotations

import re
from dataclasses import asdict, dataclass, field, fields, replace
from typing import Any

# A bundle ID: letters, digits, dots and hyphens, starting and ending with a letter or digit (com.example.app).
BUNDLE_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9.-]*[A-Za-z0-9]$")
# A version: one to four numbers separated by dots (1, 1.2, 1.2.3, 1.2.3.4).
VERSION_RE = re.compile(r"^\d+(\.\d+){0,3}$")
TWEAK_SUFFIXES = (".dylib", ".deb")
ICON_SUFFIXES = (".png",)
LONGEST_DISPLAY_NAME = 64
HIGHEST_ZIP_LEVEL = 9

# Keep the vendor's bundle IDs, so the vendor's push notifications arrive.
KEEP_ORIGINAL_BUNDLE_ID = "original"
# Use the App ID (<bundle id>.<TEAMID>) as bundle ID, so features that look the app up by its App ID
# work (lock screen Now Playing, Handoff, some widgets), but the vendor's push notifications no longer
# reach it.
USE_APP_ID_AS_BUNDLE_ID = "app_id"
BUNDLE_ID_MODES = (KEEP_ORIGINAL_BUNDLE_ID, USE_APP_ID_AS_BUNDLE_ID)

# Attachments (tweaks, icon) belong to one job; they are not carried over when a build is signed again.
JOB_ONLY_FIELDS = ("inject", "icon")

# How each option is named in the summary shown with a build.
OPTION_LABELS = {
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


class OptionsError(ValueError):
    """Invalid user input; the message names the offending field."""


@dataclass(slots=True)
class SigningOptions:
    """Everything the user can choose before signing. Saved with each build, so it can be signed again."""

    # The app's name, identity and version
    display_name: str = ""
    bundle_id_mode: str = KEEP_ORIGINAL_BUNDLE_ID  # one of BUNDLE_ID_MODES
    bundle_id: str = ""  # replaces the app's bundle id; extensions are renamed along
    version: str = ""
    minimum_os: str = ""
    icon: str = ""  # uploaded PNG (file name inside the job's attachments)

    # What to leave out of the app
    remove_extensions: list[str] = field(default_factory=list)  # relative paths of nested bundles
    remove_all_extensions: bool = False
    remove_watch_apps: bool = True
    remove_app_clips: bool = True

    # Tweaks: extra libraries loaded into the app
    inject: list[str] = field(default_factory=list)  # uploaded .dylib/.deb file names
    inject_into_extensions: bool = False
    remove_dylibs: list[str] = field(default_factory=list)  # names of libraries to remove from the app

    # Other behaviour
    enable_file_sharing: bool = False
    remove_device_restrictions: bool = False
    zip_level: int | None = None  # 0 (store, fastest) .. 9 (smallest); default from settings

    @property
    def is_default(self) -> bool:
        return self == SigningOptions()

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    def without_attachments(self) -> SigningOptions:
        """A copy without per-job attachments, for signing the same IPA again."""
        # Reset these fields to empty values of the same type (empty text, empty list).
        return replace(self, **{name: type(getattr(self, name))() for name in JOB_ONLY_FIELDS})

    def summary(self) -> list[str]:
        """Human-readable list of the choices that differ from the defaults."""
        defaults = SigningOptions()
        lines: list[str] = []
        for option in fields(self):
            value = getattr(self, option.name)
            if value != getattr(defaults, option.name):
                lines.append(f"{OPTION_LABELS.get(option.name, option.name)}: {_describe(value)}")
        return lines

    @classmethod
    def from_dict(cls, data: dict[str, Any] | None) -> SigningOptions:
        """Options from saved or submitted data. Raises :class:`OptionsError` for anything invalid."""
        data = dict(data or {})
        unknown = set(data) - {option.name for option in fields(cls)}
        if unknown:
            raise OptionsError(f"Unknown option(s): {', '.join(sorted(unknown))}")
        options = cls()
        for option in fields(cls):
            value = data.get(option.name)
            if value is None:
                continue
            default = getattr(options, option.name)
            setattr(options, option.name, _cleaned(option.name, value, default))
        options.validate()
        return options

    def validate(self) -> None:
        """Raise :class:`OptionsError` with a plain message if the choices are invalid or contradict each other."""
        if self.bundle_id_mode not in BUNDLE_ID_MODES:
            raise OptionsError(f"bundle_id_mode must be one of: {', '.join(BUNDLE_ID_MODES)}")
        if self.bundle_id and self.bundle_id_mode != KEEP_ORIGINAL_BUNDLE_ID:
            raise OptionsError("Choose either a custom bundle ID or the App ID mode, not both")
        if self.bundle_id and not BUNDLE_ID_RE.match(self.bundle_id):
            raise OptionsError("bundle_id may only contain letters, digits, dots and hyphens")
        if self.version and not VERSION_RE.match(self.version):
            raise OptionsError("version must look like 1.2.3")
        if self.minimum_os and not VERSION_RE.match(self.minimum_os):
            raise OptionsError("minimum_os must look like 15.0")
        if len(self.display_name) > LONGEST_DISPLAY_NAME:
            raise OptionsError(f"display_name is too long (max. {LONGEST_DISPLAY_NAME} characters)")
        for name in self.inject:
            if not name.lower().endswith(TWEAK_SUFFIXES):
                raise OptionsError(f"Unsupported tweak file {name!r} (use .dylib or .deb)")
        if self.icon and not self.icon.lower().endswith(ICON_SUFFIXES):
            raise OptionsError("The icon must be a PNG file")
        for path in (*self.remove_extensions, *self.inject, self.icon):
            # Refuse paths that could climb out of the job's folder or point somewhere absolute.
            if ".." in path or path.startswith("/"):
                raise OptionsError(f"Invalid path {path!r}")


def _cleaned(name: str, value: Any, default: Any) -> Any:
    """Check that ``value`` has the same kind as the option's default, and tidy it up."""
    if isinstance(default, bool):
        if not isinstance(value, bool):
            raise OptionsError(f"{name} must be true or false")
        return value
    if isinstance(default, list):
        if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
            raise OptionsError(f"{name} must be a list of strings")
        return [item.strip() for item in value if item.strip()]
    if name == "zip_level":
        if not isinstance(value, int) or not 0 <= value <= HIGHEST_ZIP_LEVEL:
            raise OptionsError(f"zip_level must be between 0 and {HIGHEST_ZIP_LEVEL}")
        return value
    if not isinstance(value, str):
        raise OptionsError(f"{name} must be text")
    return value.strip()


def _describe(value: Any) -> Any:
    """How a chosen value reads in the summary: lists joined, yes/no as on/off."""
    if isinstance(value, list):
        return ", ".join(value)
    if value is True:
        return "on"
    if value is False:
        return "off"
    return value
