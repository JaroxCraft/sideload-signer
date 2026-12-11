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
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

log = logging.getLogger(__name__)
SCHEMA = 2


@dataclass(slots=True)
class Build:
    build_id: str
    bundle_id: str
    name: str
    version: str
    build: str = ""
    created: float = field(default_factory=time.time)
    token: str = field(default_factory=lambda: secrets.token_urlsafe(24))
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
        known = set(cls.__dataclass_fields__)
        return cls(**{k: v for k, v in data.items() if k in known})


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
        "token": data.get("token", secrets.token_urlsafe(24)),
        "size": data.get("size", 0),
        "source": data.get("source", ""),
        "warnings": data.get("warnings", []),
        "verify": {"ok": True, "legacy_lines": lines},
        "schema": SCHEMA,
    }


class Preferences:
    """Signing options remembered per app (keyed by the app's original bundle ID)."""

    def __init__(self, root: Path):
        self.root = root
        root.mkdir(parents=True, exist_ok=True)

    def _path(self, bundle_id: str) -> Path:
        safe = "".join(c for c in bundle_id if c.isalnum() or c in ".-_")
        return self.root / f"{safe}.json"

    def get(self, bundle_id: str) -> dict[str, Any] | None:
        path = self._path(bundle_id)
        try:
            return json.loads(path.read_text()) if path.is_file() else None
        except ValueError:
            log.warning("Ignoring unreadable preferences %s", path.name)
            return None

    def set(self, bundle_id: str, options: dict[str, Any]) -> None:
        self._path(bundle_id).write_text(json.dumps(options, indent=1, ensure_ascii=False))

    def delete(self, bundle_id: str) -> None:
        self._path(bundle_id).unlink(missing_ok=True)

    def all(self) -> dict[str, dict[str, Any]]:
        out = {}
        for path in sorted(self.root.glob("*.json")):
            try:
                out[path.stem] = json.loads(path.read_text())
            except ValueError:
                continue
        return out


class Library:
    def __init__(self, root: Path, keep_per_app: int = -1):
        """``keep_per_app`` limits the builds kept per app; -1 keeps all of them."""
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
        folder = self.folder(build)
        folder.mkdir(parents=True, exist_ok=False)
        shutil.move(str(ipa), folder / "app.ipa")
        build.size = (folder / "app.ipa").stat().st_size
        if icon and icon.is_file():
            shutil.copyfile(icon, folder / "icon.png")
            build.has_icon = True
        if source and source.is_file():
            # Only the newest build of an app keeps its source, to save space.
            for older in self.all():
                if older.bundle_id == build.bundle_id and older.has_source:
                    self.source_path(older).unlink(missing_ok=True)
                    older.has_source = False
                    self._write(older)
            shutil.move(str(source), self.source_path(build))
            build.has_source = True
        self._write(build)
        self._prune(build.bundle_id)
        return build

    def _write(self, build: Build) -> None:
        path = self.folder(build) / "meta.json"
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(build.to_dict(), indent=1, ensure_ascii=False))
        tmp.replace(path)

    def all(self) -> list[Build]:
        builds = []
        for meta in self.root.glob("*/*/meta.json"):
            try:
                build = Build.from_dict(json.loads(meta.read_text()))
            except (ValueError, TypeError) as exc:
                log.warning("Skipping unreadable build %s: %s", meta.parent, exc)
                continue
            if not build.build_id:
                build.build_id = meta.parent.name
            builds.append(build)
        return sorted(builds, key=lambda b: (b.name.lower(), -b.created))

    def latest_per_app(self) -> list[tuple[Build, list[Build]]]:
        """``(newest build, older builds)`` per bundle id, ordered by app name."""
        groups: dict[str, list[Build]] = {}
        for build in self.all():
            groups.setdefault(build.bundle_id, []).append(build)
        out = [
            (sorted(g, key=lambda b: -b.created)[0], sorted(g, key=lambda b: -b.created)[1:]) for g in groups.values()
        ]
        return sorted(out, key=lambda pair: pair[0].name.lower())

    def get(self, build_id: str) -> Build | None:
        return next((b for b in self.all() if b.build_id == build_id), None)

    def by_token(self, token: str) -> Build | None:
        for build in self.all():
            if secrets.compare_digest(build.token, token):
                return build
        return None

    def delete(self, build_id: str) -> bool:
        build = self.get(build_id)
        if build is None:
            return False
        folder = self.folder(build).resolve()
        if self.root.resolve() not in folder.parents:
            return False
        shutil.rmtree(folder, ignore_errors=True)
        parent = folder.parent
        if parent.is_dir() and not any(parent.iterdir()):
            parent.rmdir()
        log.info("Deleted build %s", build_id)
        return True

    def _prune(self, bundle_id: str) -> None:
        if self.keep_per_app < 0:
            return
        with self._lock:
            builds = sorted((b for b in self.all() if b.bundle_id == bundle_id), key=lambda b: -b.created)
            for old in builds[self.keep_per_app :]:
                self.delete(old.build_id)

    def disk_usage(self) -> int:
        return sum(p.stat().st_size for p in self.root.rglob("app.ipa"))

    @staticmethod
    def new_build_id() -> str:
        return time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(2)

    def to_dict(self, build: Build) -> dict[str, Any]:
        return asdict(build)
