"""Runtime configuration, read once from environment variables.

Every secret can be given either directly (``NAME``) or as a path to a file (``NAME_FILE``), which is
the recommended way with Docker secrets or bind-mounted files.
"""

from __future__ import annotations

import os
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path


class ConfigError(RuntimeError):
    """Raised when the configuration is missing or invalid. The message is meant for operators."""


def _get(env: Mapping[str, str], name: str, default: str | None = None) -> str:
    value = env.get(name, default)
    if value is None or value == "":
        raise ConfigError(f"Missing required setting {name}")
    return value


def _secret(env: Mapping[str, str], name: str) -> str:
    """Read ``NAME_FILE`` if set, otherwise ``NAME``. Surrounding whitespace is stripped."""
    file_var = f"{name}_FILE"
    if env.get(file_var):
        path = Path(env[file_var])
        try:
            return path.read_text(encoding="utf-8").strip()
        except OSError as exc:
            raise ConfigError(f"Cannot read {file_var} ({path}): {exc.strerror}") from exc
    return _get(env, name).strip()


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
    cert_p12: Path
    cert_password: str
    asc_key_id: str
    asc_issuer_id: str
    asc_key_file: Path
    app_password: str
    zsign_path: str = "zsign"
    keep_builds: int = -1  # signed builds kept per app; -1 keeps all
    max_upload_mb: int = 4096
    zip_level: int = 6
    log_level: str = "INFO"
    log_format: str = "text"
    cookie_secure: bool = True
    session_days: int = 30

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None) -> Settings:
        env = os.environ if env is None else env
        public_url = _get(env, "PUBLIC_URL").rstrip("/")
        if not public_url.startswith(("https://", "http://")):
            raise ConfigError("PUBLIC_URL must start with https:// (iOS only installs over trusted HTTPS)")
        log_format = env.get("LOG_FORMAT", "text").lower()
        if log_format not in {"text", "json"}:
            raise ConfigError("LOG_FORMAT must be 'text' or 'json'")
        settings = cls(
            public_url=public_url,
            data_dir=Path(env.get("DATA_DIR", "/data")),
            cert_p12=Path(_get(env, "CERT_P12")),
            cert_password=_secret(env, "CERT_P12_PASSWORD"),
            asc_key_id=_get(env, "ASC_KEY_ID"),
            asc_issuer_id=_get(env, "ASC_ISSUER_ID"),
            asc_key_file=Path(_get(env, "ASC_KEY_FILE")),
            app_password=_secret(env, "APP_PASSWORD"),
            zsign_path=env.get("ZSIGN", "zsign"),
            keep_builds=_keep_builds(env),
            max_upload_mb=_int(env, "MAX_UPLOAD_MB", 4096, minimum=1),
            zip_level=min(_int(env, "ZIP_LEVEL", 6), 9),
            log_level=env.get("LOG_LEVEL", "INFO").upper(),
            log_format=log_format,
            cookie_secure=_bool(env, "COOKIE_SECURE", True),
            session_days=_int(env, "SESSION_DAYS", 30, minimum=1),
        )
        settings.validate_files()
        return settings

    def validate_files(self) -> None:
        for label, path in (("CERT_P12", self.cert_p12), ("ASC_KEY_FILE", self.asc_key_file)):
            if not path.is_file():
                raise ConfigError(f"{label} does not point to a readable file: {path}")
        if len(self.app_password) < 8:
            raise ConfigError("APP_PASSWORD must be at least 8 characters")

    # Directory layout below DATA_DIR -----------------------------------------------------------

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
