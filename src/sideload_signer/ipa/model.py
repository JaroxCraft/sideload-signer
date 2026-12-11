"""Data model of an unpacked app: the main bundle and every nested bundle that needs its own signature."""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from enum import StrEnum
from pathlib import Path


class BundleKind(StrEnum):
    APP = "app"
    EXTENSION = "extension"
    WATCH_APP = "watch_app"
    APP_CLIP = "app_clip"


@dataclass(slots=True)
class Bundle:
    """One signable bundle. ``relpath`` is relative to the main ``.app`` folder ("" for the app)."""

    relpath: str
    kind: BundleKind
    bundle_id: str
    executable: str
    name: str
    extension_point: str = ""
    entitlements: dict = field(default_factory=dict)
    encrypted: bool = False
    dylibs: list[str] = field(default_factory=list)
    problems: list[str] = field(default_factory=list)

    @property
    def is_main(self) -> bool:
        return self.kind is BundleKind.APP

    @property
    def app_groups(self) -> list[str]:
        return list(self.entitlements.get("com.apple.security.application-groups") or [])

    def to_dict(self) -> dict:
        data = asdict(self)
        data["kind"] = str(self.kind)
        data.pop("entitlements")
        data["entitlement_keys"] = sorted(self.entitlements)
        data["app_groups"] = self.app_groups
        return data


@dataclass(slots=True)
class AppInfo:
    """Everything we learned about an IPA. Paths are absolute within the job's work directory."""

    root: Path  # folder that contains ``Payload/``
    app_path: Path  # ``.../Payload/<Name>.app``
    name: str
    bundle_id: str
    version: str
    build: str
    minimum_os: str
    bundles: list[Bundle]
    injected_dylibs: list[str] = field(default_factory=list)  # non-system libraries loaded by the app
    redirects_app_groups: bool = False  # zxPluginsInject or similar present
    notes: list[str] = field(default_factory=list)

    @property
    def main(self) -> Bundle:
        return self.bundles[0]

    @property
    def nested(self) -> list[Bundle]:
        return self.bundles[1:]

    def bundle(self, relpath: str) -> Bundle | None:
        return next((b for b in self.bundles if b.relpath == relpath), None)

    def to_dict(self) -> dict:
        return {
            "name": self.name,
            "bundle_id": self.bundle_id,
            "version": self.version,
            "build": self.build,
            "minimum_os": self.minimum_os,
            "bundles": [b.to_dict() for b in self.bundles],
            "injected_dylibs": self.injected_dylibs,
            "redirects_app_groups": self.redirects_app_groups,
            "notes": self.notes,
        }
