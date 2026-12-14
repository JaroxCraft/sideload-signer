import os
from dataclasses import dataclass, field
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

from sideload_signer.config import Settings
from sideload_signer.jobs import JobStore
from sideload_signer.library import Build, Library
from sideload_signer.web.app import create_app

HEADERS = {"X-Requested-With": "sideload-signer"}
TUS = {**HEADERS, "Tus-Resumable": "1.0.0"}


def create_upload(client, size):
    response = client.post("/api/uploads?filename=a.ipa", headers={**TUS, "Upload-Length": str(size)})
    assert response.status_code == 201
    return response.headers["location"]


def append(client, url, offset, data):
    return client.patch(
        url,
        content=data,
        headers={**TUS, "Content-Type": "application/offset+octet-stream", "Upload-Offset": str(offset)},
    )


@dataclass
class FakeRunner:
    root: Path
    submitted: list = field(default_factory=list)
    busy_job: str | None = None

    def work_dir(self, job_id):
        return self.root / job_id

    def submit(self, job, upload, options=None):
        self.submitted.append((job.id, upload, options))

    def queue_position(self, job_id):
        return 0


@dataclass
class FakeServices:
    ready = True
    provisioner = None
    settings: Settings
    store: JobStore
    library: Library
    runner: FakeRunner

    def status(self, refresh=False):
        return {
            "version": "test",
            "zsign": "x",
            "checked": 0,
            "devices": ["Phone"],
            "certificate": {
                "name": "Cert",
                "team": "T",
                "expires": "2030-01-01T00:00:00",
                "days_left": 100,
                "ocsp": "valid",
                "revoked_at": "",
            },
            "api": {"ok": True, "error": ""},
            "storage": {"library_bytes": 0, "free_bytes": 1, "total_bytes": 2},
        }


def make_client(tmp_path, max_upload_mb=4096):
    settings = Settings(
        public_url="https://s.example",
        data_dir=tmp_path,
        cert_p12=tmp_path / "c",
        cert_password="x",
        asc_key_id="K",
        asc_issuer_id="I",
        asc_key_file=tmp_path / "k",
        app_password="correct-horse",
        cookie_secure=False,
        max_upload_mb=max_upload_mb,
    )
    settings.ensure_dirs()
    services = FakeServices(
        settings,
        JobStore(settings.jobs_dir),
        Library(settings.builds_dir),
        FakeRunner(settings.work_dir),
    )
    return TestClient(create_app(services)), services


def login(client):
    r = client.post(
        "/login",
        content="password=correct-horse&next=/",
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        follow_redirects=False,
    )
    assert r.status_code == 303 and r.headers["location"] == "/"


def test_pages_require_login(tmp_path):
    client, _ = make_client(tmp_path)
    assert client.get("/", follow_redirects=False).status_code == 303
    assert client.get("/api/status").status_code == 401


def test_static_files_are_cached_by_content(tmp_path):
    client, _ = make_client(tmp_path)
    page = client.get("/login").text
    url = page.split('href="/static/app.css')[1].split('"')[0]
    assert url.startswith("?v=") and len(url) == 15
    assert f'href="/static/app.css{url}" data-turbo-track="dynamic"' in page
    for script in ("common", "job", "settings", "upload"):
        assert f'src="/static/{script}.js{url}" data-turbo-track="reload"' in page
    assert client.get("/static/app.css" + url).headers["cache-control"] == "public, max-age=31536000, immutable"
    assert client.get("/static/inter.woff2").headers["cache-control"] == "public, max-age=604800"


def test_wrong_password_is_rejected(tmp_path):
    client, _ = make_client(tmp_path)
    r = client.post(
        "/login",
        content="password=nope",
        headers={"Content-Type": "application/x-www-form-urlencoded"},
        follow_redirects=False,
    )
    assert "failed=1" in r.headers["location"]


def test_dashboard_and_upload(tmp_path):
    client, services = make_client(tmp_path)
    login(client)
    dashboard = client.get("/").text
    assert "Choose IPA" in dashboard
    repo = "https://github.com/JaroxCraft/sideload-signer"
    assert f'href="{repo}"' in dashboard
    assert f'href="{repo}/blob/main/CHANGELOG.md"' in dashboard
    # Writes need the custom header (CSRF protection).
    assert client.post("/api/uploads?filename=a.ipa", content=b"PK..").status_code == 403
    assert client.post("/api/uploads", content=b"PK..", headers=HEADERS).status_code == 412
    url = create_upload(client, 2002)
    assert append(client, url, 0, b"PK" + bytes(2000)).status_code == 204
    r = client.post(url + "/finish", headers=HEADERS)
    assert client.post(url + "/finish", headers=HEADERS).json() == r.json()
    assert len(services.runner.submitted) == 1
    assert r.status_code == 200
    job_id = r.json()["job"]
    assert services.runner.submitted[0][0] == job_id
    job = client.get(f"/api/jobs/{job_id}").json()
    assert job["stages"][0]["state"] == "done" and job["upload"]["bytes"] == 2002
    assert job["review_requested"]  # every upload stops at the settings screen by default


@pytest.mark.parametrize("failure", ["save", "finish_stage", "submit"])
def test_finish_retries_after_failed_handoff(tmp_path, monkeypatch, failure):
    client, services = make_client(tmp_path)
    login(client)
    url = create_upload(client, 6)
    assert append(client, url, 0, b"PK1234").is_success

    def fail(*args, **kwargs):
        raise OSError("Disk full")

    with monkeypatch.context() as patch:
        patch.setattr(services.runner if failure == "submit" else services.store, failure, fail)
        assert client.post(url + "/finish", headers=HEADERS).status_code == 500

    assert services.store.all() == []
    assert not JobStore(services.settings.jobs_dir).all()
    assert services.runner.submitted == []
    assert client.head(url, headers=TUS).headers["Upload-Offset"] == "6"
    result = client.post(url + "/finish", headers=HEADERS)
    assert result.is_success
    assert client.post(url + "/finish", headers=HEADERS).json() == result.json()
    assert len(services.runner.submitted) == 1
    assert services.runner.submitted[0][1].read_bytes() == b"PK1234"


def test_upload_rejects_non_zip(tmp_path):
    client, _ = make_client(tmp_path)
    login(client)
    url = create_upload(client, 5)
    assert append(client, url, 0, b"hello").status_code == 204
    r = client.post(url + "/finish", headers=HEADERS)
    assert r.status_code == 400


def test_public_install_endpoints(tmp_path):
    client, services = make_client(tmp_path)
    ipa = tmp_path / "x.ipa"
    ipa.write_bytes(b"PK")
    build = services.library.add(Build(build_id="b1", bundle_id="com.x", name="X", version="1.0"), ipa, None)
    manifest = client.get(f"/i/{build.token}/manifest.plist")
    assert manifest.status_code == 200 and b"com.x" in manifest.content
    assert client.get(f"/i/{build.token}/app.ipa").content == b"PK"
    assert client.get(f"/i/{build.token}/qr.svg").headers["content-type"].startswith("image/svg")
    assert client.get("/i/wrong/manifest.plist").status_code == 404


def test_resign_reuses_kept_source(tmp_path):
    client, services = make_client(tmp_path)
    login(client)
    ipa = tmp_path / "x.ipa"
    ipa.write_bytes(b"PK")
    source = tmp_path / "src.ipa"
    source.write_bytes(b"PK-source")
    signed_with = {"display_name": "Y", "bundle_id_mode": "app_id", "inject": ["tweak.dylib"]}
    build = Build(build_id="b1", bundle_id="com.x", name="X", version="1", signing_options=signed_with)
    build = services.library.add(build, ipa, None, source)
    assert build.has_source
    r = client.post(f"/api/builds/{build.build_id}/resign", headers=HEADERS)
    assert r.status_code == 200
    job_id, upload, options = services.runner.submitted[-1]
    assert upload.read_bytes() == b"PK-source"
    # same settings as the build, but attachments of the old job are not carried over
    assert options.display_name == "Y" and options.bundle_id_mode == "app_id" and options.inject == []
    assert client.get(f"/api/jobs/{job_id}").json()["stages"][0]["state"] == "done"


def test_days_left():
    from datetime import datetime, timedelta

    from sideload_signer.web.app import _days_left

    assert _days_left(None) is None
    assert _days_left((datetime.now() + timedelta(days=10, hours=1)).isoformat()) == 10
    assert _days_left((datetime.now() - timedelta(days=2)).timestamp()) < 0


def test_login_only_redirects_to_known_pages(tmp_path):
    client, _ = make_client(tmp_path)
    for path in ["/", "/settings", "/status", "/jobs", "/jobs/20261212-120000-abc123", "/builds/b1"]:
        response = client.post("/login", data={"password": "correct-horse", "next": path}, follow_redirects=False)
        assert response.headers["location"] == path

    for path in [
        "https://example.com/",
        "//example.com",
        "/\\example.com",
        "/\t/example.com",
        "/%2fexample.com",
        "/jobs/../../outside",
        "/builds/a?next=//example.com",
        "/api/status",
    ]:
        response = client.post("/login", data={"password": "correct-horse", "next": path}, follow_redirects=False)
        assert response.headers["location"] == "/"


def test_upload_stops_once_the_file_grows_past_the_limit(tmp_path):
    client, services = make_client(tmp_path, max_upload_mb=1)
    login(client)

    def chunks():  # sent without announcing the size, so only the running count can catch it
        yield b"PK" + b"\0" * 600_000
        yield b"\0" * 600_000

    url = create_upload(client, services.settings.max_upload_bytes)
    r = append(client, url, 0, chunks())
    assert r.status_code == 413
    assert "larger than the limit of 1 MB" in r.json()["detail"]
    assert services.store.all() == []
    assert services.runner.submitted == []


def test_upload_survives_restart_and_checks_offset(tmp_path):
    client, _ = make_client(tmp_path)
    login(client)
    url = create_upload(client, 6)
    assert append(client, url, 0, b"P").headers["Upload-Offset"] == "1"
    client, services = make_client(tmp_path)
    assert client.head(url, headers=TUS).status_code == 401
    login(client)
    assert client.head(url, headers=TUS).headers["Upload-Offset"] == "1"
    assert append(client, url, 0, b"PK").status_code == 409
    assert client.post(url + "/finish", headers=HEADERS).status_code == 409
    assert append(client, url, 1, b"K12345").status_code == 413
    assert append(client, url, 1, b"K1234").status_code == 204
    assert client.post(url + "/finish", headers=HEADERS).is_success
    assert services.runner.submitted[0][1].read_bytes() == b"PK1234"


def test_upload_cancel_and_expiry(tmp_path):
    client, services = make_client(tmp_path)
    login(client)
    url = create_upload(client, 12)
    assert client.delete(url).status_code == 403
    assert client.delete(url, headers=TUS).status_code == 204
    assert client.head(url, headers=TUS).status_code == 404
    url = create_upload(client, 12)
    data = tmp_path / "uploads" / url.split("/")[-1] / "file"
    os.utime(data, (1, 1))
    assert client.head(url, headers=TUS).status_code == 410
    assert not data.exists()
    assert not services.store.all()


def test_upload_creation_accepts_only_empty_chunked_requests(tmp_path):
    client, _ = make_client(tmp_path)
    login(client)
    headers = {**TUS, "Upload-Length": "12"}
    response = client.post("/api/uploads", headers=headers, content=iter(()))
    assert response.request.headers["Transfer-Encoding"] == "chunked"
    assert response.status_code == 201, response.text
    assert append(client, response.headers["Location"], 0, b"PK").status_code == 204
    assert client.post("/api/uploads", headers=headers, content=iter([b"PK"])).status_code == 400
    assert client.post("/api/uploads", headers=headers, content=b"PK").status_code == 400


def test_upload_rejects_invalid_headers(tmp_path):
    client, _ = make_client(tmp_path, max_upload_mb=1)
    login(client)
    assert client.post("/api/uploads", headers=TUS).status_code == 400
    assert client.post("/api/uploads", headers={**TUS, "Upload-Length": "0"}).status_code == 400
    assert client.post("/api/uploads", headers={**TUS, "Upload-Length": "2000000"}).status_code == 413
    url = create_upload(client, 12)
    assert client.patch(url, headers=TUS, content=b"PK").status_code == 415
    assert append(client, url, -1, b"PK").status_code == 400
    assert client.head(url, headers=TUS).headers["Upload-Offset"] == "0"


def test_abandoned_uploads_are_swept_on_startup(tmp_path):
    client, services = make_client(tmp_path)
    login(client)
    old = create_upload(client, 12)
    recent = create_upload(client, 12)
    data = tmp_path / "uploads" / old.split("/")[-1] / "file"
    os.utime(data, (1, 1))
    with TestClient(create_app(services)) as restarted:
        login(restarted)
        assert not data.exists()
        assert restarted.head(recent, headers=TUS).is_success
