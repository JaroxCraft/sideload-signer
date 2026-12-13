"""Logging setup: human-readable text or one JSON object per line.

Modules log through ``logging.getLogger(__name__)``. Job-related records carry a ``job_id`` attribute
(pass ``extra={"job_id": ...}``), which both formatters include.
"""

from __future__ import annotations

import json
import logging
import sys
import time
from typing import Any

# The fields every log record has by itself; anything else on a record was added by us through ``extra``.
_STANDARD_ATTRS = set(logging.makeLogRecord({}).__dict__) | {"message", "asctime"}


class JsonFormatter(logging.Formatter):
    """One JSON object per line, with every ``extra`` field as a top-level key."""

    def format(self, record: logging.LogRecord) -> str:
        payload: dict[str, Any] = {
            "ts": time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(record.created)) + f".{int(record.msecs):03d}Z",
            "level": record.levelname.lower(),
            "logger": record.name,
            "message": record.getMessage(),
        }
        for key, value in record.__dict__.items():
            if key not in _STANDARD_ATTRS and not key.startswith("_"):
                payload[key] = value
        if record.exc_info:
            payload["exception"] = self.formatException(record.exc_info)
        return json.dumps(payload, default=str, ensure_ascii=False)


class TextFormatter(logging.Formatter):
    """``2026-12-11 19:00:00 INFO  sideload_signer.jobs [job=ab12] message``."""

    def __init__(self) -> None:
        # Layout of one line: date and time, level, which part of the program wrote it, [job=...], the message.
        super().__init__("%(asctime)s %(levelname)-5s %(name)s %(job)s%(message)s", "%Y-%m-%d %H:%M:%S")

    def format(self, record: logging.LogRecord) -> str:
        job_id = getattr(record, "job_id", None)
        record.job = f"[job={job_id}] " if job_id else ""
        return super().format(record)


def setup_logging(level: str = "INFO", fmt: str = "text") -> None:
    """Send every log line to standard output, as text or as JSON."""
    handler = logging.StreamHandler(sys.stdout)
    handler.setFormatter(JsonFormatter() if fmt == "json" else TextFormatter())
    root = logging.getLogger()
    root.handlers[:] = [handler]
    root.setLevel(level)
    # Keep third-party noise at bay (web server access lines, upload parsing); our own package follows LOG_LEVEL.
    for noisy in ("uvicorn.access", "multipart", "python_multipart"):
        logging.getLogger(noisy).setLevel(max(logging.WARNING, root.level))
