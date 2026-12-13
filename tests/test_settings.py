import logging
import os

from fastapi.testclient import TestClient

from sideload_signer.config import Settings
from sideload_signer.services import Services
from sideload_signer.web.app import create_app

from builders import credentials

HEADERS = {"X-Requested-With": "sideload-signer"}


def save(client, files=None, **fields):
    return client.post("/api/settings", headers=HEADERS, files=files or {"CERT_P12": ("", b"")}, data=fields)


def test_setup_and_rotation(tmp_path, caplog):
    assert not Settings.from_env({}).app_password
    env = {"DATA_DIR": str(tmp_path)}
    services = Services.build(Settings.from_env(env))
    with caplog.at_level(logging.WARNING):
        client = TestClient(create_app(services), base_url="https://sign.test")
    setup_file = services.settings.private_dir / "setup-code"
    temporary = setup_file.read_text().strip()
    assert temporary and temporary not in caplog.text
    if os.name == "posix":
        assert setup_file.stat().st_mode & 0o077 == 0
    assert "Set up your login" in client.get("/").text
    assert temporary not in client.get("/login").text
    assert save(client).status_code == 401
    response = client.post("/login", data={"password": temporary, "new_password": "permanent123"})
    assert response.url.path == "/settings"
    assert not setup_file.exists()
    assert "Configure signing" in client.get("/").text
    assert "Configure signing" in client.get("/status").text
    assert client.post("/api/settings").status_code == 403
    assert client.post("/api/uploads", headers=HEADERS).status_code == 409
    assert save(client, KEEP_BUILDS="0").status_code == 400
    assert save(client, {"ASC_KEY_FILE": ("bad.p8", b"x" * 1048576)}).status_code == 400
    assert save(client, credentials(), CERT_P12_PASSWORD="wrong").status_code == 400
    assert not services.ready
    assert save(
        client,
        credentials(),
        CERT_P12_PASSWORD="export secret",
        ASC_KEY_ID="abc",
        ASC_ISSUER_ID="issuer",
        KEEP_BUILDS="3",
        PUBLIC_URL="https://sign.test/",
    ).is_success
    assert services.ready and services.runner.provisioner.team_id == "TEAM"
    assert services.library.keep_per_app == 3
    page = client.get("/settings").text
    assert "TEAM" in page and "export secret" not in page and "permanent123" not in page
    original = services.settings.cert_p12
    assert save(client, {"ASC_KEY_FILE": ("bad.p8", b"invalid")}, ASC_KEY_ID="changed").status_code == 400
    assert services.settings.asc_key_id == "abc" and services.settings.cert_p12 == original
    assert set(services.settings.private_dir.iterdir()) == {
        services.settings.cert_p12,
        services.settings.asc_key_file,
        services.settings.private_dir / "settings.json",
        services.settings.private_dir / "session-salt",
    }
    old_session = client.cookies["session"]
    assert save(client, credentials("OTHER"), APP_PASSWORD="changed login").is_success
    assert not original.exists()
    assert client.get("/settings").is_success
    assert "changed login" not in (services.settings.private_dir / "settings.json").read_text()
    restarted = Services.build(Settings.from_env(env))
    assert restarted.ready and restarted.identity.team_id == "OTHER"
    assert restarted.settings.public_url == "https://sign.test"
    client = TestClient(create_app(restarted), base_url="https://sign.test")
    client.cookies.set("session", old_session)
    assert client.get("/api/status").status_code == 401
    client.cookies.clear()
    assert client.post("/login", data={"password": "changed login", "next": "/settings"}).url.path == "/settings"
    assert save(client, remove_CERT_P12="on", remove_ASC_KEY_FILE="on").is_success
    assert not restarted.ready
    assert not Settings.from_env(env).cert_password
    assert {path.name for path in restarted.settings.private_dir.iterdir()} == {"settings.json", "session-salt"}


def test_env_overrides_and_partial_setup(tmp_path):
    env = {"DATA_DIR": str(tmp_path), "APP_PASSWORD": "external password", "ASC_KEY_ID": "locked"}
    services = Services.build(Settings.from_env(env))
    client = TestClient(create_app(services))
    assert client.post("/login", data={"password": "external password"}).url.path == "/settings"
    assert save(client, ASC_KEY_ID="other").status_code == 400
    assert save(client, APP_PASSWORD="other password").status_code == 400
    assert save(client, ASC_ISSUER_ID="issuer").is_success
    assert Settings.from_env(env).asc_issuer_id == "issuer"
    assert "external password" not in (services.settings.private_dir / "settings.json").read_text()


def test_setup_code_rotates_on_restart_and_disappears_with_env_password(tmp_path):
    env = {"DATA_DIR": str(tmp_path)}
    code = tmp_path / "private" / "setup-code"
    create_app(Services.build(Settings.from_env(env)))
    first = code.read_text()
    create_app(Services.build(Settings.from_env(env)))
    assert code.read_text() != first
    create_app(Services.build(Settings.from_env(env | {"APP_PASSWORD": "env-password"})))
    assert not code.exists()


def test_sessions_survive_restart_but_are_bound_to_instance_and_password(tmp_path):
    def client(folder, password):
        settings = Settings.from_env({"DATA_DIR": str(folder), "APP_PASSWORD": password})
        return TestClient(create_app(Services.build(settings)))

    first = client(tmp_path, "shared-password")
    first.post("/login", data={"password": "shared-password"})
    cookie = first.cookies["session"]
    for folder, password, expected in [
        (tmp_path, "shared-password", 200),
        (tmp_path / "other", "shared-password", 401),
        (tmp_path, "new-password", 401),
    ]:
        restarted = client(folder, password)
        restarted.cookies.set("session", cookie)
        assert restarted.get("/api/status").status_code == expected
