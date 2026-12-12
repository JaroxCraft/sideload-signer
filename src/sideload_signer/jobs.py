"""Jobs: one upload and everything that happens to it, observable by the web UI.

A job moves through the stages in :data:`STAGES`. Its state is persisted as JSON after every
change (throttled), so the history survives restarts. Heavy runtime objects (the unpacked app) are
kept by the runner, not here.
"""

from __future__ import annotations

import json
import logging
import secrets
import threading
import time
from dataclasses import asdict, dataclass, field, fields
from enum import StrEnum
from pathlib import Path
from typing import Any

log = logging.getLogger("sideload_signer.jobs")

STAGES: tuple[tuple[str, str], ...] = (
    ("upload", "Upload"),
    ("extract", "Unpack"),
    ("inspect", "Read the app"),
    ("prepare", "Prepare"),
    ("provision", "Get permission from Apple"),
    ("sign", "Sign"),
    ("verify", "Double-check"),
    ("publish", "Ready to install"),
)
MAX_LOG_ENTRIES = 5000


class JobState(StrEnum):
    QUEUED = "queued"
    RUNNING = "running"
    REVIEW = "review"  # inspected, waiting for the user's options
    DONE = "done"
    FAILED = "failed"
    CANCELLED = "cancelled"

    @property
    def finished(self) -> bool:
        return self in (JobState.DONE, JobState.FAILED, JobState.CANCELLED)


class StageState(StrEnum):
    PENDING = "pending"
    RUNNING = "running"
    DONE = "done"
    SKIPPED = "skipped"
    FAILED = "failed"


@dataclass(slots=True)
class Stage:
    key: str
    label: str
    state: StageState = StageState.PENDING
    started: float | None = None
    finished: float | None = None
    progress: float | None = None  # 0..1 when known
    detail: str = ""

    @property
    def seconds(self) -> float | None:
        if self.started is None:
            return None
        return (self.finished or time.time()) - self.started


@dataclass(slots=True)
class LogEntry:
    t: float
    level: str
    message: str
    stage: str = ""


@dataclass(slots=True)
class Job:
    id: str
    filename: str
    created: float = field(default_factory=time.time)
    state: JobState = JobState.QUEUED
    review_requested: bool = False
    stages: list[Stage] = field(default_factory=lambda: [Stage(k, label) for k, label in STAGES])
    log: list[LogEntry] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    error: str = ""
    upload: dict[str, Any] = field(default_factory=dict)  # bytes, seconds, mb_per_s
    app: dict[str, Any] = field(default_factory=dict)  # AppInfo.to_dict() after inspection
    options: dict[str, Any] = field(default_factory=dict)
    changes: list[str] = field(default_factory=list)  # what prepare() did
    provisioning: list[dict[str, Any]] = field(default_factory=list)
    verify: dict[str, Any] = field(default_factory=dict)
    build_id: str = ""
    finished: float | None = None
    attachments: list[str] = field(default_factory=list)
    fixes: list[dict[str, Any]] = field(default_factory=list)  # guided fixes (see signing/fixes.py)
    source_build: str = ""  # set when the job re-signs the source of an earlier build
    has_icon: bool = False  # icon extracted during inspection, see JobStore.icon_path()

    @staticmethod
    def new_id() -> str:
        return time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3)

    def stage(self, key: str) -> Stage:
        return next(s for s in self.stages if s.key == key)

    @property
    def current_stage(self) -> Stage | None:
        return next((s for s in self.stages if s.state is StageState.RUNNING), None)

    @property
    def progress(self) -> float:
        """Overall progress 0..1, weighted roughly by typical stage duration."""
        weights = {
            "upload": 3,
            "extract": 2,
            "inspect": 1,
            "prepare": 1,
            "provision": 3,
            "sign": 6,
            "verify": 1,
            "publish": 1,
        }
        total = sum(weights.values())
        done = 0.0
        for s in self.stages:
            w = weights.get(s.key, 1)
            if s.state in (StageState.DONE, StageState.SKIPPED):
                done += w
            elif s.state is StageState.RUNNING:
                done += w * (s.progress or 0.0)
        return min(done / total, 1.0)

    def to_dict(self, log_since: int = 0) -> dict[str, Any]:
        data = asdict(self)
        data["log"] = [asdict(e) for e in self.log[log_since:]]
        data["log_total"] = len(self.log)
        data["progress"] = round(self.progress, 4)
        for stage, raw in zip(self.stages, data["stages"], strict=True):
            raw["seconds"] = stage.seconds
        return data

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> Job:
        data = dict(data)
        for key in ("log_total", "progress"):
            data.pop(key, None)
        known = {f.name for f in fields(cls)}
        data = {k: v for k, v in data.items() if k in known}  # drop fields removed in newer versions
        stages = [Stage(**{k: v for k, v in s.items() if k != "seconds"}) for s in data.pop("stages", [])]
        entries = [LogEntry(**e) for e in data.pop("log", [])]
        job = cls(**data)
        job.state = JobState(job.state)
        for s in stages:
            s.state = StageState(s.state)
        job.stages = stages or job.stages
        job.log = entries
        return job


class JobStore:
    """Thread-safe registry of jobs with JSON persistence and logging hooks."""

    def __init__(self, directory: Path):
        self.directory = directory
        self._jobs: dict[str, Job] = {}
        self._lock = threading.RLock()
        self._last_save: dict[str, float] = {}
        self._load()

    # --- persistence -----------------------------------------------------------------------

    def _load(self) -> None:
        for path in sorted(self.directory.glob("*.json")):
            try:
                job = Job.from_dict(json.loads(path.read_text()))
            except (ValueError, TypeError, KeyError) as exc:
                log.warning("Ignoring unreadable job file %s: %s", path.name, exc)
                continue
            if not job.state.finished and job.state is not JobState.REVIEW:
                job.state = JobState.FAILED
                job.error = "Interrupted by a restart of the service."
                for stage in job.stages:
                    if stage.state is StageState.RUNNING:
                        stage.state = StageState.FAILED
            self._jobs[job.id] = job

    def save(self, job: Job, force: bool = False) -> None:
        now = time.monotonic()
        if not force and now - self._last_save.get(job.id, 0) < 1.0:
            return
        self._last_save[job.id] = now
        path = self.directory / f"{job.id}.json"
        tmp = path.with_suffix(".tmp")
        with self._lock:
            tmp.write_text(json.dumps(job.to_dict(), ensure_ascii=False))
        tmp.replace(path)

    # --- access ----------------------------------------------------------------------------

    def add(self, job: Job) -> None:
        with self._lock:
            self._jobs[job.id] = job
        self.save(job, force=True)

    def get(self, job_id: str) -> Job | None:
        return self._jobs.get(job_id)

    def all(self) -> list[Job]:
        with self._lock:
            return sorted(self._jobs.values(), key=lambda j: j.created, reverse=True)

    def icon_path(self, job_id: str) -> Path:
        return self.directory / f"{job_id}.png"

    def delete(self, job_id: str) -> None:
        with self._lock:
            self._jobs.pop(job_id, None)
        (self.directory / f"{job_id}.json").unlink(missing_ok=True)
        self.icon_path(job_id).unlink(missing_ok=True)

    # --- mutation helpers (used by the runner) -----------------------------------------------

    def write(self, job: Job, level: str, message: str) -> None:
        stage = job.current_stage
        entry = LogEntry(time.time(), level, message, stage.key if stage else "")
        with self._lock:
            job.log.append(entry)
            if len(job.log) > MAX_LOG_ENTRIES:
                del job.log[: len(job.log) - MAX_LOG_ENTRIES]
        log.log(logging.getLevelName(level.upper()), message, extra={"job_id": job.id})
        self.save(job)

    def warn(self, job: Job, message: str) -> None:
        if message not in job.warnings:
            job.warnings.append(message)
        self.write(job, "warning", message)

    def start_stage(self, job: Job, key: str, detail: str = "") -> Stage:
        stage = job.stage(key)
        stage.state, stage.started, stage.finished, stage.progress, stage.detail = (
            StageState.RUNNING,
            time.time(),
            None,
            None,
            detail,
        )
        self.save(job, force=True)
        return stage

    def finish_stage(self, job: Job, key: str, detail: str | None = None, state: StageState = StageState.DONE) -> None:
        stage = job.stage(key)
        stage.state = state
        stage.finished = time.time()
        if stage.started is None:
            stage.started = stage.finished
        if detail is not None:
            stage.detail = detail
        if state is StageState.DONE:
            stage.progress = 1.0
        self.save(job, force=True)

    def stage_progress(self, job: Job, key: str, progress: float, detail: str | None = None) -> None:
        stage = job.stage(key)
        stage.progress = max(0.0, min(progress, 1.0))
        if detail is not None:
            stage.detail = detail
        self.save(job)
