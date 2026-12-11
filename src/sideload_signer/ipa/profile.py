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

_START = b"<?xml"
_END = b"</plist>"


class ProfileError(ValueError):
    pass


def profile_plist(data: bytes) -> dict:
    start = data.find(_START)
    end = data.find(_END, start)
    if start < 0 or end < 0:
        raise ProfileError("not a provisioning profile (no embedded property list)")
    try:
        value = plistlib.loads(data[start : end + len(_END)])
    except Exception as exc:
        raise ProfileError(f"unreadable provisioning profile: {exc}") from exc
    if not isinstance(value, dict):
        raise ProfileError("unexpected provisioning profile content")
    return value


@dataclass(frozen=True, slots=True)
class ProfileInfo:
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
        plist = profile_plist(data)
        ents = plist.get("Entitlements") or {}
        team = (plist.get("TeamIdentifier") or [""])[0]
        return cls(
            name=str(plist.get("Name", "")),
            uuid=str(plist.get("UUID", "")),
            application_identifier=str(ents.get("application-identifier", "")),
            team_id=str(team),
            expires=plist.get("ExpirationDate") or datetime.min,
            devices=tuple(plist.get("ProvisionedDevices") or ()),
            entitlements=ents,
        )

    @classmethod
    def from_file(cls, path: Path) -> ProfileInfo:
        return cls.from_bytes(path.read_bytes())
