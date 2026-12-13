"""Settings for a running instance: saved from the web settings page, or set by environment variables.

Some short names used below: ASC is Apple's App Store Connect (the website and API we ask for
permissions), and P12 is the file that holds our signing certificate.

An environment variable always wins over the saved value and locks that setting in the web page.
Every secret can be given either directly (``NAME``) or as a path to a file (``NAME_FILE``), which is
the recommended way with Docker secrets or bind-mounted files.
"""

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

from .library import KEEP_ALL_BUILDS
from .signing.options import HIGHEST_ZIP_LEVEL

log = logging.getLogger(__name__)

DEFAULT_PUBLIC_URL = "http://localhost:8000"
DEFAULT_DATA_DIR = "/data"
DEFAULT_MAX_UPLOAD_MB = 4096
DEFAULT_ZIP_LEVEL = 6
DEFAULT_SESSION_DAYS = 30
MINIMUM_PASSWORD_LENGTH = 8
LOG_FORMATS = {"text", "json"}
TRUE_WORDS = {"1", "true", "yes", "on"}
FALSE_WORDS = {"0", "false", "no", "off"}
SETTINGS_FILE_NAME = "settings.json"

# Every environment variable we read. Any of these that is set overrides the saved settings.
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


def _read_secret(env: Mapping[str, str], name: str, default: str = "") -> str:
    """Read ``NAME_FILE`` if set, otherwise ``NAME``. Surrounding whitespace is stripped."""
    file_var = f"{name}_FILE"
    if env.get(file_var):
        path = Path(env[file_var])
        try:
            return path.read_text(encoding="utf-8").strip()
        except OSError as exc:
            raise ConfigError(f"Cannot read {file_var} ({path}): {exc.strerror}") from exc
    return env[name].strip() if name in env else default


def _read_bool(env: Mapping[str, str], name: str, default: bool) -> bool:
    """A yes/no setting; words like "true", "yes" or "1" count as yes."""
    raw = env.get(name)
    if raw is None or raw == "":
        return default
    if raw.lower() in TRUE_WORDS:
        return True
    if raw.lower() in FALSE_WORDS:
        return False
    raise ConfigError(f"{name} must be a boolean, got {raw!r}")


def _read_int(env: Mapping[str, str], name: str, default: int, minimum: int = 0) -> int:
    """A whole-number setting that may not be below ``minimum``."""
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


def _read_keep_builds(env: Mapping[str, str]) -> int:
    """How many builds to keep per app; -1 means keep all."""
    value = _read_int(env, "KEEP_BUILDS", KEEP_ALL_BUILDS, minimum=KEEP_ALL_BUILDS)
    if value == 0:
        raise ConfigError("KEEP_BUILDS must be -1 (keep all) or at least 1")
    return value


def _check_public_url(public_url: str) -> str:
    """Stop with a clear message unless the address is a plain web address; return its scheme."""
    try:
        url = urlsplit(public_url)
        _ = url.port  # reading the port fails if it is not a number
    except ValueError as exc:
        raise ConfigError("Invalid public URL") from exc
    has_extras = url.username is not None or url.query or url.fragment
    has_odd_characters = any(char.isspace() or char == "\\" for char in public_url)
    if not url.hostname or has_extras or has_odd_characters:
        raise ConfigError("Enter a public URL without credentials, query or fragment")
    if not public_url.startswith(("https://", "http://")):
        raise ConfigError("PUBLIC_URL must start with https:// (iOS only installs over trusted HTTPS)")
    return url.scheme


@dataclass(frozen=True, slots=True)
class Settings:
    """All settings of a running instance. Build it with :meth:`from_env`."""

    public_url: str
    data_dir: Path
    cert_p12: Path | None  # the signing certificate file (.p12); None until one is uploaded
    cert_password: str = field(repr=False)
    # "asc" = App Store Connect, Apple's service for managing App IDs, devices and profiles.
    asc_key_id: str
    asc_issuer_id: str
    asc_key_file: Path | None
    app_password: str = field(repr=False)
    zsign_path: str = "zsign"
    keep_builds: int = KEEP_ALL_BUILDS  # signed builds kept per app
    max_upload_mb: int = DEFAULT_MAX_UPLOAD_MB
    zip_level: int = DEFAULT_ZIP_LEVEL
    log_level: str = "INFO"
    log_format: str = "text"
    cookie_secure: bool = True
    session_days: int = DEFAULT_SESSION_DAYS

    password_hash: str = field(default="", repr=False)  # the web password, scrambled, when set in the page
    overrides: dict[str, str] = field(default_factory=dict, repr=False)  # values from environment variables
    saved: dict[str, str] = field(default_factory=dict, repr=False)  # values saved from the settings page

    @property
    def private_dir(self) -> Path:
        """Where saved settings and uploaded key files are kept, readable only by us."""
        return self.data_dir / "private"

    @property
    def locked(self) -> set[str]:
        """Settings an environment variable controls, so the settings page may not change them."""
        keys = set(self.overrides)
        for name in ("APP_PASSWORD", "CERT_P12_PASSWORD"):
            if name + "_FILE" in keys:
                keys.add(name)
        if "APP_PASSWORD" in keys:
            keys.add("password_hash")
        return keys

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None, *, default_url: str | None = None) -> Settings:
        """Combine the saved settings with any environment variables (which win)."""
        env = os.environ if env is None else env
        overrides = {key: env[key] for key in ENV_KEYS if env.get(key)}
        path = Path(overrides.get("DATA_DIR", DEFAULT_DATA_DIR)) / "private" / SETTINGS_FILE_NAME
        try:
            saved = json.loads(path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            saved = {}
        if default_url and "PUBLIC_URL" not in overrides:
            saved.setdefault("PUBLIC_URL", default_url)
        return cls.resolve(overrides, saved)

    @classmethod
    def resolve(cls, overrides: dict[str, str], saved: dict[str, str]) -> Settings:
        """Build the settings from saved values and environment overrides, using defaults for the rest."""
        env = saved | overrides
        public_url = env.get("PUBLIC_URL", DEFAULT_PUBLIC_URL).rstrip("/")
        scheme = _check_public_url(public_url)
        log_format = env.get("LOG_FORMAT", "text").lower()
        if log_format not in LOG_FORMATS:
            raise ConfigError("LOG_FORMAT must be 'text' or 'json'")
        settings = cls(
            public_url=public_url,
            data_dir=Path(env.get("DATA_DIR", DEFAULT_DATA_DIR)),
            overrides=overrides,
            saved=saved,
            password_hash=saved.get("password_hash", ""),
            cert_p12=Path(env["CERT_P12"]) if "CERT_P12" in env else None,
            cert_password=_read_secret(overrides, "CERT_P12_PASSWORD", saved.get("CERT_P12_PASSWORD", "")),
            asc_key_id=env.get("ASC_KEY_ID", ""),
            asc_issuer_id=env.get("ASC_ISSUER_ID", ""),
            asc_key_file=Path(env["ASC_KEY_FILE"]) if "ASC_KEY_FILE" in env else None,
            app_password=_read_secret(env, "APP_PASSWORD"),
            zsign_path=env.get("ZSIGN", "zsign"),
            keep_builds=_read_keep_builds(env),
            max_upload_mb=_read_int(env, "MAX_UPLOAD_MB", DEFAULT_MAX_UPLOAD_MB, minimum=1),
            zip_level=min(_read_int(env, "ZIP_LEVEL", DEFAULT_ZIP_LEVEL), HIGHEST_ZIP_LEVEL),
            log_level=env.get("LOG_LEVEL", "INFO").upper(),
            log_format=log_format,
            cookie_secure=_read_bool(env, "COOKIE_SECURE", scheme == "https"),
            session_days=_read_int(env, "SESSION_DAYS", DEFAULT_SESSION_DAYS, minimum=1),
        )
        settings.validate_files()
        return settings

    def validate_files(self) -> None:
        """Fail early, with a clear message, if a key file from the environment is missing or the password is short."""
        for label, path in (("CERT_P12", self.cert_p12), ("ASC_KEY_FILE", self.asc_key_file)):
            if label in self.locked and path and not path.is_file():
                raise ConfigError(f"{label} does not point to a readable file: {path}")
        if "APP_PASSWORD" in self.locked and len(self.app_password) < MINIMUM_PASSWORD_LENGTH:
            raise ConfigError(f"APP_PASSWORD must be at least {MINIMUM_PASSWORD_LENGTH} characters")

    @contextmanager
    def update(self, changes: dict[str, str], uploads: dict[str, bytes]) -> Iterator[Settings]:
        """Hand out the changed settings, and save them only if the caller's block finishes without an error.

        The caller checks the new signing identity inside the ``with`` block. If that fails, the newly
        uploaded files are deleted again and nothing is saved. Once saved, replaced files are removed.
        An empty upload means "remove this file".
        """
        if self.locked.intersection(changes.keys() | uploads.keys()):
            raise ConfigError("An environment variable controls this setting.")

        folder = self.private_dir
        folder.mkdir(mode=0o700, exist_ok=True)
        saved = self.saved | changes

        with ExitStack() as undo_if_failed:

            def write_new_file(content: bytes, suffix: str) -> Path:
                with tempfile.NamedTemporaryFile(dir=folder, suffix=suffix, delete=False) as file:
                    path = Path(file.name)
                    undo_if_failed.callback(path.unlink, missing_ok=True)
                    file.write(content)
                    return path

            for name, content in uploads.items():
                if content:
                    suffix = ".p12" if name == "CERT_P12" else ".p8"
                    saved[name] = str(write_new_file(content, suffix))
                else:
                    saved.pop(name, None)
                    if name == "CERT_P12":
                        saved.pop("CERT_P12_PASSWORD", None)

            yield Settings.resolve(self.overrides, saved)
            write_new_file(json.dumps(saved).encode(), ".json").replace(folder / SETTINGS_FILE_NAME)
            undo_if_failed.pop_all()  # saved: keep the new files

        for name in uploads.keys() & self.saved.keys():
            old = Path(self.saved[name])
            if old.parent == folder.resolve():  # only ever delete files we stored ourselves
                try:
                    old.unlink(missing_ok=True)
                except OSError:
                    log.warning("Could not remove previous %s from private storage", name)

    @property
    def max_upload_bytes(self) -> int:
        return self.max_upload_mb * 1_000_000  # megabytes to bytes (1 MB = 1,000,000 bytes)

    # Folders inside DATA_DIR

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
