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
from dataclasses import asdict, dataclass, field, fields, replace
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
# How long each stage usually takes compared with the others (signing takes about six times as long
# as checking), so the overall progress bar moves at an even pace.
RELATIVE_STAGE_DURATIONS = {
    "upload": 3,
    "extract": 2,
    "inspect": 1,
    "prepare": 1,
    "provision": 3,
    "sign": 6,
    "verify": 1,
    "publish": 1,
}
MAX_LOG_ENTRIES = 5000
MIN_SECONDS_BETWEEN_SAVES = 1.0


class JobState(StrEnum):
    """Where a job is as a whole."""

    QUEUED = "queued"
    RUNNING = "running"
    REVIEW = "review"  # inspected, waiting for the user's options
    DONE = "done"
    FAILED = "failed"
    CANCELLED = "cancelled"

    @property
    def finished(self) -> bool:
        """A yes/no: has the job ended?"""
        return self in (JobState.DONE, JobState.FAILED, JobState.CANCELLED)


class StageState(StrEnum):
    """Where one stage of a job is."""

    PENDING = "pending"
    RUNNING = "running"
    DONE = "done"
    SKIPPED = "skipped"
    FAILED = "failed"


@dataclass(slots=True)
class Stage:
    """One step of a job, such as "sign", with its timing and progress."""

    key: str
    label: str
    state: StageState = StageState.PENDING
    started: float | None = None
    ended_at: float | None = None  # when the step ended (a Unix timestamp)
    progress: float | None = None  # 0..1 when known
    detail: str = ""

    @property
    def seconds(self) -> float | None:
        """How long the stage has been running or took, in seconds; None if it has not started."""
        if self.started is None:
            return None
        return (self.ended_at or time.time()) - self.started


# Saved job files and the job page call a log line's time "t"; the code calls it ``written_at``.
SAVED_TIME_KEY = "t"
# They also call the moment a job or step ended "finished"; the code calls it ``ended_at``.
SAVED_END_KEY = "finished"


@dataclass(slots=True)
class LogEntry:
    """One line of a job's log."""

    written_at: float  # when the line was written (a Unix timestamp)
    level: str
    message: str
    stage: str = ""


@dataclass(slots=True)
class Job:
    """One uploaded app on its way to being signed: its state, stages, log and results."""

    id: str
    filename: str
    created: float = field(default_factory=time.time)
    state: JobState = JobState.QUEUED
    review_requested: bool = False
    stages: list[Stage] = field(default_factory=lambda: [Stage(key, label) for key, label in STAGES])
    log: list[LogEntry] = field(default_factory=list)
    warnings: list[str] = field(default_factory=list)
    error: str = ""
    upload: dict[str, Any] = field(default_factory=dict)  # how the upload went: bytes, seconds, mb_per_s (speed)
    app: dict[str, Any] = field(default_factory=dict)  # AppInfo.to_dict() after inspection
    options: dict[str, Any] = field(default_factory=dict)
    # ``upload``, ``verify`` and ``provisioning`` hold the results of their stages as plain JSON data:
    # upload speed, the check of the signed app, and one entry per bundle given to Apple.
    changes: list[str] = field(default_factory=list)  # what prepare() did
    provisioning: list[dict[str, Any]] = field(default_factory=list)
    verify: dict[str, Any] = field(default_factory=dict)
    build_id: str = ""
    ended_at: float | None = None  # when the job ended (a Unix timestamp)
    attachments: list[str] = field(default_factory=list)
    fixes: list[dict[str, Any]] = field(default_factory=list)  # guided fixes (see signing/fixes.py)
    source_build: str = ""  # set when the job re-signs the source of an earlier build
    has_icon: bool = False  # icon extracted during inspection, see JobStore.icon_path()

    @staticmethod
    def new_id() -> str:
        return time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3)

    def stage(self, key: str) -> Stage:
        return next(stage for stage in self.stages if stage.key == key)

    @property
    def current_stage(self) -> Stage | None:
        return next((stage for stage in self.stages if stage.state is StageState.RUNNING), None)

    @property
    def progress(self) -> float:
        """Overall progress 0..1, weighted roughly by typical stage duration."""
        total = sum(RELATIVE_STAGE_DURATIONS.values())
        done = 0.0
        for stage in self.stages:
            weight = RELATIVE_STAGE_DURATIONS.get(stage.key, 1)
            if stage.state in (StageState.DONE, StageState.SKIPPED):
                done += weight
            elif stage.state is StageState.RUNNING:
                done += weight * (stage.progress or 0.0)
        return min(done / total, 1.0)

    def to_dict(self, log_since: int = 0) -> dict[str, Any]:
        """The job as JSON data. Only log lines from ``log_since`` on are included, so pages can poll."""
        data = asdict(replace(self, log=self.log[log_since:]))
        for entry in data["log"]:
            entry[SAVED_TIME_KEY] = entry.pop("written_at")
        data[SAVED_END_KEY] = data.pop("ended_at")
        data["log_total"] = len(self.log)
        data["progress"] = round(self.progress, 4)
        for stage, stage_data in zip(self.stages, data["stages"], strict=True):
            stage_data[SAVED_END_KEY] = stage_data.pop("ended_at")
            stage_data["seconds"] = stage.seconds
        return data

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> Job:
        data = dict(data)
        data = _with_end_time_renamed(data)
        for key in ("log_total", "progress"):
            data.pop(key, None)
        # Files saved by other versions can have fields this version does not know; skip those.
        known_fields = {known.name for known in fields(cls)}
        data = {key: value for key, value in data.items() if key in known_fields}
        stages = [_stage_from_dict(stage) for stage in data.pop("stages", [])]
        entries = [_log_entry_from_dict(entry) for entry in data.pop("log", [])]
        job = cls(**data)
        job.state = JobState(job.state)
        for stage in stages:
            stage.state = StageState(stage.state)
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

    # Saving and loading

    def _load(self) -> None:
        """Read the saved jobs. Jobs that were busy when the service stopped are marked as failed."""
        for path in sorted(self.directory.glob("*.json")):
            try:
                job = Job.from_dict(json.loads(path.read_text()))
            except (ValueError, TypeError, KeyError) as exc:
                log.warning("Ignoring unreadable job file %s: %s", path.name, exc)
                continue
            if not job.state.finished and job.state is not JobState.REVIEW:
                _mark_interrupted(job)
            self._jobs[job.id] = job

    def save(self, job: Job, force: bool = False) -> None:
        """Write the job to disk, at most once a second unless ``force`` is set."""
        now = time.monotonic()
        if not force and now - self._last_save.get(job.id, 0) < MIN_SECONDS_BETWEEN_SAVES:
            return
        self._last_save[job.id] = now
        path = self.directory / f"{job.id}.json"
        temporary = path.with_suffix(".tmp")
        # Write to a temporary file first and then swap it in, so a crash never leaves a half-written job file.
        with self._lock:
            temporary.write_text(json.dumps(job.to_dict(), ensure_ascii=False))
        temporary.replace(path)

    # Finding jobs

    def add(self, job: Job) -> None:
        with self._lock:
            self._jobs[job.id] = job
        self.save(job, force=True)

    def get(self, job_id: str) -> Job | None:
        return self._jobs.get(job_id)

    def all(self) -> list[Job]:
        with self._lock:
            return sorted(self._jobs.values(), key=lambda job: job.created, reverse=True)

    def icon_path(self, job_id: str) -> Path:
        return self.directory / f"{job_id}.png"

    def delete(self, job_id: str) -> None:
        """Forget a job and remove its saved file and icon."""
        with self._lock:
            self._jobs.pop(job_id, None)
            self._last_save.pop(job_id, None)
        (self.directory / f"{job_id}.json").unlink(missing_ok=True)
        self.icon_path(job_id).unlink(missing_ok=True)

    # Recording what happens (used by the runner)

    def write(self, job: Job, level: str, message: str) -> None:
        """Add a line to the job's log (and to the service log)."""
        stage = job.current_stage
        entry = LogEntry(time.time(), level, message, stage.key if stage else "")
        with self._lock:
            job.log.append(entry)
            if len(job.log) > MAX_LOG_ENTRIES:
                del job.log[: len(job.log) - MAX_LOG_ENTRIES]
        log.log(logging.getLevelName(level.upper()), message, extra={"job_id": job.id})
        self.save(job)

    def warn(self, job: Job, message: str) -> None:
        """Log a warning and also list it among the job's warnings."""
        if message not in job.warnings:
            job.warnings.append(message)
        self.write(job, "warning", message)

    def start_stage(self, job: Job, key: str, detail: str = "") -> Stage:
        """Mark a step of the job as started."""
        stage = job.stage(key)
        stage.state = StageState.RUNNING
        stage.started = time.time()
        stage.ended_at = None
        stage.progress = None
        stage.detail = detail
        self.save(job, force=True)
        return stage

    def finish_stage(self, job: Job, key: str, detail: str | None = None, state: StageState = StageState.DONE) -> None:
        """Mark a step of the job as finished (done, failed or skipped)."""
        stage = job.stage(key)
        stage.state = state
        stage.ended_at = time.time()
        if stage.started is None:
            stage.started = stage.ended_at
        if detail is not None:
            stage.detail = detail
        if state is StageState.DONE:
            stage.progress = 1.0
        self.save(job, force=True)

    def stage_progress(self, job: Job, key: str, progress: float, detail: str | None = None) -> None:
        """Record how far along the current step is, from 0 to 1."""
        stage = job.stage(key)
        stage.progress = max(0.0, min(progress, 1.0))
        if detail is not None:
            stage.detail = detail
        self.save(job)


def _mark_interrupted(job: Job) -> None:
    """A job that was running when the service stopped cannot continue."""
    job.state = JobState.FAILED
    job.error = "Interrupted by a restart of the service."
    for stage in job.stages:
        if stage.state is StageState.RUNNING:
            stage.state = StageState.FAILED


def _log_entry_from_dict(data: dict[str, Any]) -> LogEntry:
    data = dict(data)
    return LogEntry(data.pop(SAVED_TIME_KEY), **data)


def _stage_from_dict(data: dict[str, Any]) -> Stage:
    data = _with_end_time_renamed(data)
    return Stage(**{key: value for key, value in data.items() if key != "seconds"})


def _with_end_time_renamed(data: dict[str, Any]) -> dict[str, Any]:
    """Saved data calls the end time "finished"; the code calls it ``ended_at``."""
    data = dict(data)
    if SAVED_END_KEY in data:
        data["ended_at"] = data.pop(SAVED_END_KEY)
    return data
