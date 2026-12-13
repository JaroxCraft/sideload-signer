"""Wrapper around the (patched) zsign program, which does the actual re-signing of an app."""

from __future__ import annotations

import logging
import os
import re
import subprocess
import time
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

log = logging.getLogger(__name__)

# zsign colours its output with special codes that look like garbage in a log; this finds them.
TERMINAL_COLOR_CODES = re.compile(r"\x1b\[[0-9;]*m")
# Words that mark a line of zsign output as an error message ("no enough" is zsign's own wording).
ERROR_LINE = re.compile(r"fail|error|can't|invalid|no enough", re.IGNORECASE)
OUTPUT_LINES_KEPT = 30

# zsign prints this at the start of each app, extension or framework it signs.
SIGN_FOLDER_PREFIX = ">>> SignFolder"
ARCHIVING_PREFIX = ">>> Archiving"

PRIMARY_GROUP_VARIABLE = "ZSIGN_PRIMARY_GROUP_PREFIX"


class ZSignError(RuntimeError):
    """zsign failed. ``output_tail`` holds its last lines of output."""

    def __init__(self, message: str, output_tail: list[str]):
        super().__init__(message)
        self.output_tail = output_tail


@dataclass(frozen=True, slots=True)
class CertificateStatus:
    """Whether Apple still accepts our signing certificate.

    The check is OCSP: Apple's online check of whether a certificate is still valid.
    """

    ocsp: str  # "valid", "revoked" or "unknown"
    revoked_at: str = ""
    raw: str = ""

    @property
    def ok(self) -> bool:
        return self.ocsp == "valid"


@dataclass(slots=True)
class SignRequest:
    """Everything zsign needs for one run."""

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
    """How a signing run went: how long it took and how many bundles (app, extensions, frameworks) were signed."""

    seconds: float
    signed_bundles: int


def without_colors(text: str) -> str:
    return TERMINAL_COLOR_CODES.sub("", text)


class ZSign:
    """Runs the zsign program."""

    def __init__(self, path: str = "zsign"):
        self.path = path

    def version(self) -> str:
        """The installed zsign version, or why it could not be found."""
        try:
            result = subprocess.run([self.path, "-v"], capture_output=True, text=True, timeout=10)
        except (OSError, subprocess.TimeoutExpired) as exc:
            return f"unavailable ({exc})"
        return without_colors(result.stdout + result.stderr).strip().removeprefix("version:").strip()

    def check_certificate(self, p12: Path, password: str) -> CertificateStatus:
        """Ask zsign whether the signing certificate is still valid or has been revoked."""
        try:
            result = subprocess.run(
                [self.path, "-C", str(p12), "-p", password], capture_output=True, text=True, timeout=30
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            return CertificateStatus("unknown", raw=str(exc))
        text = without_colors(result.stdout + result.stderr)
        # These patterns read the status words out of zsign's text output.
        ocsp_match = re.search(r"OCSP:\s*(\S+)", text)
        revoked_match = re.search(r"Revoked:\s*(.+)", text)
        state = ocsp_match.group(1).lower() if ocsp_match else "unknown"
        if state not in ("valid", "revoked"):
            state = "unknown"
        revoked_at = revoked_match.group(1).strip() if revoked_match else ""
        return CertificateStatus(state, revoked_at, text.strip())

    def sign(
        self, request: SignRequest, on_line: Callable[[str], None] | None = None, cwd: Path | None = None
    ) -> SignResult:
        """Sign the app and write the IPA. ``on_line`` sees every line zsign prints, for progress."""
        started = time.monotonic()
        last_lines: deque[str] = deque(maxlen=OUTPUT_LINES_KEPT)
        signed_bundles = 0
        # zsign keeps a cache in ./.zsign_cache, so run it inside the job's work directory.
        with subprocess.Popen(
            _command_line(self.path, request),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            env=_environment(request),
            cwd=cwd or request.root.parent,
            bufsize=1,  # read output line by line as it appears
        ) as process:
            for raw_line in process.stdout or ():
                line = without_colors(raw_line).rstrip()
                if not line:
                    continue
                if line.startswith(SIGN_FOLDER_PREFIX):
                    signed_bundles += 1
                last_lines.append(line)
                log.debug("zsign: %s", line.replace(request.password, "***"))
                if on_line:
                    on_line(line)
            exit_code = process.wait()
        if exit_code != 0 or not request.output.is_file():
            raise ZSignError(f"Signing failed: {_best_error_message(list(last_lines))}", list(last_lines))
        return SignResult(time.monotonic() - started, signed_bundles)


def _command_line(program: str, request: SignRequest) -> list[str]:
    """The command that runs zsign with the chosen settings."""
    # -f force signing, -z compression level of the new IPA, -k certificate file, -p its password
    command = [program, "-f", "-z", str(request.zip_level), "-k", str(request.p12), "-p", request.password]
    for profile in request.profiles:
        command += ["-m", str(profile)]  # -m provisioning profile
    for dylib in request.inject:
        command += ["-l", str(dylib)]  # -l library to add to the app
    if request.inject and request.inject_into_extensions:
        command.append("-P")  # -P also add the libraries into the app's extensions
    for name in request.remove_dylibs:
        command += ["-D", name]  # -D remove a library
    if request.icon:
        command += ["-I", str(request.icon)]  # -I icon
    if request.metadata_dir:
        command += ["-x", str(request.metadata_dir)]  # -x folder for extra facts
    command += ["-o", str(request.output), str(request.root)]  # -o output file, then the folder to sign
    return command


def _environment(request: SignRequest) -> dict[str, str]:
    """Our environment, plus the app group the zsign patch should put first."""
    environment = dict(os.environ)
    environment.pop(PRIMARY_GROUP_VARIABLE, None)
    if request.primary_app_group:
        environment[PRIMARY_GROUP_VARIABLE] = request.primary_app_group
    return environment


def _best_error_message(last_lines: list[str]) -> str:
    """The last line that looks like an error, else simply the last line."""
    error_lines = [line for line in last_lines if ERROR_LINE.search(line)]
    if error_lines:
        message = error_lines[-1]
    elif last_lines:
        message = last_lines[-1]
    else:
        message = "zsign exited without output"
    return message.lstrip("> ")
