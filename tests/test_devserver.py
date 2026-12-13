import time
import zipfile

from devserver import create
from fastapi.testclient import TestClient

from builders import credentials, ipa, sample_app_files


def test_dev_inspection_then_enable_signing(tmp_path, monkeypatch, caplog):
    for name in ("APP_PASSWORD", "APP_PASSWORD_FILE", "PUBLIC_URL", "CERT_P12", "ASC_KEY_FILE"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setenv("DATA_DIR", str(tmp_path))
    monkeypatch.setenv("DEV_PORT", "8791")
    with TestClient(create()) as client:
        client.headers["X-Requested-With"] = "sideload-signer"
        login = client.get("/login").text
        assert "compose.dev.yaml exec -u app web cat /data/private/setup-code" in login
        assert 'data-copy="setup-command"' in login
        temporary = (tmp_path / "private" / "setup-code").read_text().strip()
        assert temporary not in caplog.text
        caplog.clear()
        setup = client.post("/login", data={"password": temporary, "new_password": "test login"})
        assert "http://127.0.0.1:8791" in setup.text
        assert "IPA inspection only" in client.get("/").text
        files = sample_app_files()
        asset = "Payload/Demo.app/Assets.car"
        files[asset] = b"unrelated resource"
        archive = ipa(files)
        opened = []
        original = zipfile.ZipFile.open

        def track_reads(self, name, *args, **kwargs):
            opened.append(name.filename if isinstance(name, zipfile.ZipInfo) else name)
            return original(self, name, *args, **kwargs)

        monkeypatch.setattr(zipfile.ZipFile, "open", track_reads)
        tus = {"Tus-Resumable": "1.0.0"}
        session = client.post("/api/uploads?filename=demo.ipa", headers={**tus, "Upload-Length": str(len(archive))})
        upload = session.headers["location"]
        response = client.patch(
            upload,
            content=archive,
            headers={**tus, "Upload-Offset": "0", "Content-Type": "application/offset+octet-stream"},
        )
        assert response.status_code == 204
        result = client.post(upload + "/finish")
        url = result.json()["url"]
        for _ in range(100):
            job = client.get("/api" + url).json()
            if job["state"] == "review":
                break
            time.sleep(0.05)
        assert job["state"] == "review" and job["app"]["name"] == "Demo"
        assert len(job["app"]["bundles"]) == 2
        assert asset not in opened
        assert "data-inspection-only" in client.get(url).text
        assert client.post("/api" + url + "/options", json={}).status_code == 409
        assert client.post("/api" + url + "/cancel").is_success
        response = client.post(
            "/api/settings",
            files=credentials(),
            data={"CERT_P12_PASSWORD": "export secret", "ASC_KEY_ID": "key", "ASC_ISSUER_ID": "issuer"},
        )
        assert response.is_success
        assert "Check status" in client.get("/settings").text
        assert "data-inspection-only" not in client.get(url).text
        assert client.post("/api/jobs/unknown/options", json={}).status_code == 404
