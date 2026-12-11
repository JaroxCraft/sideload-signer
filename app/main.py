"""Web UI: upload an IPA, watch it get signed, install it on the iPhone via OTA."""
from __future__ import annotations

import asyncio
import hashlib
import hmac
import html
import os
import plistlib
import time
import urllib.parse
import uuid
from pathlib import Path

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse, RedirectResponse, Response

from .signer import Config, Signer

cfg = Config.from_env()
signer = Signer(cfg)
app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)

PASSWORD = Path(os.environ["APP_PASSWORD_FILE"]).read_text().strip() if os.environ.get("APP_PASSWORD_FILE") \
    else os.environ.get("APP_PASSWORD", "")
SESSION_KEY = hashlib.sha256(b"sideload-signer-session:" + PASSWORD.encode()).digest()  # new password = new sessions
SESSION_DAYS = 30
COOKIE_SECURE = os.environ.get("COOKIE_SECURE", "1") != "0"
STATIC = Path(__file__).parent / "static"
_status_cache: dict = {"at": 0.0, "value": None}


# --- auth -------------------------------------------------------------------------

def _sign(value: str) -> str:
    return hmac.new(SESSION_KEY, value.encode(), hashlib.sha256).hexdigest()


def _logged_in(request: Request) -> bool:
    raw = request.cookies.get("session", "")
    exp, _, sig = raw.partition(".")
    return bool(exp.isdigit() and int(exp) > time.time() and hmac.compare_digest(sig, _sign(exp)))


def _require(request: Request) -> None:
    if not _logged_in(request):
        raise HTTPException(401)


# --- pages ------------------------------------------------------------------------

def _page(body: str) -> HTMLResponse:
    css = (STATIC / "style.css").read_text()
    return HTMLResponse(f"""<!doctype html><html lang="de"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>Sideload</title>
<style>{css}</style></head>
<body><main>{body}</main></body></html>""")


@app.get("/static/{name}")
def static(name: str):
    path = (STATIC / name).resolve()
    if path.parent != STATIC.resolve() or not path.is_file():
        raise HTTPException(404)
    return FileResponse(path)


@app.get("/", response_class=HTMLResponse)
def index(request: Request):
    if not _logged_in(request):
        return _page("""<h1>Sideload</h1><form method="post" action="/login" class="card">
<label>Passwort<input type="password" name="password" autofocus autocomplete="current-password"></label>
<button>Anmelden</button></form>""")
    return _page(_main_html())


@app.post("/login")
async def login(request: Request):
    form = urllib.parse.parse_qs((await request.body()).decode())
    pw = form.get("password", [""])[0]
    if not PASSWORD or not hmac.compare_digest(pw, PASSWORD):
        await asyncio.sleep(1)
        return RedirectResponse("/", status_code=303)
    exp = str(int(time.time()) + SESSION_DAYS * 86400)
    resp = RedirectResponse("/", status_code=303)
    resp.set_cookie("session", f"{exp}.{_sign(exp)}", max_age=SESSION_DAYS * 86400,
                    httponly=True, secure=COOKIE_SECURE, samesite="lax")
    return resp


@app.post("/logout")
def logout():
    resp = RedirectResponse("/", status_code=303)
    resp.delete_cookie("session")
    return resp


def _status() -> dict:
    if time.time() - _status_cache["at"] > 600 or _status_cache["value"] is None:
        _status_cache["value"] = signer.status()
        _status_cache["at"] = time.time()
    return _status_cache["value"]


def _main_html() -> str:
    e = html.escape
    st = _status()
    ocsp_ok = st["ocsp"].lower().startswith("valid")
    status = f"""<section class="card status">
<div><span class="dot {'ok' if ocsp_ok else 'bad'}"></span>Zertifikat {'gültig' if ocsp_ok else e(st['ocsp'])}, läuft ab am {e(st['cert_expires'])}</div>
<div><span class="dot {'ok' if st['api'] == 'ok' else 'bad'}"></span>Apple-API {'verbunden' if st['api'] == 'ok' else e(st['api'])}</div>
<div><span class="dot ok"></span>Geräte: {e(', '.join(st['devices']) or 'keine')}</div></section>"""

    upload = """<section class="card"><h2>IPA hochladen</h2>
<input type="file" id="file" accept=".ipa">
<button id="go" disabled>Signieren</button>
<progress id="bar" max="100" value="0" hidden></progress>
<div id="job" class="log" hidden></div></section>"""

    rows = []
    for m in signer.builds():
        link = "itms-services://?action=download-manifest&url=" + urllib.parse.quote(
            f"{cfg.public_url}/i/{m['token']}/manifest.plist", safe="")
        warn = "".join(f'<p class="warn">{e(w)}</p>' for w in m.get("warnings", []))
        when = time.strftime("%d.%m.%Y %H:%M", time.localtime(m["created"]))
        rows.append(f"""<li class="app"><div class="meta"><b>{e(m['name'])}</b> {e(m['version'])}
<small>{e(m['bundle_id'])} · signiert {when} · {m['size'] // 1_000_000} MB</small>{warn}</div>
<div class="actions"><a class="btn" href="{e(link)}">Installieren</a>
<form method="post" action="/delete/{e(m['bundle_id'])}/{e(m['build_id'])}"
 onsubmit="return confirm('Diese signierte Version löschen?')"><button class="ghost">Löschen</button></form></div></li>""")
    library = f"""<section class="card"><h2>Apps</h2><ul class="apps">{''.join(rows) or '<li>Noch nichts signiert.</li>'}</ul></section>"""
    return f"""<header><h1>Sideload</h1><form method="post" action="/logout"><button class="ghost">Abmelden</button></form></header>
{status}{upload}{library}<script src="/static/app.js"></script>"""


# --- API --------------------------------------------------------------------------

@app.post("/upload")
async def upload(request: Request):
    _require(request)
    name = urllib.parse.unquote(request.headers.get("x-filename", "upload.ipa"))[:200]
    if not name.lower().endswith(".ipa"):
        raise HTTPException(400, "Nur .ipa-Dateien")
    dest = cfg.data_dir / "uploads" / f"{uuid.uuid4().hex}.ipa"
    size = 0
    with dest.open("wb") as fh:
        async for chunk in request.stream():
            size += len(chunk)
            fh.write(chunk)
    if size < 1000:
        dest.unlink(missing_ok=True)
        raise HTTPException(400, "Leere Datei")
    job = signer.submit(dest, name)
    return {"job": job.id}


@app.get("/api/jobs/{job_id}")
def job_status(job_id: str, request: Request):
    _require(request)
    job = signer.jobs.get(job_id)
    if not job:
        raise HTTPException(404)
    return JSONResponse({"state": job.state, "log": job.log, "warnings": job.warnings})


@app.post("/delete/{bundle_id}/{build_id}")
def delete(bundle_id: str, build_id: str, request: Request):
    _require(request)
    signer.delete_build(bundle_id, build_id)
    return RedirectResponse("/", status_code=303)


# --- OTA install (no login: iOS fetches these itself; the token is the secret) ------

@app.get("/i/{token}/manifest.plist")
def manifest(token: str):
    found = signer.build_by_token(token)
    if not found:
        raise HTTPException(404)
    m, _ = found
    body = plistlib.dumps({"items": [{
        "assets": [{"kind": "software-package", "url": f"{cfg.public_url}/i/{token}/app.ipa"}],
        "metadata": {"bundle-identifier": m["bundle_id"], "bundle-version": m["version"],
                     "kind": "software", "title": f"{m['name']} {m['version']}"}}]})
    return Response(body, media_type="text/xml")


@app.get("/i/{token}/app.ipa")
def ipa(token: str):
    found = signer.build_by_token(token)
    if not found:
        raise HTTPException(404)
    _, folder = found
    return FileResponse(folder / "app.ipa", media_type="application/octet-stream")


@app.get("/healthz")
def healthz():
    return {"ok": True}
