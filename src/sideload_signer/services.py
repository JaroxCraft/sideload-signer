"""Wiring: creates every long-lived part of the app once at start-up and hands them to the web layer."""

from __future__ import annotations

import logging
import shutil
import threading
import time
from dataclasses import dataclass, field
from typing import Any

from cryptography.exceptions import UnsupportedAlgorithm

from . import __version__
from .apple import AppStoreConnectClient, Provisioner, SigningIdentity
from .config import ConfigError, Settings
from .jobs import JobStore
from .library import Library
from .pipeline import Runner
from .signing.zsign import ZSign

log = logging.getLogger(__name__)
STATUS_CACHE_SECONDS = 300  # reuse the status for 5 minutes, so not every page view asks Apple
SECONDS_PER_DAY = 86400


@dataclass
class Services:
    """Every long-lived part of the app, created once at startup.

    ``identity`` and ``provisioner`` are None until the signing certificate and Apple key are set up.
    """

    settings: Settings
    identity: SigningIdentity | None
    provisioner: Provisioner | None
    zsign: ZSign
    store: JobStore
    library: Library
    runner: Runner
    _status: dict[str, Any] = field(default_factory=dict)
    _status_at: float = 0.0
    _status_lock: threading.Lock = field(default_factory=threading.Lock)

    @classmethod
    def build(cls, settings: Settings) -> Services:
        """Read the certificate and Apple key (if set up), connect everything, and clean up after a crash."""
        settings.ensure_dirs()
        try:
            identity, provisioner = signing_services(settings)
        except ConfigError as exc:
            log.warning("Signing disabled until credentials are corrected in Settings: %s", exc)
            identity, provisioner = None, None
        zsign = ZSign(settings.zsign_path)
        store = JobStore(settings.jobs_dir)
        library = Library(settings.builds_dir, settings.keep_builds)
        runner = Runner(settings, store, library, provisioner, zsign)
        _remove_leftover_work_folders(settings, store)
        return cls(settings, identity, provisioner, zsign, store, library, runner)

    @property
    def ready(self) -> bool:
        """Whether signing is set up."""
        return self.provisioner is not None

    def configure(self, changes: dict[str, str], uploads: dict[str, bytes]) -> None:
        """Check new settings on a trial copy first; only switch the saved file and the running signer over
        when they work."""
        with self._status_lock:
            only_password = changes.keys() == {"password_hash"} and not uploads
            jobs_still_open = self.runner.busy_job or any(not job.state.finished for job in self.store.all())
            if not only_password and jobs_still_open:
                raise ConfigError("Finish or cancel pending jobs before changing settings.")
            with self.settings.update(changes, uploads) as candidate:
                if only_password:
                    identity, provisioner = self.identity, self.provisioner
                else:
                    identity, provisioner = signing_services(candidate)

            self.settings = self.runner.settings = candidate
            self.identity = identity
            self.provisioner = self.runner.provisioner = provisioner
            self.library.keep_per_app = candidate.keep_builds
            self._status.clear()

    def status(self, refresh: bool = False) -> dict[str, Any]:
        """Certificate, API and device status, cached because OCSP (Apple's online check of whether a certificate
        is still valid) and API calls are slow."""
        with self._status_lock:
            if refresh or not self._status or time.time() - self._status_at > STATUS_CACHE_SECONDS:
                self._status = self._collect_status()
                self._status_at = time.time()
            return dict(self._status)

    def _collect_status(self) -> dict[str, Any]:
        """Check the certificate, Apple's API and the free disk space, for the dashboard."""
        if not self.identity or not self.provisioner or not self.settings.cert_p12:
            return {"configured": False}
        certificate = self.zsign.check_certificate(self.settings.cert_p12, self.settings.cert_password)
        api_ok, api_error, devices = True, "", []
        try:
            devices = list(self.provisioner.device_ids().values())
        except Exception as exc:  # any failure here just means "Apple's API is not reachable"
            api_ok, api_error = False, str(exc)
        disk = shutil.disk_usage(self.settings.data_dir)
        return {
            "version": __version__,
            "zsign": self.zsign.version(),
            "certificate": {
                "name": self.identity.common_name,
                "team": self.identity.team_id,
                "expires": self.identity.expires.isoformat(),
                "days_left": (self.identity.expires.timestamp() - time.time()) // SECONDS_PER_DAY,
                "ocsp": certificate.ocsp,
                "revoked_at": certificate.revoked_at,
            },
            "api": {"ok": api_ok, "error": api_error},
            "devices": devices,
            "storage": {"library_bytes": self.library.disk_usage(), "free_bytes": disk.free, "total_bytes": disk.total},
            "checked": time.time(),
        }


def signing_services(settings: Settings) -> tuple[SigningIdentity | None, Provisioner | None]:
    """The signing identity and the Apple connection, as far as the settings allow.

    Either can be None while setup is incomplete; broken files raise a ConfigError that says what to fix.
    """
    identity = None
    if settings.cert_p12 and settings.cert_p12.is_file():
        try:
            identity = SigningIdentity.from_p12(settings.cert_p12.read_bytes(), settings.cert_password)
        except (TypeError, ValueError, UnsupportedAlgorithm) as exc:
            raise ConfigError("Check the .p12 certificate, private key and export password.") from exc
    if not settings.asc_key_file or not settings.asc_key_file.is_file():
        return identity, None
    try:
        client = AppStoreConnectClient(settings.asc_key_id, settings.asc_issuer_id, settings.asc_key_file.read_bytes())
    except (TypeError, ValueError, UnsupportedAlgorithm) as exc:
        raise ConfigError("Upload an unencrypted App Store Connect P-256 private key (.p8).") from exc
    if not identity or not settings.asc_key_id or not settings.asc_issuer_id:
        return identity, None
    return identity, Provisioner(client, identity, settings.profiles_dir)


def _remove_leftover_work_folders(settings: Settings, store: JobStore) -> None:
    """Work folders of jobs that are no longer running (after a crash or restart) are garbage."""
    unfinished_jobs = {job.id for job in store.all() if not job.state.finished}
    for folder in settings.work_dir.iterdir():
        if folder.name not in unfinished_jobs:
            shutil.rmtree(folder, ignore_errors=True)
