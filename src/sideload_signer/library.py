"""Signed builds and how they are stored.

Layout: ``<DATA_DIR>/apps/<bundle id>/<build id>/{app.ipa, meta.json, icon.png}``. The install token
in ``meta.json`` is the only secret needed to install a build, because iOS fetches the manifest and
the IPA without any session.
"""

from __future__ import annotations

import json
import logging
import secrets
import shutil
import threading
import time
from collections.abc import Iterable
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path
from typing import Any

log = logging.getLogger(__name__)
SCHEMA = 2  # format version of the saved details file (meta.json)
KEEP_ALL_BUILDS = -1


def _new_install_token() -> str:
    return secrets.token_urlsafe(24)


@dataclass(slots=True)
class Build:
    """One signed app, ready to install: what it is, how it was signed, and its secret install token."""

    build_id: str
    bundle_id: str
    name: str
    version: str
    build: str = ""  # the app's build number (CFBundleVersion)
    created: float = field(default_factory=time.time)
    token: str = field(default_factory=_new_install_token)
    size: int = 0
    job_id: str = ""
    source: str = ""
    original_bundle_id: str = ""
    minimum_os: str = ""
    options: list[str] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    changes: list[str] = field(default_factory=list)
    provisioning: list[dict[str, Any]] = field(default_factory=list)
    verify: dict[str, Any] = field(default_factory=dict)
    profile_expires: str = ""
    signing_seconds: float = 0.0
    has_icon: bool = False
    has_source: bool = False  # the uploaded IPA is kept with the newest build for "Sign again"
    fixes: list[dict[str, Any]] = field(default_factory=list)
    signing_options: dict[str, Any] = field(default_factory=dict)
    schema: int = SCHEMA

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> Build:
        if data.get("schema") != SCHEMA:
            data = _migrate_v1(data)
        known_fields = {known.name for known in fields(cls)}
        return cls(**{key: value for key, value in data.items() if key in known_fields})


def _migrate_v1(data: dict[str, Any]) -> dict[str, Any]:
    """Version 1 stored ``verify`` as a list of German text lines and had fewer fields."""
    lines = data.get("verify") if isinstance(data.get("verify"), list) else []
    return {
        "build_id": data.get("build_id", ""),
        "bundle_id": data.get("bundle_id", ""),
        "name": data.get("name", "?"),
        "version": data.get("version", ""),
        "build": data.get("build", ""),
        "created": data.get("created", time.time()),
        "token": data.get("token", _new_install_token()),
        "size": data.get("size", 0),
        "source": data.get("source", ""),
        "warnings": data.get("warnings", []),
        "verify": {"ok": True, "legacy_lines": lines},
        "schema": SCHEMA,
    }


class Library:
    """The folder of finished, signed apps. Old builds beyond the keep limit are deleted."""

    def __init__(self, root: Path, keep_per_app: int = KEEP_ALL_BUILDS):
        """``keep_per_app`` limits the builds kept per app; ``KEEP_ALL_BUILDS`` keeps all of them."""
        self.root = root
        self.keep_per_app = keep_per_app
        self._lock = threading.Lock()

    def folder(self, build: Build) -> Path:
        return self.root / build.bundle_id / build.build_id

    def ipa_path(self, build: Build) -> Path:
        return self.folder(build) / "app.ipa"

    def icon_path(self, build: Build) -> Path:
        return self.folder(build) / "icon.png"

    def source_path(self, build: Build) -> Path:
        return self.folder(build) / "source.ipa"

    def add(self, build: Build, ipa: Path, icon: Path | None, source: Path | None = None) -> Build:
        """Put a newly signed app into the library, then delete builds beyond the keep limit."""
        folder = self.folder(build)
        folder.mkdir(parents=True, exist_ok=False)
        shutil.move(str(ipa), folder / "app.ipa")
        build.size = (folder / "app.ipa").stat().st_size
        if icon and icon.is_file():
            shutil.copyfile(icon, folder / "icon.png")
            build.has_icon = True
        if source and source.is_file():
            self._forget_older_sources(build.bundle_id)
            shutil.move(str(source), self.source_path(build))
            build.has_source = True
        self._write(build)
        self._prune(build.bundle_id)
        return build

    def _forget_older_sources(self, bundle_id: str) -> None:
        """Only the newest build of an app keeps its original IPA, to save space."""
        for older in self.builds_of(bundle_id):
            if older.has_source:
                self.source_path(older).unlink(missing_ok=True)
                older.has_source = False
                self._write(older)

    def _write(self, build: Build) -> None:
        """Save the build's details; write a temporary file first so a crash never leaves half a file."""
        path = self.folder(build) / "meta.json"
        temporary = path.with_suffix(".tmp")
        temporary.write_text(json.dumps(build.to_dict(), indent=1, ensure_ascii=False))
        temporary.replace(path)

    def all(self) -> list[Build]:
        """Every build, sorted by app name and then newest first."""
        builds = _read_builds(self.root.glob("*/*/meta.json"))
        return sorted(builds, key=lambda build: (build.name.lower(), -build.created))

    def builds_of(self, bundle_id: str) -> list[Build]:
        """All builds of one app, newest first."""
        return _newest_first(build for build in self.all() if build.bundle_id == bundle_id)

    def latest_per_app(self) -> list[tuple[Build, list[Build]]]:
        """``(newest build, older builds)`` per bundle id, ordered by app name."""
        builds_by_app: dict[str, list[Build]] = {}
        for build in self.all():
            builds_by_app.setdefault(build.bundle_id, []).append(build)
        apps = []
        for builds in builds_by_app.values():
            newest, *older = _newest_first(builds)
            apps.append((newest, older))
        return sorted(apps, key=lambda app: app[0].name.lower())

    def get(self, build_id: str) -> Build | None:
        """The build with this id, or None."""
        return next((build for build in self.all() if build.build_id == build_id), None)

    def by_token(self, token: str) -> Build | None:
        """The build that this install token belongs to, or None. Compared in constant time."""
        for build in self.all():
            if secrets.compare_digest(build.token, token):
                return build
        return None

    def delete(self, build_id: str) -> bool:
        build = self.get(build_id)
        return build is not None and self._remove(build)

    def _remove(self, build: Build) -> bool:
        """Delete the build's folder, and the app's folder once it is empty. Never leaves the library."""
        folder = self.folder(build).resolve()
        if self.root.resolve() not in folder.parents:
            return False
        shutil.rmtree(folder, ignore_errors=True)
        app_folder = folder.parent
        if app_folder.is_dir() and not any(app_folder.iterdir()):
            app_folder.rmdir()
        log.info("Deleted build %s", build.build_id)
        return True

    def _prune(self, bundle_id: str) -> None:
        """Delete the oldest builds of an app beyond the keep limit."""
        if self.keep_per_app < 0:  # KEEP_ALL_BUILDS
            return
        with self._lock:
            for old in self.builds_of(bundle_id)[self.keep_per_app :]:
                self._remove(old)

    def disk_usage(self) -> int:
        return sum(ipa.stat().st_size for ipa in self.root.rglob("app.ipa"))

    @staticmethod
    def new_build_id() -> str:
        """A fresh name for a build: the date and time plus a few random characters."""
        return time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(2)


def _read_builds(meta_files: Iterable[Path]) -> list[Build]:
    """The builds whose details files are given; unreadable ones are skipped with a warning."""
    builds = []
    for meta in meta_files:
        try:
            build = Build.from_dict(json.loads(meta.read_text()))
        except (ValueError, TypeError) as exc:
            log.warning("Skipping unreadable build %s: %s", meta.parent, exc)
            continue
        if not build.build_id:
            build.build_id = meta.parent.name
        builds.append(build)
    return builds


def _newest_first(builds: Iterable[Build]) -> list[Build]:
    return sorted(builds, key=lambda build: -build.created)
