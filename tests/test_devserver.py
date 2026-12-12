import time
import zipfile

from devserver import create
from fastapi.testclient import TestClient

from builders import ipa, sample_app_files


def test_preview_inspects_without_signing(tmp_path, monkeypatch):
    monkeypatch.delenv("DEV_SIGNING", raising=False)
    monkeypatch.setenv("DATA_DIR", str(tmp_path))
    monkeypatch.setenv("PUBLIC_URL", "http://localhost")
    with TestClient(create()) as client:
        client.headers["X-Requested-With"] = "sideload-signer"
        assert "Local preview" in client.post("/login", data={"password": "local-preview"}).text
        assert "Disabled" in client.get("/status").text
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
        result = client.post("/api/uploads?filename=demo.ipa&review=0", content=archive)
        url = result.json()["url"]
        for _ in range(100):
            job = client.get("/api" + url).json()
            if job["state"] == "review":
                break
            time.sleep(0.05)
        assert job["state"] == "review" and job["app"]["name"] == "Demo"
        assert len(job["app"]["bundles"]) == 2
        assert asset not in opened
        assert 'id="sign-button" disabled' in client.get(url).text
        assert client.post("/api" + url + "/options", json={}).status_code == 409
        assert client.post("/api" + url + "/cancel").is_success
