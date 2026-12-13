import json

import pytest

from sideload_signer.config import ConfigError, Settings
from sideload_signer.jobs import Job, JobState, JobStore, LogEntry, StageState
from sideload_signer.library import Build, Library


def test_job_roundtrip_and_progress(tmp_path):
    store = JobStore(tmp_path)
    job = Job(id="j1", filename="a.ipa")
    store.add(job)
    store.start_stage(job, "upload")
    store.finish_stage(job, "upload", "done")
    store.write(job, "info", "hello")
    store.save(job, force=True)
    loaded = JobStore(tmp_path).get("j1")
    assert loaded is not None
    assert loaded.stage("upload").state is StageState.DONE
    assert loaded.log[-1].message == "hello"
    assert 0 < loaded.progress < 1


def test_job_ignores_fields_of_other_versions():
    data = Job(id="j1", filename="a.ipa").to_dict()
    data["saved_options"] = {"display_name": "old"}  # removed in 2.2.0
    assert Job.from_dict(data).id == "j1"


def test_saved_log_lines_keep_their_time_under_the_key_t():
    job = Job(id="j1", filename="a.ipa")
    job.log.append(LogEntry(123.5, "info", "hello", "upload"))
    data = job.to_dict()
    assert data["log"] == [{"level": "info", "message": "hello", "stage": "upload", "t": 123.5}]
    assert Job.from_dict(data).log == job.log


def test_running_jobs_are_marked_failed_after_restart(tmp_path):
    store = JobStore(tmp_path)
    job = Job(id="j2", filename="a.ipa", state=JobState.RUNNING)
    store.add(job)
    store.start_stage(job, "sign")
    reloaded = JobStore(tmp_path).get("j2")
    assert reloaded.state is JobState.FAILED
    assert reloaded.stage("sign").state is StageState.FAILED


def test_library_prunes_and_migrates(tmp_path):
    lib = Library(tmp_path, keep_per_app=1)
    for i in range(2):
        ipa = tmp_path / f"in{i}.ipa"
        ipa.write_bytes(b"PK")
        lib.add(Build(build_id=f"b{i}", bundle_id="com.x", name="X", version=str(i), created=i), ipa, None)
    assert [b.build_id for b in lib.all()] == ["b1"]

    legacy = tmp_path / "com.old" / "20260101-000000"
    legacy.mkdir(parents=True)
    (legacy / "meta.json").write_text(
        json.dumps(
            {
                "name": "Old",
                "version": "1",
                "bundle_id": "com.old",
                "build_id": "20260101-000000",
                "created": 5,
                "token": "t",
                "verify": ["OK x"],
            }
        )
    )
    old = lib.by_token("t")
    assert old is not None and old.name == "Old" and old.verify["legacy_lines"] == ["OK x"]


def env(tmp_path, **extra):
    (tmp_path / "c.p12").write_bytes(b"x")
    (tmp_path / "k.p8").write_bytes(b"x")
    return {
        "PUBLIC_URL": "https://s.example",
        "CERT_P12": str(tmp_path / "c.p12"),
        "CERT_P12_PASSWORD": "pw",
        "ASC_KEY_ID": "K",
        "ASC_ISSUER_ID": "I",
        "ASC_KEY_FILE": str(tmp_path / "k.p8"),
        "APP_PASSWORD": "long-enough",
        **extra,
    }


def test_settings_from_env(tmp_path):
    s = Settings.from_env(env(tmp_path, KEEP_BUILDS="3", COOKIE_SECURE="0"))
    assert s.keep_builds == 3 and not s.cookie_secure and s.public_url == "https://s.example"


def test_keep_builds_defaults_to_all(tmp_path):
    assert Settings.from_env(env(tmp_path)).keep_builds == -1
    assert Settings.from_env(env(tmp_path, KEEP_BUILDS="-1")).keep_builds == -1


def test_library_keeps_everything_with_minus_one(tmp_path):
    lib = Library(tmp_path, keep_per_app=-1)
    for i in range(3):
        ipa = tmp_path / f"in{i}.ipa"
        ipa.write_bytes(b"PK")
        lib.add(Build(build_id=f"b{i}", bundle_id="com.x", name="X", version=str(i), created=i), ipa, None)
    assert len(lib.all()) == 3


@pytest.mark.parametrize(
    "override",
    [
        {"PUBLIC_URL": "s.example"},
        {"APP_PASSWORD": "short"},
        {"KEEP_BUILDS": "x"},
        {"KEEP_BUILDS": "0"},
        {"KEEP_BUILDS": "-2"},
        {"LOG_FORMAT": "xml"},
    ],
)
def test_settings_rejects_bad_values(tmp_path, override):
    with pytest.raises(ConfigError):
        Settings.from_env(env(tmp_path, **override))


def test_secret_from_file(tmp_path):
    (tmp_path / "pw").write_text("from-file-secret\n")
    values = env(tmp_path)
    del values["APP_PASSWORD"]
    values["APP_PASSWORD_FILE"] = str(tmp_path / "pw")
    assert Settings.from_env(values).app_password == "from-file-secret"


def test_saved_jobs_keep_calling_the_end_time_finished(tmp_path):
    store = JobStore(tmp_path)
    job = Job(id="j3", filename="a.ipa")
    store.add(job)
    store.start_stage(job, "upload")
    store.finish_stage(job, "upload", "done")
    job.ended_at = 123.0
    data = job.to_dict()
    assert data["finished"] == 123.0 and "ended_at" not in data
    assert data["stages"][0]["finished"] is not None and "ended_at" not in data["stages"][0]
    loaded = Job.from_dict(json.loads(json.dumps(data)))
    assert loaded.ended_at == 123.0
    assert loaded.stage("upload").ended_at == job.stage("upload").ended_at
