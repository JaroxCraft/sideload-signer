"""Bounded multipart input for the owner settings page."""

from __future__ import annotations

import asyncio

from fastapi import HTTPException, Request
from starlette.datastructures import UploadFile
from starlette.formparsers import MultiPartException, MultiPartParser

from ..config import ConfigError
from .auth import hash_password

FIELDS = ("PUBLIC_URL", "ASC_KEY_ID", "ASC_ISSUER_ID", "KEEP_BUILDS", "MAX_UPLOAD_MB", "ZIP_LEVEL", "SESSION_DAYS")
MAX_BYTES = 1024 * 1024


async def read_settings(request: Request) -> tuple[dict[str, str], dict[str, bytes]]:
    async def bounded():
        size = 0
        async for chunk in request.stream():
            size += len(chunk)
            if size > MAX_BYTES:
                raise MultiPartException("Settings uploads must total less than 1 MiB.")
            yield chunk

    if not request.headers.get("content-type", "").startswith("multipart/form-data"):
        raise HTTPException(400, "Expected multipart form data.")
    parser = MultiPartParser(request.headers, bounded(), max_files=2, max_fields=16)
    try:
        form = await parser.parse()
    except MultiPartException as exc:
        raise HTTPException(400, exc.message) from exc
    try:

        def value(name: str) -> str:
            raw = form.get(name, "")
            if not isinstance(raw, str) or len(raw) > 2048:
                raise ConfigError(f"Invalid value for {name}")
            return raw

        changes = {name: value(name).strip() for name in FIELDS if name in form}
        if "ZIP_LEVEL" in changes and changes["ZIP_LEVEL"] not in set("0123456789"):
            raise ConfigError("Compression must be between 0 and 9.")
        if "SESSION_DAYS" in changes:
            days = changes["SESSION_DAYS"]
            if not days.isascii() or not days.isdecimal() or not 1 <= int(days) <= 3650:
                raise ConfigError("Login lifetime must be between 1 and 3650 days.")
        if password := value("APP_PASSWORD"):
            if len(password) < 8:
                raise ConfigError("Choose a login password with at least 8 characters.")
            changes["password_hash"] = await asyncio.to_thread(hash_password, password)
        if password := value("CERT_P12_PASSWORD"):
            changes["CERT_P12_PASSWORD"] = password
        elif value("clear_password"):
            changes["CERT_P12_PASSWORD"] = ""

        uploads = {}
        for name in ("CERT_P12", "ASC_KEY_FILE"):
            file = form.get(name)
            if isinstance(file, UploadFile) and file.filename:
                content = await file.read()
                if not content or value("remove_" + name):
                    raise ConfigError("Choose a non-empty file or remove the existing one.")
                uploads[name] = content
            elif value("remove_" + name):
                uploads[name] = b""
        return changes, uploads
    finally:
        await form.close()
