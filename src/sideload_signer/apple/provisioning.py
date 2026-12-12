"""Make sure every bundle of an app has an explicit App ID and a usable Ad Hoc profile.

App ID naming follows Sideloadly's scheme so App IDs it created earlier are reused:

* app:        ``<bundle id>.<TEAMID>``
* extension:  ``<app bundle id>.<TEAMID>.<extension suffix>``

The original bundle identifiers stay in ``Info.plist`` (that is what the vendor's push server
addresses); only the signature carries the App ID above. The patched zsign maps profiles back to
bundles by removing the team segments.
"""

from __future__ import annotations

import base64
import logging
import re
from collections.abc import Callable
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives.serialization import pkcs12

from ..ipa.model import Bundle
from ..ipa.profile import ProfileInfo
from .api import AppStoreConnectClient, AppStoreConnectError

log = logging.getLogger(__name__)

PROFILE_TYPE = "IOS_APP_ADHOC"
MANAGED_PROFILE_PREFIX = "sideload-signer"
APP_ID_NAME_RE = re.compile(r"[^A-Za-z0-9 ]+")


class ProvisioningError(RuntimeError):
    """Provisioning failed for one bundle. ``fatal`` means the app as a whole cannot be signed."""

    def __init__(self, message: str, fatal: bool = False):
        super().__init__(message)
        self.fatal = fatal


@dataclass(frozen=True, slots=True)
class SigningIdentity:
    """The Apple Distribution certificate from the ``.p12``."""

    certificate: x509.Certificate
    team_id: str
    serial_hex: str
    common_name: str
    expires: datetime

    @classmethod
    def from_p12(cls, data: bytes, password: str) -> SigningIdentity:
        _key, cert, _chain = pkcs12.load_key_and_certificates(data, password.encode())
        if cert is None or _key is None:
            raise ValueError("The .p12 needs a certificate and private key")
        ou = cert.subject.get_attributes_for_oid(x509.NameOID.ORGANIZATIONAL_UNIT_NAME)
        cn = cert.subject.get_attributes_for_oid(x509.NameOID.COMMON_NAME)
        if not ou:
            raise ValueError("The certificate has no team identifier (OU); is it an Apple signing certificate?")
        return cls(
            certificate=cert,
            team_id=str(ou[0].value),
            serial_hex=format(cert.serial_number, "X"),
            common_name=str(cn[0].value) if cn else "",
            expires=cert.not_valid_after_utc,
        )


@dataclass(slots=True)
class ProvisionedBundle:
    relpath: str
    bundle_id: str
    app_id_identifier: str
    app_id_resource: str
    profile_path: Path
    profile_name: str
    profile_expires: datetime
    app_groups: list[str]
    created_app_id: bool = False
    created_profile: bool = False
    enabled_capabilities: list[str] = field(default_factory=list)

    def to_dict(self) -> dict:
        return {
            "relpath": self.relpath,
            "bundle_id": self.bundle_id,
            "app_id": self.app_id_identifier,
            "profile": self.profile_name,
            "profile_expires": self.profile_expires.isoformat(),
            "app_groups": self.app_groups,
            "created_app_id": self.created_app_id,
            "created_profile": self.created_profile,
            "enabled_capabilities": self.enabled_capabilities,
        }


def app_id_identifier(team_id: str, main_bundle_id: str, bundle_id: str) -> str:
    if main_bundle_id.endswith("." + team_id):
        # "App ID mode": the bundle IDs already are App IDs.
        if bundle_id == main_bundle_id or bundle_id.startswith(main_bundle_id + "."):
            return bundle_id
        return f"{bundle_id}.{team_id}"
    if bundle_id == main_bundle_id:
        return f"{main_bundle_id}.{team_id}"
    if bundle_id.startswith(main_bundle_id + "."):
        return f"{main_bundle_id}.{team_id}.{bundle_id[len(main_bundle_id) + 1 :]}"
    return f"{bundle_id}.{team_id}"


class Provisioner:
    """Provisioning against one developer account. Not thread-safe; the job runner is sequential."""

    def __init__(self, client: AppStoreConnectClient, identity: SigningIdentity, cache_dir: Path):
        self.client = client
        self.identity = identity
        self.cache_dir = cache_dir
        self._certificate_id: str | None = None

    @property
    def team_id(self) -> str:
        return self.identity.team_id

    def certificate_id(self) -> str:
        if self._certificate_id is None:
            wanted = self.identity.serial_hex.lstrip("0").upper()
            for cert in self.client.certificates():
                if cert["attributes"].get("serialNumber", "").lstrip("0").upper() == wanted:
                    self._certificate_id = cert["id"]
                    break
            else:
                raise ProvisioningError(
                    "The signing certificate is not in the developer account anymore (revoked or deleted). "
                    "Create a new Apple Distribution certificate and replace the .p12.",
                    fatal=True,
                )
        return self._certificate_id

    def device_ids(self) -> dict[str, str]:
        """Enabled devices as ``{resource id: name}``."""
        devices = {d["id"]: d["attributes"].get("name", d["id"]) for d in self.client.devices()}
        if not devices:
            raise ProvisioningError("No device is registered in the developer account.", fatal=True)
        return devices

    def provision(
        self, bundle: Bundle, main_bundle_id: str, app_name: str, device_ids: set[str], say: Callable[[str], None]
    ) -> ProvisionedBundle:
        """Ensure App ID, capabilities and an active Ad Hoc profile for ``bundle``."""
        ident = app_id_identifier(self.team_id, main_bundle_id, bundle.bundle_id)
        try:
            return self._provision(bundle, ident, app_name, device_ids, say)
        except AppStoreConnectError as exc:
            raise ProvisioningError(f"{ident}: {exc.detail}", fatal=bundle.is_main) from exc

    def _provision(
        self, bundle: Bundle, ident: str, app_name: str, device_ids: set[str], say: Callable[[str], None]
    ) -> ProvisionedBundle:
        created_app_id = False
        app_id = self.client.find_bundle_id(ident)
        if app_id is None:
            label = APP_ID_NAME_RE.sub(" ", f"{app_name} {bundle.bundle_id.rsplit('.', 1)[-1]}").strip()
            say(f"Creating App ID {ident}")
            app_id = self.client.create_bundle_id(ident, label[:50] or "Sideload")
            created_app_id = True

        # Push is the reason this tool exists, so the app always gets it. Other capabilities are
        # only added to App IDs created here: changing an existing App ID invalidates the working
        # profiles of whatever else uses it.
        wanted: set[str] = {"PUSH_NOTIFICATIONS"} if bundle.is_main else set()
        if created_app_id and bundle.app_groups:
            wanted.add("APP_GROUPS")
        existing = self.client.bundle_id_capabilities(app_id["id"])
        enabled = sorted(wanted - existing)
        for capability in enabled:
            say(f"Enabling {capability} on {ident}")
            self.client.enable_capability(app_id["id"], capability)

        cert_id = self.certificate_id()
        profiles = self.client.bundle_id_profiles(app_id["id"])
        usable = [
            p
            for p in profiles
            if p["attributes"].get("profileType") == PROFILE_TYPE
            and p["attributes"].get("profileState") == "ACTIVE"
            and cert_id in p["_certificate_ids"]
            and device_ids <= p["_device_ids"]
        ]
        created_profile = False
        if usable:
            profile = max(usable, key=lambda p: p["attributes"].get("expirationDate", ""))
            log.debug("Reusing profile %s for %s", profile["attributes"].get("name"), ident)
        else:
            say(f"Creating Ad Hoc profile for {ident}")
            name = f"{MANAGED_PROFILE_PREFIX} {ident}"[:100]
            profile = self.client.create_profile(name, PROFILE_TYPE, app_id["id"], cert_id, sorted(device_ids))
            created_profile = True
        self._delete_stale_managed(profiles, keep=profile["id"])

        content = profile["attributes"].get("profileContent")
        if not content:
            content = self.client.get_profile(profile["id"])["attributes"]["profileContent"]
        path = self.cache_dir / f"{ident}.mobileprovision"
        path.write_bytes(base64.b64decode(content))
        info = ProfileInfo.from_file(path)
        return ProvisionedBundle(
            relpath=bundle.relpath,
            bundle_id=bundle.bundle_id,
            app_id_identifier=ident,
            app_id_resource=app_id["id"],
            profile_path=path,
            profile_name=info.name,
            profile_expires=info.expires,
            app_groups=info.app_groups,
            created_app_id=created_app_id,
            created_profile=created_profile,
            enabled_capabilities=enabled,
        )

    def _delete_stale_managed(self, profiles: list[dict], keep: str) -> None:
        """Remove older profiles this tool created for the same App ID (never touch others)."""
        for profile in profiles:
            name = profile["attributes"].get("name", "")
            if profile["id"] != keep and name.startswith(MANAGED_PROFILE_PREFIX):
                try:
                    self.client.delete_profile(profile["id"])
                    log.info("Deleted outdated profile %s", name)
                except AppStoreConnectError as exc:
                    log.warning("Could not delete outdated profile %s: %s", name, exc)

    @staticmethod
    def portal_link(app_id_resource: str) -> str:
        return f"https://developer.apple.com/account/resources/identifiers/bundleId/edit/{app_id_resource}"
