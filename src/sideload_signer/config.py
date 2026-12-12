"""Optional environment overrides and persistent web settings."""

from __future__ import annotations

import json
import logging
import os
import tempfile
from collections.abc import Iterator, Mapping
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass, field
from pathlib import Path
from urllib.parse import urlsplit

log = logging.getLogger(__name__)

ENV_KEYS = (
    "PUBLIC_URL",
    "DATA_DIR",
    "CERT_P12",
    "CERT_P12_PASSWORD",
    "CERT_P12_PASSWORD_FILE",
    "ASC_KEY_ID",
    "ASC_ISSUER_ID",
    "ASC_KEY_FILE",
    "APP_PASSWORD",
    "APP_PASSWORD_FILE",
    "ZSIGN",
    "KEEP_BUILDS",
    "MAX_UPLOAD_MB",
    "ZIP_LEVEL",
    "LOG_LEVEL",
    "LOG_FORMAT",
    "COOKIE_SECURE",
    "SESSION_DAYS",
)


class ConfigError(RuntimeError):
    """Raised when the configuration is missing or invalid. The message is meant for operators."""


def _secret(env: Mapping[str, str], name: str, default: str = "") -> str:
    """Read ``NAME_FILE`` if set, otherwise ``NAME``. Surrounding whitespace is stripped."""
    file_var = f"{name}_FILE"
    if env.get(file_var):
        path = Path(env[file_var])
        try:
            return path.read_text(encoding="utf-8").strip()
        except OSError as exc:
            raise ConfigError(f"Cannot read {file_var} ({path}): {exc.strerror}") from exc
    return env[name].strip() if name in env else default


def _bool(env: Mapping[str, str], name: str, default: bool) -> bool:
    raw = env.get(name)
    if raw is None or raw == "":
        return default
    if raw.lower() in {"1", "true", "yes", "on"}:
        return True
    if raw.lower() in {"0", "false", "no", "off"}:
        return False
    raise ConfigError(f"{name} must be a boolean, got {raw!r}")


def _int(env: Mapping[str, str], name: str, default: int, minimum: int = 0) -> int:
    raw = env.get(name)
    if raw is None or raw == "":
        return default
    try:
        value = int(raw)
    except ValueError as exc:
        raise ConfigError(f"{name} must be an integer, got {raw!r}") from exc
    if value < minimum:
        raise ConfigError(f"{name} must be >= {minimum}")
    return value


def _keep_builds(env: Mapping[str, str]) -> int:
    value = _int(env, "KEEP_BUILDS", -1, minimum=-1)
    if value == 0:
        raise ConfigError("KEEP_BUILDS must be -1 (keep all) or at least 1")
    return value


@dataclass(frozen=True, slots=True)
class Settings:
    """All settings of a running instance. Build it with :meth:`from_env`."""

    public_url: str
    data_dir: Path
    cert_p12: Path | None
    cert_password: str = field(repr=False)
    asc_key_id: str
    asc_issuer_id: str
    asc_key_file: Path | None
    app_password: str = field(repr=False)
    zsign_path: str = "zsign"
    keep_builds: int = -1  # signed builds kept per app; -1 keeps all
    max_upload_mb: int = 4096
    zip_level: int = 6
    log_level: str = "INFO"
    log_format: str = "text"
    cookie_secure: bool = True
    session_days: int = 30

    password_hash: str = field(default="", repr=False)
    overrides: dict[str, str] = field(default_factory=dict, repr=False)
    saved: dict[str, str] = field(default_factory=dict, repr=False)

    @property
    def private_dir(self) -> Path:
        return self.data_dir / "private"

    @property
    def locked(self) -> set[str]:
        keys = set(self.overrides)
        for name in ("APP_PASSWORD", "CERT_P12_PASSWORD"):
            if name + "_FILE" in keys:
                keys.add(name)
        if "APP_PASSWORD" in keys:
            keys.add("password_hash")
        return keys

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None, *, default_url: str | None = None) -> Settings:
        env = os.environ if env is None else env
        overrides = {key: env[key] for key in ENV_KEYS if env.get(key)}
        path = Path(overrides.get("DATA_DIR", "/data")) / "private" / "settings.json"
        try:
            saved = json.loads(path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            saved = {}
        if default_url and "PUBLIC_URL" not in overrides:
            saved.setdefault("PUBLIC_URL", default_url)
        return cls.resolve(overrides, saved)

    @classmethod
    def resolve(cls, overrides: dict[str, str], saved: dict[str, str]) -> Settings:
        env = saved | overrides
        data = Path(env.get("DATA_DIR", "/data"))
        public_url = env.get("PUBLIC_URL", "http://localhost:8000").rstrip("/")
        try:
            url = urlsplit(public_url)
            _ = url.port
        except ValueError as exc:
            raise ConfigError("Invalid public URL") from exc
        if (
            not url.hostname
            or url.username is not None
            or url.query
            or url.fragment
            or any(char.isspace() or char == "\\" for char in public_url)
        ):
            raise ConfigError("Enter a public URL without credentials, query or fragment")
        if not public_url.startswith(("https://", "http://")):
            raise ConfigError("PUBLIC_URL must start with https:// (iOS only installs over trusted HTTPS)")
        log_format = env.get("LOG_FORMAT", "text").lower()
        if log_format not in {"text", "json"}:
            raise ConfigError("LOG_FORMAT must be 'text' or 'json'")
        settings = cls(
            public_url=public_url,
            data_dir=data,
            overrides=overrides,
            saved=saved,
            password_hash=saved.get("password_hash", ""),
            cert_p12=Path(env["CERT_P12"]) if "CERT_P12" in env else None,
            cert_password=_secret(overrides, "CERT_P12_PASSWORD", saved.get("CERT_P12_PASSWORD", "")),
            asc_key_id=env.get("ASC_KEY_ID", ""),
            asc_issuer_id=env.get("ASC_ISSUER_ID", ""),
            asc_key_file=Path(env["ASC_KEY_FILE"]) if "ASC_KEY_FILE" in env else None,
            app_password=_secret(env, "APP_PASSWORD"),
            zsign_path=env.get("ZSIGN", "zsign"),
            keep_builds=_keep_builds(env),
            max_upload_mb=_int(env, "MAX_UPLOAD_MB", 4096, minimum=1),
            zip_level=min(_int(env, "ZIP_LEVEL", 6), 9),
            log_level=env.get("LOG_LEVEL", "INFO").upper(),
            log_format=log_format,
            cookie_secure=_bool(env, "COOKIE_SECURE", url.scheme == "https"),
            session_days=_int(env, "SESSION_DAYS", 30, minimum=1),
        )
        settings.validate_files()
        return settings

    def validate_files(self) -> None:
        for label, path in (("CERT_P12", self.cert_p12), ("ASC_KEY_FILE", self.asc_key_file)):
            if label in self.locked and path and not path.is_file():
                raise ConfigError(f"{label} does not point to a readable file: {path}")
        if "APP_PASSWORD" in self.locked and len(self.app_password) < 8:
            raise ConfigError("APP_PASSWORD must be at least 8 characters")

    @contextmanager
    def update(self, changes: dict[str, str], uploads: dict[str, bytes]) -> Iterator[Settings]:
        """Commit only after the caller has validated the new signing identity."""
        if self.locked.intersection(changes.keys() | uploads.keys()):
            raise ConfigError("An environment variable controls this setting.")

        folder = self.private_dir
        folder.mkdir(mode=0o700, exist_ok=True)
        saved = self.saved | changes

        with ExitStack() as rollback:

            def stage(content: bytes, suffix: str) -> Path:
                with tempfile.NamedTemporaryFile(dir=folder, suffix=suffix, delete=False) as file:
                    path = Path(file.name)
                    rollback.callback(path.unlink, missing_ok=True)
                    file.write(content)
                    return path

            for name, content in uploads.items():
                if content:
                    suffix = ".p12" if name == "CERT_P12" else ".p8"
                    saved[name] = str(stage(content, suffix))
                else:
                    saved.pop(name, None)
                    if name == "CERT_P12":
                        saved.pop("CERT_P12_PASSWORD", None)

            yield Settings.resolve(self.overrides, saved)
            stage(json.dumps(saved).encode(), ".json").replace(folder / "settings.json")
            rollback.pop_all()

        for name in uploads.keys() & self.saved.keys():
            old = Path(self.saved[name])
            if old.parent == folder.resolve():
                try:
                    old.unlink(missing_ok=True)
                except OSError:
                    log.warning("Could not remove previous %s from private storage", name)

    @property
    def uploads_dir(self) -> Path:
        return self.data_dir / "uploads"

    @property
    def jobs_dir(self) -> Path:
        return self.data_dir / "jobs"

    @property
    def builds_dir(self) -> Path:
        return self.data_dir / "apps"

    @property
    def profiles_dir(self) -> Path:
        return self.data_dir / "profiles"

    @property
    def work_dir(self) -> Path:
        return self.data_dir / "work"

    def ensure_dirs(self) -> None:
        for path in (self.uploads_dir, self.jobs_dir, self.builds_dir, self.profiles_dir, self.work_dir):
            path.mkdir(parents=True, exist_ok=True)
