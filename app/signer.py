"""Signing pipeline: make sure App IDs and Ad Hoc profiles exist, sign with zsign, verify, store."""
from __future__ import annotations

import base64
import json
import os
import re
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives.serialization import pkcs12

from .asc import Asc
from .ipa import Bundle, IpaInfo, profile_plist, read_ipa, verify_signed

PROFILE_PREFIX = "sideload-signer"
KEEP_BUILDS_PER_APP = 2

# Entitlement key in the input IPA -> capability to enable on App IDs this tool creates.
# (The API has no value for Communication Notifications; enable that one in the portal if wanted.)
CAPABILITY_FOR_ENTITLEMENT = {
    "com.apple.security.application-groups": "APP_GROUPS",
}


@dataclass
class Config:
    data_dir: Path
    p12_path: Path
    p12_password: str
    asc_key_id: str
    asc_issuer_id: str
    asc_key_path: Path
    public_url: str
    zsign: str = "zsign"

    @classmethod
    def from_env(cls) -> "Config":
        def secret(name: str) -> str:
            if os.environ.get(name + "_FILE"):
                return Path(os.environ[name + "_FILE"]).read_text().strip()
            return os.environ.get(name, "")
        return cls(
            data_dir=Path(os.environ.get("DATA_DIR", "/data")),
            p12_path=Path(os.environ["CERT_P12"]),
            p12_password=secret("CERT_P12_PASSWORD"),
            asc_key_id=os.environ["ASC_KEY_ID"],
            asc_issuer_id=os.environ["ASC_ISSUER_ID"],
            asc_key_path=Path(os.environ["ASC_KEY_FILE"]),
            public_url=os.environ["PUBLIC_URL"].rstrip("/"),
            zsign=os.environ.get("ZSIGN", "zsign"),
        )


@dataclass
class Job:
    id: str
    filename: str
    state: str = "wartet"          # wartet | läuft | fertig | fehler
    log: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    result: dict | None = None
    started: float = field(default_factory=time.time)

    def say(self, line: str) -> None:
        self.log.append(line)


class Signer:
    def __init__(self, cfg: Config):
        self.cfg = cfg
        self.asc = Asc(cfg.asc_key_id, cfg.asc_issuer_id, cfg.asc_key_path.read_bytes())
        self.jobs: dict[str, Job] = {}
        self.lock = threading.Lock()
        for sub in ("apps", "uploads", "profiles"):
            (cfg.data_dir / sub).mkdir(parents=True, exist_ok=True)
        _, cert, _ = pkcs12.load_key_and_certificates(cfg.p12_path.read_bytes(), cfg.p12_password.encode())
        if cert is None:
            raise ValueError("Kein Zertifikat in der .p12")
        self.cert: x509.Certificate = cert
        ou = cert.subject.get_attributes_for_oid(x509.NameOID.ORGANIZATIONAL_UNIT_NAME)
        self.team_id = str(ou[0].value) if ou else ""
        self.cert_serial = format(cert.serial_number, "X")

    # --- status ---------------------------------------------------------------

    def status(self) -> dict:
        out = {"team": self.team_id, "cert_name": self.cert.subject.rfc4514_string(),
               "cert_expires": self.cert.not_valid_after_utc.strftime("%d.%m.%Y"),
               "ocsp": "?", "devices": [], "api": "?"}
        try:
            r = subprocess.run([self.cfg.zsign, "-C", str(self.cfg.p12_path), "-p", self.cfg.p12_password],
                               capture_output=True, text=True, timeout=30)
            m = re.search(r"OCSP:\s*(.+)", r.stdout + r.stderr)
            out["ocsp"] = m.group(1).strip() if m else "unbekannt"
        except Exception as exc:  # noqa: BLE001
            out["ocsp"] = f"Prüfung fehlgeschlagen: {exc}"
        try:
            out["devices"] = [d["attributes"]["name"] for d in self.asc.devices()]
            out["api"] = "ok"
        except Exception as exc:  # noqa: BLE001
            out["api"] = str(exc)[:200]
        return out

    # --- jobs -----------------------------------------------------------------

    def submit(self, ipa_path: Path, filename: str) -> Job:
        job = Job(id=uuid.uuid4().hex[:12], filename=filename)
        self.jobs[job.id] = job
        threading.Thread(target=self._run, args=(job, ipa_path), daemon=True).start()
        return job

    def _run(self, job: Job, ipa_path: Path) -> None:
        with self.lock:
            job.state = "läuft"
            try:
                job.result = self._sign(job, ipa_path)
                job.state = "fertig"
            except Exception as exc:  # noqa: BLE001
                job.say(f"Abgebrochen: {exc}")
                job.state = "fehler"
            finally:
                ipa_path.unlink(missing_ok=True)

    # --- pipeline -------------------------------------------------------------

    def _app_id_identifier(self, info: IpaInfo, b: Bundle) -> str:
        main = info.main.bundle_id
        if b.is_main:
            return f"{main}.{self.team_id}"
        if b.bundle_id.startswith(main + "."):
            return f"{main}.{self.team_id}.{b.bundle_id[len(main) + 1:]}"
        return f"{b.bundle_id}.{self.team_id}"

    def _cert_id(self) -> str:
        for c in self.asc.certificates():
            if c["attributes"].get("serialNumber", "").upper().lstrip("0") == self.cert_serial.lstrip("0"):
                return c["id"]
        raise RuntimeError("Das Zertifikat aus der .p12 ist im Developer-Konto nicht (mehr) vorhanden – widerrufen?")

    def _ensure_profile(self, job: Job, info: IpaInfo, b: Bundle, cert_id: str, device_ids: set[str]) -> Path:
        ident = self._app_id_identifier(info, b)
        label = re.sub(r"[^A-Za-z0-9 ]", " ", f"{info.name} {b.bundle_id.rsplit('.', 1)[-1]}").strip()[:50]
        bid = self.asc.find_bundle_id(ident)
        created = bid is None
        if bid is None:
            job.say(f"App-ID {ident} wird angelegt")
            bid = self.asc.create_bundle_id(ident, label or "Sideload")
        caps = self.asc.capabilities(bid["id"])
        # Push is the point of this tool, so the app's own ID always gets it. Other capabilities are
        # only set on App IDs created here: changing an existing ID invalidates its working profiles.
        wanted = {"PUSH_NOTIFICATIONS"} if b.is_main else set()
        if created:
            wanted |= {cap for key, cap in CAPABILITY_FOR_ENTITLEMENT.items() if b.entitlements.get(key)}
        for cap in sorted(wanted - caps):
            job.say(f"{ident}: Funktion {cap} wird eingeschaltet")
            self.asc.enable_capability(bid["id"], cap)

        profiles = self.asc.profiles_for(bid["id"])
        usable = [p for p in profiles
                  if p["attributes"].get("profileState") == "ACTIVE"
                  and cert_id in p["certificate_ids"] and device_ids <= p["device_ids"]]
        if usable:
            prof = max(usable, key=lambda p: p["attributes"].get("expirationDate", ""))
        else:
            job.say(f"{ident}: neues Ad-Hoc-Profil")
            prof = self.asc.create_profile(f"{PROFILE_PREFIX} {ident}"[:100], bid["id"], cert_id, sorted(device_ids))
        for old in profiles:
            if old["id"] != prof["id"] and old["attributes"].get("name", "").startswith(PROFILE_PREFIX):
                try:
                    self.asc.delete_profile(old["id"])
                except Exception:  # noqa: BLE001
                    pass
        content = prof["attributes"].get("profileContent") or self.asc.get_profile(prof["id"])["attributes"]["profileContent"]
        path = self.cfg.data_dir / "profiles" / f"{ident}.mobileprovision"
        path.write_bytes(base64.b64decode(content))

        if b.entitlements.get("com.apple.security.application-groups") and "APP_GROUPS" in (caps | wanted):
            groups = profile_plist(path.read_bytes())["Entitlements"].get("com.apple.security.application-groups") or []
            if not groups:
                job.warnings.append(
                    f"{b.bundle_id}: Die App-ID {ident} hat noch keine App-Gruppe zugeordnet. Das geht nur im "
                    f"Developer-Portal: https://developer.apple.com/account/resources/identifiers/bundleId/edit/{bid['id']}"
                    f" → App Groups → Configure. Danach die IPA nochmals hochladen.")
        return path

    def _primary_group(self, info: IpaInfo, profiles: dict[str, Path]) -> str:
        def groups(b: Bundle) -> list[str]:
            ents = profile_plist(profiles[b.bundle_id].read_bytes())["Entitlements"]
            return ents.get("com.apple.security.application-groups") or []
        main_groups = groups(info.main)
        for g in main_groups:
            if g.startswith(f"group.{info.main.bundle_id}."):
                return g
        others = [set(groups(e)) for e in info.extensions if groups(e)]
        for g in main_groups:
            if all(g in o for o in others):
                return g
        return main_groups[0] if main_groups else ""

    def _sign(self, job: Job, ipa_path: Path) -> dict:
        info = read_ipa(str(ipa_path))
        job.say(f"{info.name} {info.version} ({info.main.bundle_id}), {len(info.extensions)} Erweiterungen")
        cert_id = self._cert_id()
        device_ids = {d["id"] for d in self.asc.devices()}
        if not device_ids:
            raise RuntimeError("Im Developer-Konto ist kein Gerät registriert.")
        profiles: dict[str, Path] = {}
        for b in info.bundles:
            profiles[b.bundle_id] = self._ensure_profile(job, info, b, cert_id, device_ids)
        job.say("Alle Profile bereit")

        primary = self._primary_group(info, profiles)
        env = dict(os.environ)
        if primary:
            env["ZSIGN_PRIMARY_GROUP_PREFIX"] = primary
            job.say(f"Gemeinsame App-Gruppe: {primary}")

        build_id = time.strftime("%Y%m%d-%H%M%S")
        out_dir = self.cfg.data_dir / "apps" / info.main.bundle_id / build_id
        out_dir.mkdir(parents=True)
        out_ipa = out_dir / "app.ipa"
        args = [self.cfg.zsign, "-f", "-z", "6", "-k", str(self.cfg.p12_path), "-p", self.cfg.p12_password,
                "-m", str(profiles[info.main.bundle_id])]
        for e in info.extensions:
            args += ["-m", str(profiles[e.bundle_id])]
        tmp = tempfile.mkdtemp(dir=self.cfg.data_dir / "uploads")
        job.say("Signiere …")
        try:
            r = subprocess.run(args + ["-t", tmp, "-o", str(out_ipa), str(ipa_path)],
                               capture_output=True, text=True, env=env, timeout=1800)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        if r.returncode != 0 or not out_ipa.exists():
            shutil.rmtree(out_dir, ignore_errors=True)
            tail = [l for l in (r.stdout + r.stderr).splitlines() if "SignFolder" not in l and "SignFile" not in l][-8:]
            raise RuntimeError("zsign fehlgeschlagen: " + " | ".join(tail))

        ok, lines = verify_signed(str(out_ipa))
        job.log += lines
        if not ok:
            shutil.rmtree(out_dir, ignore_errors=True)
            raise RuntimeError("Prüfung der Signatur fehlgeschlagen (siehe oben)")
        meta = {"name": info.name, "version": info.version, "build": info.build,
                "bundle_id": info.main.bundle_id, "build_id": build_id, "created": time.time(),
                "token": secrets.token_urlsafe(24), "source": job.filename,
                "size": out_ipa.stat().st_size, "warnings": job.warnings, "verify": lines}
        (out_dir / "meta.json").write_text(json.dumps(meta, indent=1, ensure_ascii=False))
        self._prune(info.main.bundle_id)
        job.say("Fertig")
        return meta

    # --- library --------------------------------------------------------------

    def builds(self) -> list[dict]:
        out = []
        for meta in (self.cfg.data_dir / "apps").glob("*/*/meta.json"):
            try:
                out.append(json.loads(meta.read_text()))
            except Exception:  # noqa: BLE001
                continue
        return sorted(out, key=lambda m: (m["name"].lower(), -m["created"]))

    def build_by_token(self, token: str) -> tuple[dict, Path] | None:
        for m in self.builds():
            if secrets.compare_digest(m["token"], token):
                return m, self.cfg.data_dir / "apps" / m["bundle_id"] / m["build_id"]
        return None

    def delete_build(self, bundle_id: str, build_id: str) -> None:
        d = (self.cfg.data_dir / "apps" / bundle_id / build_id).resolve()
        root = (self.cfg.data_dir / "apps").resolve()
        if root in d.parents and (d / "meta.json").exists():
            shutil.rmtree(d)

    def _prune(self, bundle_id: str) -> None:
        dirs = sorted((self.cfg.data_dir / "apps" / bundle_id).iterdir(), key=lambda p: p.name, reverse=True)
        for old in dirs[KEEP_BUILDS_PER_APP:]:
            shutil.rmtree(old, ignore_errors=True)
