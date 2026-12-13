from dataclasses import dataclass, field
from pathlib import Path

from fastapi.testclient import TestClient

from sideload_signer.config import Settings
from sideload_signer.jobs import JobStore
from sideload_signer.library import Build, Library
from sideload_signer.web.app import create_app

HEADERS = {"X-Requested-With": "sideload-signer"}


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
    r = client.post("/api/uploads?filename=a.ipa", content=b"PK" + b"\0" * 2000, headers=HEADERS)
    assert r.status_code == 200
    job_id = r.json()["job"]
    assert services.runner.submitted[0][0] == job_id
    job = client.get(f"/api/jobs/{job_id}").json()
    assert job["stages"][0]["state"] == "done" and job["upload"]["bytes"] == 2002
    assert job["review_requested"]  # every upload stops at the settings screen by default


def test_upload_rejects_non_zip(tmp_path):
    client, _ = make_client(tmp_path)
    login(client)
    r = client.post("/api/uploads?filename=a.ipa", content=b"hello" * 500, headers=HEADERS)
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

    r = client.post("/api/uploads?filename=a.ipa", content=chunks(), headers=HEADERS)
    assert r.status_code == 413
    assert "larger than the limit of 1 MB" in r.json()["detail"]
    job = services.store.all()[0]
    assert job.state == "failed" and job.stages[0].state == "failed"
    assert services.runner.submitted == []
