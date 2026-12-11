"""Wrapper around the (patched) zsign binary."""

from __future__ import annotations

import json
import logging
import os
import re
import subprocess
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

log = logging.getLogger(__name__)

_ANSI = re.compile(r"\x1b\[[0-9;]*m")


class ZSignError(RuntimeError):
    def __init__(self, message: str, output_tail: list[str]):
        super().__init__(message)
        self.output_tail = output_tail


@dataclass(frozen=True, slots=True)
class CertificateStatus:
    ocsp: str  # "valid", "revoked", "unknown" or the raw text
    revoked_at: str = ""
    raw: str = ""

    @property
    def ok(self) -> bool:
        return self.ocsp == "valid"


@dataclass(slots=True)
class SignRequest:
    root: Path  # folder containing Payload/
    output: Path
    p12: Path
    password: str
    profiles: list[Path]  # first one is the app's
    inject: list[Path] = field(default_factory=list)
    inject_into_extensions: bool = False
    remove_dylibs: list[str] = field(default_factory=list)
    icon: Path | None = None
    primary_app_group: str = ""
    zip_level: int = 6
    metadata_dir: Path | None = None


@dataclass(frozen=True, slots=True)
class SignResult:
    seconds: float
    signed_bundles: int
    metadata: dict


class ZSign:
    def __init__(self, path: str = "zsign"):
        self.path = path

    def version(self) -> str:
        try:
            out = subprocess.run([self.path, "-v"], capture_output=True, text=True, timeout=10)
        except (OSError, subprocess.TimeoutExpired) as exc:
            return f"unavailable ({exc})"
        return _ANSI.sub("", out.stdout + out.stderr).strip().removeprefix("version:").strip()

    def check_certificate(self, p12: Path, password: str) -> CertificateStatus:
        try:
            out = subprocess.run(
                [self.path, "-C", str(p12), "-p", password], capture_output=True, text=True, timeout=30
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return CertificateStatus("unknown", raw=str(exc))
        text = _ANSI.sub("", out.stdout + out.stderr)
        match = re.search(r"OCSP:\s*(\S+)", text)
        revoked = re.search(r"Revoked:\s*(.+)", text)
        state = match.group(1).lower() if match else "unknown"
        state = {"valid": "valid", "revoked": "revoked"}.get(state, "unknown")
        return CertificateStatus(state, revoked.group(1).strip() if revoked else "", text.strip())

    def sign(
        self, req: SignRequest, on_line: Callable[[str], None] | None = None, cwd: Path | None = None
    ) -> SignResult:
        args = [self.path, "-f", "-z", str(req.zip_level), "-k", str(req.p12), "-p", req.password]
        for profile in req.profiles:
            args += ["-m", str(profile)]
        for dylib in req.inject:
            args += ["-l", str(dylib)]
        if req.inject and req.inject_into_extensions:
            args.append("-P")
        for name in req.remove_dylibs:
            args += ["-D", name]
        if req.icon:
            args += ["-I", str(req.icon)]
        if req.metadata_dir:
            args += ["-x", str(req.metadata_dir)]
        args += ["-o", str(req.output), str(req.root)]

        env = dict(os.environ)
        env.pop("ZSIGN_PRIMARY_GROUP_PREFIX", None)
        if req.primary_app_group:
            env["ZSIGN_PRIMARY_GROUP_PREFIX"] = req.primary_app_group

        started = time.monotonic()
        tail: list[str] = []
        signed = 0
        # zsign keeps a cache in ./.zsign_cache, so run it inside the job's work directory.
        with subprocess.Popen(
            args,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            env=env,
            cwd=cwd or req.root.parent,
            bufsize=1,
        ) as proc:
            for raw in proc.stdout or ():
                line = _ANSI.sub("", raw).rstrip()
                if not line:
                    continue
                if line.startswith(">>> SignFolder"):
                    signed += 1
                tail = [*tail[-29:], line]
                log.debug("zsign: %s", line.replace(req.password, "***"))
                if on_line:
                    on_line(line)
            code = proc.wait()
        if code != 0 or not req.output.is_file():
            errors = [line for line in tail if re.search(r"fail|error|can't|invalid|no enough", line, re.I)]
            message = errors[-1] if errors else (tail[-1] if tail else "zsign exited without output")
            raise ZSignError(f"Signing failed: {message.lstrip('> ')}", tail)
        metadata = {}
        if req.metadata_dir and (req.metadata_dir / "metadata.json").is_file():
            try:
                metadata = json.loads((req.metadata_dir / "metadata.json").read_text())
            except ValueError:
                metadata = {}
        return SignResult(time.monotonic() - started, signed, metadata)
