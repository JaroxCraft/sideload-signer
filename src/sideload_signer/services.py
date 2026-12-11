"""Wiring: build every long-lived service once and hand them to the web layer."""

from __future__ import annotations

import logging
import shutil
import threading
import time
from dataclasses import dataclass, field
from typing import Any

from . import __version__
from .apple import AppStoreConnectClient, Provisioner, SigningIdentity
from .config import Settings
from .jobs import JobStore
from .library import Library, Preferences
from .pipeline import Runner
from .signing.zsign import ZSign

log = logging.getLogger(__name__)
STATUS_TTL = 300  # seconds


@dataclass
class Services:
    settings: Settings
    identity: SigningIdentity
    provisioner: Provisioner
    zsign: ZSign
    store: JobStore
    library: Library
    runner: Runner
    preferences: Preferences
    _status: dict[str, Any] = field(default_factory=dict)
    _status_at: float = 0.0
    _status_lock: threading.Lock = field(default_factory=threading.Lock)

    @classmethod
    def build(cls, settings: Settings) -> Services:
        settings.ensure_dirs()
        identity = SigningIdentity.from_p12(settings.cert_p12.read_bytes(), settings.cert_password)
        client = AppStoreConnectClient(settings.asc_key_id, settings.asc_issuer_id, settings.asc_key_file.read_bytes())
        provisioner = Provisioner(client, identity, settings.profiles_dir)
        zsign = ZSign(settings.zsign_path)
        store = JobStore(settings.jobs_dir)
        library = Library(settings.builds_dir, settings.keep_builds)
        preferences = Preferences(settings.data_dir / "preferences")
        runner = Runner(settings, store, library, provisioner, zsign, preferences)
        # Work folders of jobs that no longer exist (crash, restart) are garbage.
        known = {j.id for j in store.all() if not j.state.finished}
        for folder in settings.work_dir.iterdir():
            if folder.name not in known:
                shutil.rmtree(folder, ignore_errors=True)
        log.info(
            "Signing as %s (team %s), certificate valid until %s",
            identity.common_name,
            identity.team_id,
            identity.expires.date(),
        )
        return cls(settings, identity, provisioner, zsign, store, library, runner, preferences)

    def status(self, refresh: bool = False) -> dict[str, Any]:
        """Certificate, API and device status, cached because OCSP and API calls are slow."""
        with self._status_lock:
            if refresh or not self._status or time.time() - self._status_at > STATUS_TTL:
                self._status = self._collect_status()
                self._status_at = time.time()
            return dict(self._status)

    def _collect_status(self) -> dict[str, Any]:
        cert = self.zsign.check_certificate(self.settings.cert_p12, self.settings.cert_password)
        api_ok, api_error, devices = True, "", []
        try:
            devices = list(self.provisioner.device_ids().values())
        except Exception as exc:
            api_ok, api_error = False, str(exc)
        disk = shutil.disk_usage(self.settings.data_dir)
        return {
            "version": __version__,
            "zsign": self.zsign.version(),
            "certificate": {
                "name": self.identity.common_name,
                "team": self.identity.team_id,
                "expires": self.identity.expires.isoformat(),
                "days_left": (self.identity.expires.timestamp() - time.time()) // 86400,
                "ocsp": cert.ocsp,
                "revoked_at": cert.revoked_at,
            },
            "api": {"ok": api_ok, "error": api_error},
            "devices": devices,
            "storage": {"library_bytes": self.library.disk_usage(), "free_bytes": disk.free, "total_bytes": disk.total},
            "checked": time.time(),
        }
