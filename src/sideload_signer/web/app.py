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
from datetime import datetime
from pathlib import Path
from typing import Annotated, Any

import segno
from fastapi import FastAPI, Form, HTTPException, Request, UploadFile
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse, RedirectResponse, Response
from fastapi.staticfiles import StaticFiles
from fastapi.templating import Jinja2Templates

from .. import __version__
from ..config import ConfigError
from ..jobs import Job, JobState, StageState
from ..library import Build
from ..pipeline import make_upload_callback
from ..services import Services
from ..signing.options import ICON_SUFFIXES, TWEAK_SUFFIXES, OptionsError, SigningOptions
from .auth import COOKIE, Auth, hash_password
from .settings import read_settings

log = logging.getLogger(__name__)
HERE = Path(__file__).parent
SAFE_NAME = re.compile(r"[^A-Za-z0-9._ ()+-]+")


def _human_bytes(value: float | int | None) -> str:
    if value is None:
        return "–"
    size = float(value)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if size < 1000 or unit == "TB":
            return f"{size:.0f} {unit}" if unit in ("B", "KB") else f"{size:.1f} {unit}"
        size /= 1000
    return f"{size:.1f} TB"


def _ago(ts: float | None) -> str:
    if not ts:
        return "–"
    delta = time.time() - ts
    if delta < 60:
        return "just now"
    for seconds, unit in ((86400, "day"), (3600, "hour"), (60, "minute")):
        if delta >= seconds:
            n = int(delta // seconds)
            return f"{n} {unit}{'s' if n != 1 else ''} ago"
    return "–"


def _date(value: str | float | None) -> str:
    if not value:
        return "–"
    dt = datetime.fromtimestamp(value) if isinstance(value, int | float) else datetime.fromisoformat(value)
    return dt.strftime("%d %b %Y")


def _days_left(value: str | float | None) -> int | None:
    """Whole days until ``value`` (negative once it has passed), or None without a date."""
    if not value:
        return None
    dt = datetime.fromtimestamp(value) if isinstance(value, int | float) else datetime.fromisoformat(value)
    now = datetime.now(dt.tzinfo) if dt.tzinfo else datetime.now()
    return (dt - now).days


# Plain-language job states, shared by every page (job.js keeps the same wording).
STATE_LABELS = {
    "queued": "Waiting",
    "running": "Working",
    "review": "Waiting for you",
    "done": "Ready to install",
    "failed": "Didn't work",
    "cancelled": "Cancelled",
}


class _Assets(StaticFiles):
    """Static files. A URL with ?v= names one version of the file, so browsers keep it for a year.
    Files without it (the font, the favicon) are kept for a week."""

    def __init__(self, directory: Path, *, immutable: bool) -> None:
        super().__init__(directory=directory)
        self.immutable = immutable

    async def get_response(self, path: str, scope: Any) -> Response:
        response = await super().get_response(path, scope)
        if self.immutable and response.status_code == 200:
            versioned = b"v=" in scope.get("query_string", b"")
            response.headers["Cache-Control"] = (
                "public, max-age=31536000, immutable" if versioned else "public, max-age=604800"
            )
        return response


def _asset_version(directory: Path) -> str:
    """A short hash of every static file, so their URLs change whenever one of them does.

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
    auth = Auth(services.settings)
    config_lock = asyncio.Lock()
    templates = Jinja2Templates(directory=HERE / "templates")
    templates.env.globals.update(
        version=__version__,
        asset_version=_asset_version(HERE / "static"),
        team_id=services.provisioner.team_id if services.provisioner else "",
        state_labels=STATE_LABELS,
        development=development,
    )
    templates.env.filters.update(bytes=_human_bytes, ago=_ago, date=_date, days_left=_days_left)

    app = FastAPI(title="Sideload Signer", version=__version__, docs_url=None, redoc_url=None, openapi_url=None)
    app.mount("/static", _Assets(HERE / "static", immutable=not development), name="static")

    async def save_settings(changes: dict[str, str], uploads: dict[str, bytes]) -> None:
        nonlocal auth
        await asyncio.to_thread(services.configure, changes, uploads)
        auth = await asyncio.to_thread(Auth, services.settings)
        templates.env.globals["team_id"] = services.provisioner.team_id if services.provisioner else ""

    def inspection_only() -> bool:
        return development and not services.ready

    def require_signing(request: Request, *, inspect: bool = False) -> None:
        auth.require(request)
        if config_lock.locked():
            raise HTTPException(409, "Wait for settings to finish saving.")
        if not inspect and not services.ready:
            raise HTTPException(409, "Finish configuring signing in Settings first.")

    def install_url(build: Build) -> str:
        manifest = f"{services.settings.public_url}/i/{build.token}/manifest.plist"
        return "itms-services://?action=download-manifest&url=" + urllib.parse.quote(manifest, safe="")

    def build_view(build: Build) -> dict[str, Any]:
        data = build.to_dict()
        data.update(
            install_url=install_url(build),
            page_url=f"{services.settings.public_url}/i/{build.token}",
            icon_url=f"/i/{build.token}/icon.png" if build.has_icon else "",
        )
        return data

    def render(request: Request, template: str, **context: Any) -> HTMLResponse:
        context["inspection_only"] = inspection_only()
        return templates.TemplateResponse(request, template, context)

    def page_guard(request: Request) -> RedirectResponse | None:
        if not auth.is_logged_in(request):
            return RedirectResponse(f"/login?next={urllib.parse.quote(request.url.path)}", status_code=303)
        return None

    def job_data(job: Job, since: int = 0) -> dict[str, Any]:
        """The job as the job page shows it, with its queue position and signed app."""
        data = job.to_dict(log_since=max(since, 0))
        data["queue_position"] = services.runner.queue_position(job.id)
        if job.build_id and (build := services.library.get(job.build_id)):
            data["build"] = build_view(build)
        return data

    def get_job(job_id: str) -> Job:
        job = services.store.get(job_id)
        if job is None:
            raise HTTPException(404, "Unknown job")
        return job

    # --- auth --------------------------------------------------------------------------------

    def login_destination(path: str) -> str:
        """Build redirects from named page routes only."""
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
        return render(request, "login.html", setup=auth.setup, next=login_destination(next), failed=failed)

    @app.post("/login")
    async def login(
        request: Request,
        password: Annotated[str, Form()] = "",
        new_password: Annotated[str, Form()] = "",
        target: Annotated[str, Form(alias="next")] = "/",
    ) -> RedirectResponse:
        current = auth
        target = login_destination(target)
        if not await asyncio.to_thread(current.check_password, password):
            log.warning("Failed login from %s", request.client.host if request.client else "?")
            await asyncio.sleep(1.5)
            return RedirectResponse(f"/login?failed=1&next={urllib.parse.quote(target)}", status_code=303)
        async with config_lock:
            if auth is not current:
                return RedirectResponse("/login", status_code=303)
            if auth.setup:
                if len(new_password) < 8 or auth.check_password(new_password):
                    return RedirectResponse("/login?failed=2", status_code=303)
                digest = await asyncio.to_thread(hash_password, new_password)
                await save_settings({"password_hash": digest}, {})
                target = "/settings"
            if target == "/" and not services.ready:
                target = "/settings"
            response = RedirectResponse(target, status_code=303)
            auth.set_cookie(response, request)
        return response

    @app.post("/logout")
    def logout() -> RedirectResponse:
        response = RedirectResponse("/login", status_code=303)
        response.delete_cookie(COOKIE)
        return response

    # --- pages -------------------------------------------------------------------------------

    @app.get("/", response_class=HTMLResponse)
    def dashboard(request: Request) -> Response:
        if redirect := page_guard(request):
            return redirect
        apps = [
            (build_view(latest), [build_view(b) for b in older]) for latest, older in services.library.latest_per_app()
        ]
        jobs = [j for j in services.store.all()[:12]]
        return render(
            request,
            "dashboard.html",
            status=services.status(),
            apps=apps,
            jobs=jobs,
            max_upload=services.settings.max_upload_mb * 1_000_000,
        )

    @app.get("/jobs/{job_id}", response_class=HTMLResponse)
    def job_page(request: Request, job_id: str) -> Response:
        if redirect := page_guard(request):
            return redirect
        job = get_job(job_id)
        return render(request, "job.html", job=job, initial=job_data(job))

    @app.get("/jobs", response_class=HTMLResponse)
    def jobs_page(request: Request) -> Response:
        if redirect := page_guard(request):
            return redirect
        return render(request, "jobs.html", jobs=services.store.all())

    @app.get("/builds/{build_id}", response_class=HTMLResponse)
    def build_page(request: Request, build_id: str) -> Response:
        if redirect := page_guard(request):
            return redirect
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(404, "Unknown build")
        return render(request, "build.html", build=build_view(build))

    @app.get("/status", response_class=HTMLResponse)
    def status_page(request: Request, refresh: int = 0) -> Response:
        if redirect := page_guard(request):
            return redirect
        return render(request, "status.html", status=services.status(refresh=bool(refresh)), settings=services.settings)

    # --- API ---------------------------------------------------------------------------------

    @app.get("/settings", response_class=HTMLResponse)
    def settings_page(request: Request, saved: int = 0) -> Response:
        if redirect := page_guard(request):
            return redirect
        return render(
            request,
            "settings.html",
            settings=services.settings,
            locked=services.settings.locked,
            identity=services.identity,
            ready=services.ready,
            saved=saved,
        )

    @app.post("/api/settings")
    async def update_settings(request: Request) -> JSONResponse:
        auth.require(request)
        try:
            changes, uploads = await read_settings(request)
            async with config_lock:
                auth.require(request)
                await save_settings(changes, uploads)
                response = JSONResponse({"ok": True})
                auth.set_cookie(response, request)
                return response
        except ConfigError as exc:
            raise HTTPException(400, str(exc)) from exc
        except OSError as exc:
            raise HTTPException(500, "Cannot save settings. Check data folder permissions and space.") from exc

    @app.post("/api/uploads")
    async def upload(request: Request, filename: str = "upload.ipa", review: int = 1) -> JSONResponse:
        """Receive an IPA. By default the job stops after reading the app so the user can check the
        settings first; API clients may pass ``review=0`` to sign straight away."""
        inspect = inspection_only()
        require_signing(request, inspect=inspect)
        name = SAFE_NAME.sub("_", Path(filename).name)[:120] or "upload.ipa"
        if not name.lower().endswith(".ipa"):
            raise HTTPException(400, "Please upload an .ipa file")
        limit = services.settings.max_upload_mb * 1_000_000
        declared = int(request.headers.get("content-length") or 0)
        if declared > limit:
            raise HTTPException(413, f"The file is larger than the limit of {services.settings.max_upload_mb} MB")

        job = Job(id=Job.new_id(), filename=name, review_requested=inspect or bool(review))
        work = services.runner.work_dir(job.id)
        work.mkdir(parents=True)
        target = work / "upload.ipa"
        services.store.add(job)
        services.store.start_stage(job, "upload")

        def abort(status: int, message: str) -> HTTPException:
            shutil.rmtree(work, ignore_errors=True)
            job.state, job.error, job.finished = JobState.FAILED, message, time.time()
            services.store.finish_stage(job, "upload", message, StageState.FAILED)
            return HTTPException(status, message)

        progress = make_upload_callback(services.store, job)
        started = time.monotonic()
        received, first = 0, b""
        last_report = 0.0
        too_large = f"The file is larger than the limit of {services.settings.max_upload_mb} MB"
        try:
            with target.open("wb") as fh:
                async for chunk in request.stream():
                    if not first:
                        first = chunk[:4]
                    received += len(chunk)
                    if received > limit:
                        raise abort(413, too_large)
                    fh.write(chunk)
                    now = time.monotonic()
                    if now - last_report > 1:
                        last_report = now
                        progress(received, now - started)
        except HTTPException:
            raise
        except Exception as exc:  # client disconnected mid-upload
            log.warning(
                "Upload of %s aborted after %s: %s", name, _human_bytes(received), exc, extra={"job_id": job.id}
            )
            raise abort(400, "Upload aborted") from exc
        seconds = max(time.monotonic() - started, 0.001)
        if not first.startswith(b"PK"):
            raise abort(400, "This is not an IPA (not a ZIP archive)")
        progress(received, seconds)
        services.store.finish_stage(job, "upload", f"{_human_bytes(received)} at {received / 1e6 / seconds:.1f} MB/s")
        log.info("Received %s (%s) in %.1f s", name, _human_bytes(received), seconds, extra={"job_id": job.id})
        services.runner.submit(job, target)
        return JSONResponse({"job": job.id, "url": f"/jobs/{job.id}"})

    @app.get("/api/jobs/{job_id}")
    def job_json(request: Request, job_id: str, since: int = 0) -> JSONResponse:
        auth.require(request)
        return JSONResponse(job_data(get_job(job_id), since))

    @app.get("/api/jobs/{job_id}/icon.png")
    def job_icon(request: Request, job_id: str) -> FileResponse:
        auth.require(request)
        path = services.store.icon_path(get_job(job_id).id)
        if not path.is_file():
            raise HTTPException(404, "No icon")
        return FileResponse(path, media_type="image/png", headers={"Cache-Control": "private, max-age=86400"})

    @app.get("/api/jobs/{job_id}/log.txt")
    def job_log(request: Request, job_id: str) -> Response:
        auth.require(request)
        job = get_job(job_id)
        lines = [
            f"{datetime.fromtimestamp(e.t):%Y-%m-%d %H:%M:%S} {e.level.upper():7} {e.stage:9} {e.message}"
            for e in job.log
        ]
        return Response(
            "\n".join(lines) + "\n",
            media_type="text/plain",
            headers={"Content-Disposition": f'attachment; filename="{job.id}.log"'},
        )

    @app.post("/api/jobs/{job_id}/options")
    async def job_options(request: Request, job_id: str) -> JSONResponse:
        require_signing(request)
        job = get_job(job_id)
        try:
            payload = await request.json()
            if not isinstance(payload, dict):
                raise OptionsError("Expected a JSON object")
            payload.pop("remember", None)  # sent by older pages; options are no longer stored per app
            options = SigningOptions.from_dict(payload)
            services.runner.continue_with(job, options)
        except (OptionsError, ValueError) as exc:
            raise HTTPException(400, str(exc)) from exc
        return JSONResponse({"ok": True})

    @app.post("/api/jobs/{job_id}/attachments")
    async def job_attachment(request: Request, job_id: str, file: UploadFile) -> JSONResponse:
        auth.require(request)
        job = get_job(job_id)
        if job.state is not JobState.REVIEW:
            raise HTTPException(409, "Files can only be added while the job waits for options")
        name = SAFE_NAME.sub("_", Path(file.filename or "file").name)[:120]
        if not name.lower().endswith(TWEAK_SUFFIXES + ICON_SUFFIXES):
            raise HTTPException(400, "Supported files: .dylib, .deb, .png")
        folder = services.runner.work_dir(job.id) / "attachments"
        folder.mkdir(parents=True, exist_ok=True)
        with (folder / name).open("wb") as fh:
            while chunk := await file.read(1024 * 1024):
                fh.write(chunk)
        if name not in job.attachments:
            job.attachments.append(name)
        services.store.write(job, "info", f"Attached {name}")
        return JSONResponse({"name": name})

    @app.post("/api/jobs/{job_id}/cancel")
    def job_cancel(request: Request, job_id: str) -> JSONResponse:
        auth.require(request)
        services.runner.cancel(get_job(job_id))
        return JSONResponse({"ok": True})

    @app.delete("/api/jobs/{job_id}")
    def job_delete(request: Request, job_id: str) -> JSONResponse:
        auth.require(request)
        job = get_job(job_id)
        if not job.state.finished:
            raise HTTPException(409, "Cancel the job first")
        services.store.delete(job_id)
        return JSONResponse({"ok": True})

    @app.post("/api/builds/{build_id}/resign")
    async def build_resign(request: Request, build_id: str, review: int = 0) -> JSONResponse:
        """Sign the kept source IPA of a build again with that build's options (or review them first)."""
        require_signing(request)
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(404, "Unknown build")
        source = services.library.source_path(build)
        if not build.has_source or not source.is_file():
            raise HTTPException(409, "The original IPA of this build is no longer stored; please upload it again")
        job = Job(id=Job.new_id(), filename=build.source or "source.ipa", review_requested=bool(review))
        job.source_build = build.build_id
        work = services.runner.work_dir(job.id)
        work.mkdir(parents=True)
        target = work / "upload.ipa"
        try:
            os.link(source, target)  # same file system: instant and no extra space
        except OSError:
            async with config_lock:
                await asyncio.to_thread(shutil.copyfile, source, target)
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
        auth.require(request)
        if not services.library.delete(build_id):
            raise HTTPException(404, "Unknown build")
        return JSONResponse({"ok": True})

    @app.get("/api/builds/{build_id}/download")
    def build_download(request: Request, build_id: str) -> FileResponse:
        auth.require(request)
        build = services.library.get(build_id)
        if build is None:
            raise HTTPException(404, "Unknown build")
        filename = f"{SAFE_NAME.sub('_', build.name)}-{build.version}-signed.ipa"
        return FileResponse(services.library.ipa_path(build), filename=filename, media_type="application/octet-stream")

    @app.get("/api/status")
    def status_json(request: Request, refresh: int = 0) -> JSONResponse:
        auth.require(request)
        return JSONResponse(services.status(refresh=bool(refresh)))

    @app.get("/healthz")
    def healthz() -> dict[str, Any]:
        return {"ok": True, "version": __version__, "busy": services.runner.busy_job is not None}

    # --- public install endpoints (the token is the secret; iOS fetches these itself) -------

    def build_by_token(token: str) -> Build:
        build = services.library.by_token(token)
        if build is None:
            raise HTTPException(404, "Unknown or deleted build")
        return build

    @app.get("/i/{token}", response_class=HTMLResponse)
    def install_page(request: Request, token: str) -> HTMLResponse:
        build = build_by_token(token)
        return render(request, "install.html", build=build_view(build))

    @app.get("/i/{token}/manifest.plist")
    def manifest(token: str) -> Response:
        build = build_by_token(token)
        assets = [{"kind": "software-package", "url": f"{services.settings.public_url}/i/{token}/app.ipa"}]
        if build.has_icon:
            icon = f"{services.settings.public_url}/i/{token}/icon.png"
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
        build = build_by_token(token)
        return FileResponse(services.library.ipa_path(build), media_type="application/octet-stream")

    @app.get("/i/{token}/icon.png")
    def icon(token: str) -> FileResponse:
        build = build_by_token(token)
        path = services.library.icon_path(build)
        if not path.is_file():
            raise HTTPException(404)
        return FileResponse(path, media_type="image/png")

    @app.get("/i/{token}/qr.svg")
    def qr(token: str) -> Response:
        build_by_token(token)
        buf = io.BytesIO()
        segno.make(f"{services.settings.public_url}/i/{token}", error="m").save(
            buf, kind="svg", scale=6, border=2, dark="#111", light="#fff"
        )
        return Response(buf.getvalue(), media_type="image/svg+xml")

    return app
