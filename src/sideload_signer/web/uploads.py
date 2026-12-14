"""Fixed-length tus uploads. Only a complete IPA becomes a signing job."""

from __future__ import annotations

import asyncio
import json
import re
import shutil
import time
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager, suppress
from pathlib import Path
from typing import TYPE_CHECKING

from fastapi import APIRouter, FastAPI, HTTPException, Request, Response
from starlette.requests import ClientDisconnect

from ..jobs import Job
from ..pipeline import make_upload_callback

if TYPE_CHECKING:
    from .app import Site

VERSION = "1.0.0"
HEADERS = {"Tus-Resumable": VERSION, "Cache-Control": "no-store"}
DAY = 86400
UPLOAD_ID = re.compile(r"[0-9]{8}-[0-9]{6}-[a-f0-9]{6}")


def _number(request: Request, header: str) -> int:
    value = request.headers.get(header, "")
    if not re.fullmatch(r"[0-9]{1,18}", value):
        raise HTTPException(400, f"Invalid {header}.", headers=HEADERS)
    return int(value)


def _check_version(request: Request) -> None:
    if request.headers.get("Tus-Resumable") != VERSION:
        raise HTTPException(412, "Expected tus 1.0.0.", headers={**HEADERS, "Tus-Version": VERSION})


def add_upload_routes(app: FastAPI, site: Site, safe_filename: Callable[[str], str]) -> None:
    services = site.services
    root = site.settings.data_dir / "uploads"
    # All mutations run on the app's event loop. Never allow a second writer or
    # cleanup to race a streaming PATCH while it is awaiting network or disk.
    writing: set[str] = set()

    async def expire_uploads() -> None:
        while True:
            if root.is_dir():
                cutoff = time.time() - DAY
                for folder in root.iterdir():
                    if folder.name in writing or not UPLOAD_ID.fullmatch(folder.name):
                        continue
                    data = folder / "file"
                    if (data if data.exists() else folder).stat().st_mtime < cutoff:
                        shutil.rmtree(folder, ignore_errors=True)
            await asyncio.sleep(3600)

    @asynccontextmanager
    async def lifespan(_: FastAPI) -> AsyncIterator[None]:
        cleanup = asyncio.create_task(expire_uploads())
        try:
            yield
        finally:
            cleanup.cancel()
            with suppress(asyncio.CancelledError):
                await cleanup

    router = APIRouter(prefix="/api/uploads", lifespan=lifespan)

    def check_size(size: int) -> None:
        if size > site.settings.max_upload_bytes:
            raise HTTPException(
                413, f"The file is larger than the limit of {site.settings.max_upload_mb} MB", headers=HEADERS
            )

    def session(upload_id: str) -> Path:
        if not UPLOAD_ID.fullmatch(upload_id):
            raise HTTPException(404, headers=HEADERS)
        if upload_id in writing:
            raise HTTPException(423, "Upload busy.", headers=HEADERS)
        folder = root / upload_id
        data = folder / "file"
        if not data.exists():
            raise HTTPException(404, headers=HEADERS)
        if data.stat().st_mtime < time.time() - DAY:
            shutil.rmtree(folder)
            raise HTTPException(410, "Upload expired.", headers=HEADERS)
        return folder

    @router.options("")
    async def options() -> Response:
        return Response(
            status_code=204,
            headers={
                **HEADERS,
                "Tus-Version": VERSION,
                "Tus-Extension": "creation,termination",
                "Tus-Max-Size": str(site.settings.max_upload_bytes),
            },
        )

    @router.post("")
    async def create(request: Request, filename: str = "upload.ipa") -> Response:
        site.require_signing(request, inspect=site.inspection_only())
        _check_version(request)
        name = safe_filename(filename)
        if not name.lower().endswith(".ipa"):
            raise HTTPException(400, "Please upload an .ipa file.", headers=HEADERS)
        length = _number(request, "Upload-Length")
        check_size(length)
        if length < 2:
            raise HTTPException(400, "The IPA must be at least two bytes long.", headers=HEADERS)
        # A proxy can forward an empty POST with chunked framing. Reject actual
        # data on the first chunk without buffering the entire request.
        try:
            async for chunk in request.stream():
                if chunk:
                    raise HTTPException(400, "Create the upload session without a request body.", headers=HEADERS)
        except ClientDisconnect:
            return Response(status_code=499, headers=HEADERS)
        root.mkdir(exist_ok=True, parents=True)
        folder = root / Job.new_id()
        folder.mkdir()
        (folder / "meta.json").write_text(json.dumps({"filename": name, "length": length, "started": time.time()}))
        (folder / "file").touch()
        return Response(status_code=201, headers={**HEADERS, "Location": f"/api/uploads/{folder.name}"})

    @router.head("/{upload_id}")
    async def offset(request: Request, upload_id: str) -> Response:
        site.auth.require(request)
        _check_version(request)
        folder = session(upload_id)
        length = json.loads((folder / "meta.json").read_text())["length"]
        return Response(
            headers={**HEADERS, "Upload-Length": str(length), "Upload-Offset": str((folder / "file").stat().st_size)}
        )

    @router.patch("/{upload_id}")
    async def append(request: Request, upload_id: str) -> Response:
        site.auth.require(request)
        _check_version(request)
        if request.headers.get("content-type") != "application/offset+octet-stream":
            raise HTTPException(415, headers=HEADERS)
        folder = session(upload_id)
        length = json.loads((folder / "meta.json").read_text())["length"]
        check_size(length)
        target = folder / "file"
        received = target.stat().st_size
        if _number(request, "Upload-Offset") != received:
            raise HTTPException(409, "Offset changed.", headers=HEADERS)
        writing.add(upload_id)
        try:
            with target.open("ab") as stream:
                async for chunk in request.stream():
                    received += len(chunk)
                    check_size(received)
                    if received > length:
                        raise HTTPException(413, "Upload exceeds its declared length.", headers=HEADERS)
                    await asyncio.to_thread(stream.write, chunk)
        except ClientDisconnect:
            # Pause and network loss both close the connection. Keep all bytes
            # already written so the next HEAD reports the true resume offset.
            return Response(status_code=499, headers=HEADERS)
        finally:
            writing.remove(upload_id)
        return Response(status_code=204, headers={**HEADERS, "Upload-Offset": str(received)})

    @router.delete("/{upload_id}")
    async def cancel(request: Request, upload_id: str) -> Response:
        site.auth.require(request)
        _check_version(request)
        shutil.rmtree(session(upload_id))
        return Response(status_code=204, headers=HEADERS)

    @router.post("/{upload_id}/finish")
    async def finish(request: Request, upload_id: str) -> dict[str, str]:
        site.require_signing(request, inspect=site.inspection_only())
        result = {"job": upload_id, "url": f"/jobs/{upload_id}"}
        # A completed handoff consumes the session file. A job alone can be
        # visible before the runner has queued it.
        if services.store.get(upload_id) and not (root / upload_id / "file").exists():
            return result
        folder = session(upload_id)
        meta = json.loads((folder / "meta.json").read_text())
        source = folder / "file"
        size = source.stat().st_size
        check_size(size)
        if size != meta["length"]:
            raise HTTPException(409, "Upload is incomplete.")
        with source.open("rb") as stream:
            signature = stream.read(2)
        if signature != b"PK":
            shutil.rmtree(folder)
            raise HTTPException(400, "This is not an IPA (not a ZIP archive)")
        job = Job(id=upload_id, filename=meta["filename"], review_requested=True)
        work = services.runner.work_dir(upload_id)
        work.mkdir(parents=True, exist_ok=True)
        target = work / "upload.ipa"
        source.replace(target)
        try:
            services.store.add(job)
            services.store.start_stage(job, "upload")
            make_upload_callback(services.store, job)(size, max(time.time() - meta["started"], 0.001))
            services.store.finish_stage(job, "upload", f"{size:,} bytes")
            services.runner.submit(job, target)
        except Exception as exc:
            # submit queues the job as its last operation. Until it returns,
            # roll back both the file move and any partially saved job.
            try:
                target.replace(source)
            finally:
                services.store.delete(job.id)
            raise HTTPException(500, "Could not queue the upload. Retry to finish.") from exc
        shutil.rmtree(folder, ignore_errors=True)
        return result

    app.include_router(router)
