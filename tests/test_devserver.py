import time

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
        result = client.post("/api/uploads?filename=demo.ipa&review=0", content=ipa(sample_app_files()))
        url = result.json()["url"]
        for _ in range(100):
            job = client.get("/api" + url).json()
            if job["state"] == "review":
                break
            time.sleep(0.05)
        assert job["state"] == "review" and job["app"]["name"] == "Demo"
        assert 'id="sign-button" disabled' in client.get(url).text
        assert client.post("/api" + url + "/options", json={}).status_code == 409
        assert client.post("/api" + url + "/cancel").is_success
