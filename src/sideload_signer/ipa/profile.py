"""Reading provisioning profiles without shelling out to OpenSSL.

A ``.mobileprovision`` is a CMS (PKCS#7) signed blob whose content is a plain XML property list, so the
plist can be located directly in the DER bytes. We do not need to verify Apple's signature here:
profiles either come from Apple's API or from the app being inspected.
"""

from __future__ import annotations

import plistlib
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

PLIST_START = b"<?xml"
PLIST_END = b"</plist>"


class ProfileError(ValueError):
    """The data is not a readable provisioning profile."""


def profile_plist(data: bytes) -> dict:
    """The settings inside a provisioning profile file, which wraps them in Apple's signature."""
    start = data.find(PLIST_START)
    end = data.find(PLIST_END, start)
    if start < 0 or end < 0:
        raise ProfileError("not a provisioning profile (no embedded property list)")
    try:
        value = plistlib.loads(data[start : end + len(PLIST_END)])
    except Exception as exc:
        raise ProfileError(f"unreadable provisioning profile: {exc}") from exc
    if not isinstance(value, dict):
        raise ProfileError("unexpected provisioning profile content")
    return value


@dataclass(frozen=True, slots=True)
class ProfileInfo:
    """What we need to know about a provisioning profile: its App ID, team, expiry, devices and entitlements."""

    name: str
    uuid: str
    application_identifier: str
    team_id: str
    expires: datetime
    devices: tuple[str, ...]
    entitlements: dict

    @property
    def app_groups(self) -> list[str]:
        return list(self.entitlements.get("com.apple.security.application-groups") or [])

    @property
    def aps_environment(self) -> str | None:
        return self.entitlements.get("aps-environment")

    @classmethod
    def from_bytes(cls, data: bytes) -> ProfileInfo:
        """Read the details of a provisioning profile file."""
        plist = profile_plist(data)
        entitlements = plist.get("Entitlements") or {}
        team_id = (plist.get("TeamIdentifier") or [""])[0]
        return cls(
            name=str(plist.get("Name", "")),
            uuid=str(plist.get("UUID", "")),
            application_identifier=str(entitlements.get("application-identifier", "")),
            team_id=str(team_id),
            expires=plist.get("ExpirationDate") or datetime.min,
            devices=tuple(plist.get("ProvisionedDevices") or ()),
            entitlements=entitlements,
        )

    @classmethod
    def from_file(cls, path: Path) -> ProfileInfo:
        return cls.from_bytes(path.read_bytes())
