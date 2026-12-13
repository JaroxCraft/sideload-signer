"""HTTP layer: pages, JSON API and the public over-the-air install endpoints."""

from __future__ import annotations

import asyncio
import hashlib
import io
import logging
import os
import plistlib
import re
import shutil
import time
import urllib.parse
from collections.abc import Callable
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Annotated, Any

import segno
from fastapi import FastAPI, Form, HTTPException, Request, UploadFile
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse, RedirectResponse, Response
from fastapi.staticfiles import StaticFiles
from fastapi.templating import Jinja2Templates

from .. import __version__
from ..config import MINIMUM_PASSWORD_LENGTH, ConfigError, Settings
from ..jobs import Job, JobState, LogEntry, StageState
from ..library import Build
from ..pipeline import make_upload_callback, pluralize
from ..services import Services
from ..signing.options import ICON_SUFFIXES, TWEAK_SUFFIXES, OptionsError, SigningOptions
from .auth import COOKIE, Auth, hash_password
from .settings import read_settings

log = logging.getLogger(__name__)
HERE = Path(__file__).parent
# Anything outside this short list of harmless characters is replaced by "_" in file names.
UNSAFE_FILENAME_CHARACTERS = re.compile(r"[^A-Za-z0-9._ ()+-]+")
LONGEST_FILENAME = 120
RECENT_JOBS_ON_DASHBOARD = 12
SECONDS_BETWEEN_UPLOAD_UPDATES = 1
ZIP_FILE_START = b"PK"
ONE_MEGABYTE = 1024 * 1024
BYTES_PER_MEGABYTE = 1e6  # for showing speeds, a megabyte counts as one million bytes
SHORTEST_UPLOAD_SECONDS = 0.001  # so a very fast upload never divides by zero
SECONDS_TO_SLOW_DOWN_GUESSING = 1.5  # wait after a wrong password

# HTTP status numbers used below.
BAD_REQUEST = 400
NOT_FOUND = 404
CONFLICT = 409
FILE_TOO_LARGE = 413
SERVER_ERROR = 500
SEE_OTHER = 303  # "go to this other page"
NOTHING = "–"  # shown where a value is missing
OK = 200
SECONDS_PER_YEAR = 31_536_000
SECONDS_PER_WEEK = 604_800

# Plain-language job states, shared by every page (job.html hands them to job.js).
STATE_LABELS = {
    JobState.QUEUED: "Waiting",
    JobState.RUNNING: "Working",
    JobState.REVIEW: "Waiting for you",
    JobState.DONE: "Ready to install",
    JobState.FAILED: "Didn't work",
    JobState.CANCELLED: "Cancelled",
}


def _human_bytes(value: float | int | None) -> str:
    """``532 KB``, ``1.4 GB``."""
    if value is None:
        return NOTHING
    size = float(value)
    for unit in ("B", "KB", "MB", "GB"):
        if size < 1000:
            return f"{size:.0f} {unit}" if unit in ("B", "KB") else f"{size:.1f} {unit}"
        size /= 1000
    return f"{size:.1f} TB"


def _time_ago(timestamp: float | None) -> str:
    """``just now``, ``5 minutes ago``, ``2 days ago``."""
    if not timestamp:
        return NOTHING
    seconds_ago = time.time() - timestamp
    if seconds_ago < 60:
        return "just now"
    for seconds_per_unit, unit in ((86400, "day"), (3600, "hour"), (60, "minute")):
        if seconds_ago >= seconds_per_unit:
            return pluralize(int(seconds_ago // seconds_per_unit), unit) + " ago"
    return NOTHING


def _to_datetime(value: str | float) -> datetime:
    """A moment given either as a Unix timestamp or as ISO text."""
    if isinstance(value, int | float):
        return datetime.fromtimestamp(value)
    return datetime.fromisoformat(value)


def _date(value: str | float | None) -> str:
    """``03 Mar 2026``."""
    if not value:
        return NOTHING
    return _to_datetime(value).strftime("%d %b %Y")


def _days_left(value: str | float | None) -> int | None:
    """Whole days until ``value`` (negative once it has passed), or None without a date."""
    if not value:
        return None
    moment = _to_datetime(value)
    return (moment - datetime.now(moment.tzinfo)).days


def _safe_filename(raw_name: str) -> str:
    """Keep only harmless characters of the file name, and only its last part."""
    return UNSAFE_FILENAME_CHARACTERS.sub("_", Path(raw_name).name)[:LONGEST_FILENAME]


def _log_line(entry: LogEntry) -> str:
    """One line of the downloadable job log."""
    moment = datetime.fromtimestamp(entry.written_at)
    return f"{moment:%Y-%m-%d %H:%M:%S} {entry.level.upper():7} {entry.stage:9} {entry.message}"


@dataclass(slots=True)
class _UploadSoFar:
    """What has arrived of an upload so far."""

    started: float  # when the upload began (a clock reading, in seconds)
    received: int = 0  # bytes received
    first_bytes: bytes = b""  # the first bytes show whether the file really is a ZIP


async def _save_upload(
    request: Request,
    target: Path,
    upload: _UploadSoFar,
    limit: int,
    show_progress: Callable[[int, float], None],
    make_too_large_error: Callable[[], Exception],
) -> None:
    """Save the uploaded file piece by piece as it arrives, and report the progress now and then.

    Once the file grows past ``limit`` bytes, ``make_too_large_error`` is called: it fails the job and
    gives the error to stop with.
    """
    last_update = 0.0
    with target.open("wb") as file:
        async for chunk in request.stream():  # the file arrives in small pieces
            if not upload.first_bytes:
                upload.first_bytes = chunk[:4]  # a ZIP file starts with the letters "PK"
            upload.received += len(chunk)
            if upload.received > limit:
                raise make_too_large_error()
            # Writing to disk happens in a helper thread so other pages stay quick meanwhile.
            await asyncio.to_thread(file.write, chunk)
            now = time.monotonic()
            if now - last_update > SECONDS_BETWEEN_UPLOAD_UPDATES:
                last_update = now
                show_progress(upload.received, now - upload.started)


async def _hard_link_or_copy(source: Path, target: Path, config_lock: asyncio.Lock) -> None:
    """Make ``target`` a second name for the same file if possible, otherwise copy it.

    A copy can take a while, so it happens in a helper thread while holding ``config_lock``.
    """
    try:
        os.link(source, target)  # same file system: instant and no extra space
    except OSError:
        async with config_lock:
            await asyncio.to_thread(shutil.copyfile, source, target)


def _qr_code_svg(url: str) -> bytes:
    """A QR code (a square barcode a phone camera can scan) for ``url``, as a picture.

    The "m" error level keeps it readable even if part of it is smudged or hidden.
    """
    svg = io.BytesIO()
    segno.make(url, error="m").save(svg, kind="svg", scale=6, border=2, dark="#111", light="#fff")
    return svg.getvalue()


class _Assets(StaticFiles):
    """Static files. A URL with ?v= names one version of the file, so browsers keep it for a year.
    Files without it (the font, the favicon) are kept for a week."""

    def __init__(self, directory: Path, *, immutable: bool) -> None:
        super().__init__(directory=directory)
        self.immutable = immutable  # False while developing: then browsers ask again every time

    async def get_response(self, path: str, scope: Any) -> Response:
        response = await super().get_response(path, scope)
        if self.immutable and response.status_code == OK:
            versioned = b"v=" in scope.get("query_string", b"")
            response.headers["Cache-Control"] = (
                f"public, max-age={SECONDS_PER_YEAR}, immutable" if versioned else f"public, max-age={SECONDS_PER_WEEK}"
            )
        return response


def _asset_version(directory: Path) -> str:
    """A short fingerprint (hash) of every static file, so their URLs change whenever one of them does.

    Each file is hashed on its own and listed as one "path NUL digest" line, so no other set of
    files can produce the same manifest.
    """
    manifest = b"".join(
        path.relative_to(directory).as_posix().encode()
        + b"\0"
        + hashlib.sha256(path.read_bytes()).hexdigest().encode()
        + b"\n"
        for path in sorted(directory.rglob("*"))
        if path.is_file()
    )
    return hashlib.sha256(manifest).hexdigest()[:12]


def create_app(services: Services, *, development: bool = False) -> FastAPI:
    """Build the web app: login, the pages, the settings, the JSON API the pages call, and the public
    install links that iPhones open directly."""
    site = Site(services, development=development)
    app = FastAPI(title="Sideload Signer", version=__version__, docs_url=None, redoc_url=None, openapi_url=None)
    # While developing, page files change all the time, so browsers should not keep them.
    app.mount("/static", _Assets(HERE / "static", immutable=not development), name="static")
    _add_login_and_logout(app, site)
    _add_pages(app, site)
    _add_api(app, site)
    _add_install_links(app, site)
    return app


class Site:
    """What every page and API call needs: the services, the settings, the login check and the templates.

    The settings and the login can change while the site runs (from the settings page), so always read
    them from here at the moment they are needed instead of keeping a copy.
    """

    def __init__(self, services: Services, *, development: bool):
        self.services = services
        self.development = development
        self.auth = Auth(services.settings)
        # Held while settings are being saved, so no signing starts with half-saved settings.
        self.config_lock = asyncio.Lock()
        self.templates = Jinja2Templates(directory=HERE / "templates")
        self.templates.env.globals.update(
            version=__version__,
            # Added to the page files' addresses, so browsers fetch them again after an update.
            asset_version=_asset_version(HERE / "static"),
            team_id=self._team_id(),
            state_labels=STATE_LABELS,
            development=development,
        )
        self.templates.env.filters.update(bytes=_human_bytes, ago=_time_ago, date=_date, days_left=_days_left)

    @property
    def settings(self) -> Settings:
        return self.services.settings

    def _team_id(self) -> str:
        """Our Apple developer team, once signing is set up."""
        return self.services.provisioner.team_id if self.services.provisioner else ""

    async def save_settings(self, changes: dict[str, str], uploads: dict[str, bytes]) -> None:
        """Save new settings and start using them. A new password logs every browser out."""
        await asyncio.to_thread(self.services.configure, changes, uploads)
        self.auth = await asyncio.to_thread(Auth, self.services.settings)
        self.templates.env.globals["team_id"] = self._team_id()

    def inspection_only(self) -> bool:
        """While developing without signing set up, apps can still be uploaded and read, just not signed."""
        return self.development and not self.services.ready

    def require_signing(self, request: Request, *, inspect: bool = False) -> None:
        """For API calls that sign: logged in, settings not being saved right now, and signing set up."""
        self.auth.require(request)
        if self.config_lock.locked():
            raise HTTPException(CONFLICT, "Wait for settings to finish saving.")
        if not inspect and not self.services.ready:
            raise HTTPException(CONFLICT, "Finish configuring signing in Settings first.")

    def install_page_url(self, token: str) -> str:
        return f"{self.settings.public_url}/i/{token}"

    def install_url(self, build: Build) -> str:
        """The link that makes iOS offer to install the app."""
        manifest = f"{self.install_page_url(build.token)}/manifest.plist"
        # "itms-services" is the special link type that makes iOS offer to install an app from a manifest file.
        return "itms-services://?action=download-manifest&url=" + urllib.parse.quote(manifest, safe="")

    def build_view(self, build: Build) -> dict[str, Any]:
        """A build as the pages show it, with its links."""
        data = build.to_dict()
        data.update(
            install_url=self.install_url(build),
            page_url=self.install_page_url(build.token),
            icon_url=f"/i/{build.token}/icon.png" if build.has_icon else "",
        )
        return data

    def render(self, request: Request, template: str, **context: Any) -> HTMLResponse:
        context["inspection_only"] = self.inspection_only()
        return self.templates.TemplateResponse(request, template, context)

    def login_redirect_if_needed(self, request: Request) -> RedirectResponse | None:
        if not self.auth.is_logged_in(request):
            return RedirectResponse(f"/login?next={urllib.parse.quote(request.url.path)}", status_code=SEE_OTHER)
        return None

    def job_data(self, job: Job, since: int = 0) -> dict[str, Any]:
        """The job as the job page shows it, with its queue position and signed app.

        Only the log lines from number ``since`` on are included, so the page gets just the new ones.
        """
        data = job.to_dict(log_since=max(since, 0))
        data["queue_position"] = self.services.runner.queue_position(job.id)
        if job.build_id and (build := self.services.library.get(job.build_id)):
            data["build"] = self.build_view(build)
        return data

    def get_job_or_404(self, job_id: str) -> Job:
        job = self.services.store.get(job_id)
        if job is None:
            raise HTTPException(NOT_FOUND, "Unknown job")
        return job

    def get_build_by_token_or_404(self, token: str) -> Build:
        build = self.services.library.by_token(token)
        if build is None:
            raise HTTPException(NOT_FOUND, "Unknown or deleted build")
        return build


def _add_login_and_logout(app: FastAPI, site: Site) -> None:
    """Logging in with the password, and logging out."""
    services = site.services

    def login_destination(path: str) -> str:
        """Where to go after logging in: only ever one of our own pages, never another website.

        The address is rebuilt from our own page list instead of trusting the text that was sent.
        """
        pages = {"/jobs": "jobs_page", "/settings": "settings_page", "/status": "status_page"}
        if path in pages:
            return app.url_path_for(pages[path])
        if match := re.fullmatch(r"/jobs/([A-Za-z0-9_-]+)", path):
            return app.url_path_for("job_page", job_id=match[1])
        if match := re.fullmatch(r"/builds/([A-Za-z0-9_-]+)", path):
            return app.url_path_for("build_page", build_id=match[1])
        return "/"

    @app.get("/login", response_class=HTMLResponse)
    def login_page(request: Request, next: str = "/", failed: int = 0) -> HTMLResponse:
        return site.render(request, "login.html", setup=site.auth.setup, next=login_destination(next), failed=failed)

    @app.post("/login")
    async def login(
        request: Request,
        password: Annotated[str, Form()] = "",
        new_password: Annotated[str, Form()] = "",
        target: Annotated[str, Form(alias="next")] = "/",
    ) -> RedirectResponse:
        """Check the password and, if it is right, log in and go back to the page asked for.

        On the very first login the password is the setup code, and ``new_password`` becomes the real password.
        """
        auth_used = site.auth
        target = login_destination(target)
        if not await asyncio.to_thread(auth_used.check_password, password):
            log.warning("Failed login from %s", request.client.host if request.client else "?")
            await asyncio.sleep(SECONDS_TO_SLOW_DOWN_GUESSING)  # slows down password guessing
            return RedirectResponse(f"/login?failed=1&next={urllib.parse.quote(target)}", status_code=SEE_OTHER)
        async with site.config_lock:
            if site.auth is not auth_used:  # the password changed meanwhile: start again
                return RedirectResponse("/login", status_code=SEE_OTHER)
            if site.auth.setup:
                if len(new_password) < MINIMUM_PASSWORD_LENGTH or site.auth.check_password(new_password):
                    return RedirectResponse("/login?failed=2", status_code=SEE_OTHER)
                digest = await asyncio.to_thread(hash_password, new_password)
                await site.save_settings({"password_hash": digest}, {})
                target = "/settings"
            if target == "/" and not services.ready:
                target = "/settings"  # nothing can be signed yet, so show what is left to set up
            response = RedirectResponse(target, status_code=SEE_OTHER)
            site.auth.set_cookie(response, request)
        return response

    @app.post("/logout")
    def logout() -> RedirectResponse:
        response = RedirectResponse("/login", status_code=SEE_OTHER)
        response.delete_cookie(COOKIE)
        return response


def _add_pages(app: FastAPI, site: Site) -> None:
    """The pages a logged-in user sees."""
    services = site.services

    @app.get("/", response_class=HTMLResponse)
    def dashboard(request: Request) -> Response:
        """The start page: the signed apps, the recent jobs and the service status."""
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        apps = [
            (site.build_view(latest), [site.build_view(build) for build in older])
            for latest, older in services.library.latest_per_app()
        ]
        return site.render(
            request,
            "dashboard.html",
            status=services.status(),
            apps=apps,
            jobs=services.store.all()[:RECENT_JOBS_ON_DASHBOARD],
            max_upload=site.settings.max_upload_bytes,
        )

    @app.get("/jobs/{job_id}", response_class=HTMLResponse)
    def job_page(request: Request, job_id: str) -> Response:
        """The page of one job."""
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        job = site.get_job_or_404(job_id)
        return site.render(request, "job.html", job=job, initial=site.job_data(job))

    @app.get("/jobs", response_class=HTMLResponse)
    def jobs_page(request: Request) -> Response:
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        return site.render(request, "jobs.html", jobs=services.store.all())

    @app.get("/builds/{build_id}", response_class=HTMLResponse)
    def build_page(request: Request, build_id: str) -> Response:
        """The page of one signed app."""
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(NOT_FOUND, "Unknown build")
        return site.render(request, "build.html", build=site.build_view(build))

    @app.get("/status", response_class=HTMLResponse)
    def status_page(request: Request, refresh: int = 0) -> Response:
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        return site.render(
            request, "status.html", status=services.status(refresh=bool(refresh)), settings=site.settings
        )

    @app.get("/settings", response_class=HTMLResponse)
    def settings_page(request: Request, saved: int = 0) -> Response:
        """Where the owner sets up signing: the Apple keys, the certificate and the password."""
        if redirect := site.login_redirect_if_needed(request):
            return redirect
        return site.render(
            request,
            "settings.html",
            settings=site.settings,
            locked=site.settings.locked,
            identity=services.identity,
            ready=services.ready,
            saved=saved,
        )


def _add_api(app: FastAPI, site: Site) -> None:
    """The JSON API that the pages' scripts call."""
    services = site.services

    @app.post("/api/settings")
    async def update_settings(request: Request) -> JSONResponse:
        """Save the settings page. Signing starts using the new settings straight away."""
        site.auth.require(request)
        try:
            changes, uploads = await read_settings(request)
            async with site.config_lock:
                site.auth.require(request)  # check again: the password may have changed while we waited
                await site.save_settings(changes, uploads)
                response = JSONResponse({"ok": True})
                site.auth.set_cookie(response, request)  # stay logged in, even with a new password
                return response
        except ConfigError as exc:
            raise HTTPException(BAD_REQUEST, str(exc)) from exc
        except OSError as exc:
            raise HTTPException(SERVER_ERROR, "Cannot save settings. Check data folder permissions and space.") from exc

    @app.post("/api/uploads")
    async def upload(request: Request, filename: str = "upload.ipa", review: int = 1) -> JSONResponse:
        """Receive an IPA. By default the job stops after reading the app so the user can check the
        settings first; API clients may pass ``review=0`` to sign straight away."""
        # Step 1: refuse wrong files and files that announce themselves as too large.
        inspect_only = site.inspection_only()
        site.require_signing(request, inspect=inspect_only)
        name = _safe_filename(filename) or "upload.ipa"
        if not name.lower().endswith(".ipa"):
            raise HTTPException(BAD_REQUEST, "Please upload an .ipa file")
        limit = site.settings.max_upload_bytes
        too_large = f"The file is larger than the limit of {site.settings.max_upload_mb} MB"
        declared_size = int(request.headers.get("content-length") or 0)
        if declared_size > limit:
            raise HTTPException(FILE_TOO_LARGE, too_large)

        # Step 2: create the job, so its page can already show the upload's progress.
        job = Job(id=Job.new_id(), filename=name, review_requested=inspect_only or bool(review))
        work = services.runner.work_dir(job.id)
        work.mkdir(parents=True)
        target = work / "upload.ipa"
        services.store.add(job)
        services.store.start_stage(job, "upload")

        def abort(status: int, message: str) -> HTTPException:
            """Fail the job, clean up, and return the error to send back."""
            shutil.rmtree(work, ignore_errors=True)
            job.state, job.error, job.ended_at = JobState.FAILED, message, time.time()
            services.store.finish_stage(job, "upload", message, StageState.FAILED)
            return HTTPException(status, message)

        # Step 3: save the file piece by piece as it arrives, stopping if it grows past the limit.
        show_progress = make_upload_callback(services.store, job)
        upload = _UploadSoFar(started=time.monotonic())
        try:
            await _save_upload(
                request,
                target,
                upload,
                limit,
                show_progress,
                make_too_large_error=lambda: abort(FILE_TOO_LARGE, too_large),
            )
        except HTTPException:
            raise
        except Exception as exc:  # client disconnected mid-upload
            log.warning(
                "Upload of %s aborted after %s: %s", name, _human_bytes(upload.received), exc, extra={"job_id": job.id}
            )
            raise abort(BAD_REQUEST, "Upload aborted") from exc
        # Step 4: check that it really is an IPA (a ZIP file), then queue it for signing.
        received = upload.received
        seconds = max(time.monotonic() - upload.started, SHORTEST_UPLOAD_SECONDS)
        if not upload.first_bytes.startswith(ZIP_FILE_START):
            raise abort(BAD_REQUEST, "This is not an IPA (not a ZIP archive)")
        show_progress(received, seconds)
        services.store.finish_stage(
            job, "upload", f"{_human_bytes(received)} at {received / BYTES_PER_MEGABYTE / seconds:.1f} MB/s"
        )
        log.info("Received %s (%s) in %.1f s", name, _human_bytes(received), seconds, extra={"job_id": job.id})
        services.runner.submit(job, target)
        return JSONResponse({"job": job.id, "url": f"/jobs/{job.id}"})

    @app.get("/api/jobs/{job_id}")
    def job_json(request: Request, job_id: str, since: int = 0) -> JSONResponse:
        """The current state of a job for its page, with only the log lines the page has not seen yet."""
        site.auth.require(request)
        return JSONResponse(site.job_data(site.get_job_or_404(job_id), since))

    @app.get("/api/jobs/{job_id}/icon.png")
    def job_icon(request: Request, job_id: str) -> FileResponse:
        """The icon of the app a job is working on."""
        site.auth.require(request)
        path = services.store.icon_path(site.get_job_or_404(job_id).id)
        if not path.is_file():
            raise HTTPException(NOT_FOUND, "No icon")
        # The browser may keep the icon for a day (86,400 seconds) instead of asking again.
        return FileResponse(path, media_type="image/png", headers={"Cache-Control": "private, max-age=86400"})

    @app.get("/api/jobs/{job_id}/log.txt")
    def job_log(request: Request, job_id: str) -> Response:
        """The job's log as a text file to download."""
        site.auth.require(request)
        job = site.get_job_or_404(job_id)
        lines = [_log_line(entry) for entry in job.log]
        return Response(
            "\n".join(lines) + "\n",
            media_type="text/plain",
            headers={"Content-Disposition": f'attachment; filename="{job.id}.log"'},
        )

    @app.post("/api/jobs/{job_id}/options")
    async def job_options(request: Request, job_id: str) -> JSONResponse:
        """The settings the user chose on the review page; signing continues with them."""
        site.require_signing(request)
        job = site.get_job_or_404(job_id)
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise OptionsError("Expected a JSON object")
            payload.pop("remember", None)  # ignore a setting old pages used to send
            options = SigningOptions.from_dict(payload)
            services.runner.continue_with(job, options)
        except (OptionsError, ValueError) as exc:
            raise HTTPException(BAD_REQUEST, str(exc)) from exc
        return JSONResponse({"ok": True})

    @app.post("/api/jobs/{job_id}/attachments")
    async def job_attachment(request: Request, job_id: str, file: UploadFile) -> JSONResponse:
        """A tweak or icon file the user adds while reviewing the settings."""
        site.auth.require(request)
        job = site.get_job_or_404(job_id)
        if job.state is not JobState.REVIEW:
            raise HTTPException(CONFLICT, "Files can only be added while the job waits for options")
        name = _safe_filename(file.filename or "file")
        if not name.lower().endswith(TWEAK_SUFFIXES + ICON_SUFFIXES):
            raise HTTPException(BAD_REQUEST, "Supported files: .dylib, .deb, .png")
        folder = services.runner.work_dir(job.id) / "attachments"
        folder.mkdir(parents=True, exist_ok=True)
        with (folder / name).open("wb") as saved:
            while chunk := await file.read(ONE_MEGABYTE):
                await asyncio.to_thread(saved.write, chunk)
        if name not in job.attachments:
            job.attachments.append(name)
        services.store.write(job, "info", f"Attached {name}")
        return JSONResponse({"name": name})

    @app.post("/api/jobs/{job_id}/cancel")
    def job_cancel(request: Request, job_id: str) -> JSONResponse:
        site.auth.require(request)
        services.runner.cancel(site.get_job_or_404(job_id))
        return JSONResponse({"ok": True})

    @app.delete("/api/jobs/{job_id}")
    def job_delete(request: Request, job_id: str) -> JSONResponse:
        """Delete a finished job and its log (the signed app stays in the library)."""
        site.auth.require(request)
        job = site.get_job_or_404(job_id)
        if not job.state.finished:
            raise HTTPException(CONFLICT, "Cancel the job first")
        services.store.delete(job_id)
        return JSONResponse({"ok": True})

    @app.post("/api/builds/{build_id}/resign")
    async def build_resign(request: Request, build_id: str, review: int = 0) -> JSONResponse:
        """Sign the kept source IPA of a build again with that build's options (or review them first)."""
        site.require_signing(request)
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(NOT_FOUND, "Unknown build")
        source = services.library.source_path(build)
        if not build.has_source or not source.is_file():
            raise HTTPException(CONFLICT, "The original IPA of this build is no longer stored; please upload it again")
        job = Job(id=Job.new_id(), filename=build.source or "source.ipa", review_requested=bool(review))
        job.source_build = build.build_id
        work = services.runner.work_dir(job.id)
        work.mkdir(parents=True)
        target = work / "upload.ipa"
        await _hard_link_or_copy(source, target, site.config_lock)
        size = target.stat().st_size
        job.upload = {"bytes": size, "seconds": 0, "mb_per_s": None, "reused": True}
        services.store.add(job)
        services.store.start_stage(job, "upload")
        services.store.finish_stage(job, "upload", f"reused the stored IPA ({_human_bytes(size)})")
        log.info("Signing %s again from build %s", build.name, build.build_id, extra={"job_id": job.id})
        try:
            options = SigningOptions.from_dict(build.signing_options).without_attachments()
        except OptionsError:
            options = SigningOptions()  # builds from older versions may carry unknown options
        services.runner.submit(job, target, options)
        return JSONResponse({"job": job.id, "url": f"/jobs/{job.id}"})

    @app.delete("/api/builds/{build_id}")
    def build_delete(request: Request, build_id: str) -> JSONResponse:
        site.auth.require(request)
        if not services.library.delete(build_id):
            raise HTTPException(NOT_FOUND, "Unknown build")
        return JSONResponse({"ok": True})

    @app.get("/api/builds/{build_id}/download")
    def build_download(request: Request, build_id: str) -> FileResponse:
        """Download a signed app as an .ipa file."""
        site.auth.require(request)
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(NOT_FOUND, "Unknown build")
        filename = f"{UNSAFE_FILENAME_CHARACTERS.sub('_', build.name)}-{build.version}-signed.ipa"
        return FileResponse(services.library.ipa_path(build), filename=filename, media_type="application/octet-stream")

    @app.get("/api/status")
    def status_json(request: Request, refresh: int = 0) -> JSONResponse:
        site.auth.require(request)
        return JSONResponse(services.status(refresh=bool(refresh)))

    @app.get("/healthz")
    def healthz() -> dict[str, Any]:
        return {"ok": True, "version": __version__, "busy": services.runner.busy_job is not None}


def _add_install_links(app: FastAPI, site: Site) -> None:
    """Public install links: the token is the secret, because iOS fetches these without logging in."""
    services = site.services

    @app.get("/i/{token}", response_class=HTMLResponse)
    def install_page(request: Request, token: str) -> HTMLResponse:
        build = site.get_build_by_token_or_404(token)
        return site.render(request, "install.html", build=site.build_view(build))

    @app.get("/i/{token}/manifest.plist")
    def manifest(token: str) -> Response:
        """The file iOS reads to learn what to install and where to download it."""
        build = site.get_build_by_token_or_404(token)
        assets = [{"kind": "software-package", "url": f"{site.install_page_url(token)}/app.ipa"}]
        if build.has_icon:
            icon = f"{site.install_page_url(token)}/icon.png"
            assets += [{"kind": "display-image", "url": icon}, {"kind": "full-size-image", "url": icon}]
        body = plistlib.dumps(
            {
                "items": [
                    {
                        "assets": assets,
                        "metadata": {
                            "bundle-identifier": build.bundle_id,
                            "bundle-version": build.version,
                            "kind": "software",
                            "title": build.name,
                        },
                    }
                ]
            }
        )
        log.info("Install requested for %s %s", build.name, build.version)
        return Response(body, media_type="application/xml")

    @app.get("/i/{token}/app.ipa")
    def ipa(token: str) -> FileResponse:
        build = site.get_build_by_token_or_404(token)
        return FileResponse(services.library.ipa_path(build), media_type="application/octet-stream")

    @app.get("/i/{token}/icon.png")
    def icon(token: str) -> FileResponse:
        """The icon of a signed app, for the install page."""
        build = site.get_build_by_token_or_404(token)
        path = services.library.icon_path(build)
        if not path.is_file():
            raise HTTPException(NOT_FOUND)
        return FileResponse(path, media_type="image/png")

    @app.get("/i/{token}/qr.svg")
    def qr(token: str) -> Response:
        site.get_build_by_token_or_404(token)
        return Response(_qr_code_svg(site.install_page_url(token)), media_type="image/svg+xml")
