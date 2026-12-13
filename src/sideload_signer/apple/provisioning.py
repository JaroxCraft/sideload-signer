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
import secrets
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
MANAGED_PROFILE_PREFIX = "sideload-signer"  # profiles whose name starts with this were made by us
# Apple only accepts letters, digits and spaces in an App ID's display name; anything else is replaced.
APP_ID_NAME_RE = re.compile(r"[^A-Za-z0-9 ]+")
LONGEST_APP_ID_NAME = 50
LONGEST_PROFILE_NAME = 100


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
        """Read the team and certificate details out of a .p12 file."""
        private_key, certificate, _chain = pkcs12.load_key_and_certificates(data, password.encode())
        if certificate is None or private_key is None:
            raise ValueError("The .p12 needs a certificate and private key")
        team_ids = certificate.subject.get_attributes_for_oid(x509.NameOID.ORGANIZATIONAL_UNIT_NAME)
        common_names = certificate.subject.get_attributes_for_oid(x509.NameOID.COMMON_NAME)
        if not team_ids:
            raise ValueError("The certificate has no team identifier (OU); is it an Apple signing certificate?")
        return cls(
            certificate=certificate,
            team_id=str(team_ids[0].value),
            serial_hex=format(certificate.serial_number, "X"),
            common_name=str(common_names[0].value) if common_names else "",
            expires=certificate.not_valid_after_utc,
        )


@dataclass(slots=True)
class ProvisionedBundle:
    """A bundle with its App ID and a provisioning profile, ready to be signed."""

    relpath: str
    bundle_id: str
    app_id: str  # the App ID's name, such as com.example.app.TEAMID
    apple_record_id: str  # Apple's own reference number for that App ID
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
            "app_id": self.app_id,
            "profile": self.profile_name,
            "profile_expires": self.profile_expires.isoformat(),
            "app_groups": self.app_groups,
            "created_app_id": self.created_app_id,
            "created_profile": self.created_profile,
            "enabled_capabilities": self.enabled_capabilities,
        }


def app_id_identifier(team_id: str, main_bundle_id: str, bundle_id: str) -> str:
    """The App ID Apple should know a bundle by, following the naming scheme in the module docs."""
    # Examples below use the team ID TEAM and the main app com.x.app.
    bundle_ids_already_are_app_ids = main_bundle_id.endswith("." + team_id)
    if bundle_ids_already_are_app_ids:
        # The main app is already com.x.app.TEAM: it and its extensions (com.x.app.TEAM.share) stay as they are...
        if bundle_id == main_bundle_id or bundle_id.startswith(main_bundle_id + "."):
            return bundle_id
        # ...and anything unrelated just gets the team added: com.other.thing -> com.other.thing.TEAM
        return f"{bundle_id}.{team_id}"
    if bundle_id == main_bundle_id:
        # The main app: com.x.app -> com.x.app.TEAM
        return f"{main_bundle_id}.{team_id}"
    if bundle_id.startswith(main_bundle_id + "."):
        # An extension: com.x.app.share -> com.x.app.TEAM.share
        return f"{main_bundle_id}.{team_id}.{bundle_id[len(main_bundle_id) + 1 :]}"
    # Anything unrelated: com.other.thing -> com.other.thing.TEAM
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
        """Apple's id for our signing certificate, looked up once."""
        if self._certificate_id is None:
            our_serial = _normalized_serial(self.identity.serial_hex)
            for certificate in self.client.certificates():
                if _normalized_serial(certificate["attributes"].get("serialNumber", "")) == our_serial:
                    self._certificate_id = certificate["id"]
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
        devices = {device["id"]: device["attributes"].get("name", device["id"]) for device in self.client.devices()}
        if not devices:
            raise ProvisioningError("No device is registered in the developer account.", fatal=True)
        return devices

    def provision(
        self, bundle: Bundle, main_bundle_id: str, app_name: str, device_ids: set[str], say: Callable[[str], None]
    ) -> ProvisionedBundle:
        """Ensure App ID, capabilities and an active Ad Hoc profile for ``bundle``.

        ``say`` reports short progress messages (it receives each one as text, for the job log).
        """
        identifier = app_id_identifier(self.team_id, main_bundle_id, bundle.bundle_id)
        try:
            return self._provision(bundle, identifier, app_name, device_ids, say)
        except AppStoreConnectError as exc:
            raise ProvisioningError(f"{identifier}: {exc.detail}", fatal=bundle.is_main) from exc

    def _provision(
        self, bundle: Bundle, identifier: str, app_name: str, device_ids: set[str], say: Callable[[str], None]
    ) -> ProvisionedBundle:
        """Get one part of the app ready with Apple: its App ID, its capabilities and its profile."""
        app_id, created_app_id = self._find_or_create_app_id(bundle, identifier, app_name, say)
        enabled = self._enable_missing_capabilities(bundle, app_id, identifier, created_app_id, say)
        profile, created_profile = self._find_or_create_profile(app_id, identifier, device_ids, say)
        path = self._save_profile(profile, identifier)
        info = ProfileInfo.from_file(path)
        return ProvisionedBundle(
            relpath=bundle.relpath,
            bundle_id=bundle.bundle_id,
            app_id=identifier,
            apple_record_id=app_id["id"],
            profile_path=path,
            profile_name=info.name,
            profile_expires=info.expires,
            app_groups=info.app_groups,
            created_app_id=created_app_id,
            created_profile=created_profile,
            enabled_capabilities=enabled,
        )

    def _find_or_create_app_id(
        self, bundle: Bundle, identifier: str, app_name: str, say: Callable[[str], None]
    ) -> tuple[dict, bool]:
        """The App ID, and whether it was just created."""
        app_id = self.client.find_bundle_id(identifier)
        if app_id is not None:
            return app_id, False
        label = APP_ID_NAME_RE.sub(" ", f"{app_name} {bundle.bundle_id.rsplit('.', 1)[-1]}").strip()
        say(f"Creating App ID {identifier}")
        return self.client.create_bundle_id(identifier, label[:LONGEST_APP_ID_NAME] or "Sideload"), True

    def _enable_missing_capabilities(
        self, bundle: Bundle, app_id: dict, identifier: str, created_app_id: bool, say: Callable[[str], None]
    ) -> list[str]:
        """Returns the capabilities that were switched on."""
        # Push is the reason this tool exists, so the app always gets it. Other capabilities are
        # only added to App IDs created here: changing an existing App ID invalidates the working
        # profiles of whatever else uses it.
        wanted: set[str] = {"PUSH_NOTIFICATIONS"} if bundle.is_main else set()
        if created_app_id and bundle.app_groups:
            wanted.add("APP_GROUPS")
        existing = self.client.bundle_id_capabilities(app_id["id"])
        missing = sorted(wanted - existing)
        for capability in missing:
            say(f"Enabling {capability} on {identifier}")
            self.client.enable_capability(app_id["id"], capability)
        return missing

    def _find_or_create_profile(
        self, app_id: dict, identifier: str, device_ids: set[str], say: Callable[[str], None]
    ) -> tuple[dict, bool]:
        """An active Ad Hoc profile for our certificate and every device, and whether it was just created.

        Older profiles this tool made for the same App ID are deleted afterwards.
        """
        certificate_id = self.certificate_id()
        profiles = self.client.bundle_id_profiles(app_id["id"])
        usable = [profile for profile in profiles if self._is_usable(profile, certificate_id, device_ids)]
        created_profile = False
        if usable:
            profile = max(usable, key=lambda profile: profile["attributes"].get("expirationDate", ""))
            log.debug("Reusing profile %s for %s", profile["attributes"].get("name"), identifier)
        else:
            say(f"Creating Ad Hoc profile for {identifier}")
            name = f"{MANAGED_PROFILE_PREFIX} {identifier}"[:LONGEST_PROFILE_NAME]
            args = (PROFILE_TYPE, app_id["id"], certificate_id, sorted(device_ids))
            try:
                profile = self.client.create_profile(name, *args)
            except AppStoreConnectError as exc:
                if "multiple profiles found with the name" not in exc.detail.lower():
                    raise
                # Keep the existing profiles until Apple accepts the replacement.
                suffix = f" {secrets.token_hex(6)}"
                unique_name = name[: LONGEST_PROFILE_NAME - len(suffix)] + suffix
                say(f"Apple found duplicate profile names. Retrying with {unique_name}")
                profile = self.client.create_profile(unique_name, *args)
            created_profile = True
        self._delete_stale_managed(profiles, keep=profile["id"])
        return profile, created_profile

    def _is_usable(self, profile: dict, certificate_id: str, device_ids: set[str]) -> bool:
        """An active Ad Hoc profile that includes our certificate and every registered device.

        Apple is only asked about a profile's certificates and devices when the cheaper checks pass.
        """
        attributes = profile["attributes"]
        return (
            attributes.get("profileType") == PROFILE_TYPE
            and attributes.get("profileState") == "ACTIVE"
            and certificate_id in self.client.profile_certificate_ids(profile["id"])
            and device_ids <= self.client.profile_device_ids(profile["id"])  # "<=": every device is included
        )

    def _save_profile(self, profile: dict, identifier: str) -> Path:
        """Store the profile on disk, downloading its contents if Apple did not send them along."""
        content = profile["attributes"].get("profileContent")
        if not content:
            content = self.client.get_profile(profile["id"])["attributes"]["profileContent"]
        path = self.cache_dir / f"{identifier}.mobileprovision"
        path.write_bytes(base64.b64decode(content))
        return path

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


def _normalized_serial(serial_hex: str) -> str:
    """Serial numbers are compared without leading zeros and case."""
    return serial_hex.lstrip("0").upper()
