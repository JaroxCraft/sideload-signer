"""Data model of an unpacked app: the main bundle and every nested bundle that needs its own signature.

Words used throughout this code:

- **IPA**: the file an iPhone app comes in; a ZIP archive with the app inside a ``Payload`` folder.
- **Bundle**: a folder that iOS treats as one unit with its own name and signature: the app itself,
  and parts inside it such as extensions (widgets, share sheets), a watch app or an App Clip.
- **relpath**: where a bundle sits inside the app folder, such as ``PlugIns/Widget.appex``; an empty
  relpath means the app itself.
- **Bundle ID**: the unique name of a bundle on iOS, such as ``com.example.app``.
- **App ID**: the same kind of name as registered with Apple for a developer team; this tool registers
  one App ID per bundle.
- **Info.plist**: each bundle's settings file. A **plist** is Apple's settings-file format.
- **Entitlements**: the special permissions baked into a bundle's signature, such as push notifications
  or app groups.
- **App group**: shared storage that lets an app and its extensions see the same data.
- **Provisioning profile**: Apple's permission slip that says which app may run on which devices,
  signed with which certificate. **Ad Hoc** profiles cover a list of registered devices.
- **dylib**: a library file of code that a program loads when it starts. **Tweaks** are dylibs that
  add features to an app.
- **zsign**: the program that does the actual signing.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from enum import StrEnum
from pathlib import Path


class BundleKind(StrEnum):
    """What a bundle is: the app itself, an extension (widget, share sheet, ...), a watch app or an App Clip."""

    APP = "app"
    EXTENSION = "extension"
    WATCH_APP = "watch_app"
    APP_CLIP = "app_clip"


@dataclass(slots=True)
class Bundle:
    """One signable bundle. ``relpath`` is the bundle's folder inside the app, such as
    ``PlugIns/Widget.appex``; it is empty ("") for the app itself."""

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
        return next((bundle for bundle in self.bundles if bundle.relpath == relpath), None)

    def to_dict(self) -> dict:
        return {
            "name": self.name,
            "bundle_id": self.bundle_id,
            "version": self.version,
            "build": self.build,
            "minimum_os": self.minimum_os,
            "bundles": [bundle.to_dict() for bundle in self.bundles],
            "injected_dylibs": self.injected_dylibs,
            "redirects_app_groups": self.redirects_app_groups,
            "notes": self.notes,
        }
