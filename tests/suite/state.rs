//! Saved jobs, builds and settings, including those of earlier versions.

use serde_json::json;
use sideload_signer::config::Settings;
use sideload_signer::jobs::{Job, JobState, JobStore, StageState};
use sideload_signer::library::{Build, Library};

use crate::support::settings;

#[test]
fn jobs_survive_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    let store = JobStore::open(path.clone()).unwrap();
    let job = store.add(Job::new("j1".into(), "a.ipa".into(), true)).unwrap();
    job.start_stage("upload");
    job.finish_stage("upload", "done", StageState::Done);
    job.info("hello");
    job.update(|_| ()).unwrap();
    let mut running = Job::new("j2".into(), "b.ipa".into(), false);
    running.state = JobState::Running;
    store.add(running).unwrap().start_stage("sign");

    let store = JobStore::open(path).unwrap();
    let job = store.get("j1").unwrap();
    // Neither done nor waiting for the owner, so the restart ended it.
    assert_eq!(job.lock().state, JobState::Failed);
    assert_eq!(job.lock().stage("upload").state, StageState::Done);
    assert_eq!(job.lock().log.last().unwrap().message, "hello");
    assert!(job.lock().progress() > 0.0 && job.lock().progress() < 1.0);
    let interrupted = store.get("j2").unwrap();
    assert_eq!(interrupted.lock().stage("sign").state, StageState::Failed);
    assert!(interrupted.lock().error.contains("restart"));
}

#[test]
fn saved_jobs_keep_their_format() {
    let mut job = Job::new("j1".into(), "a.ipa".into(), false);
    job.finished = Some(123.0);
    let mut data = serde_json::to_value(job.view(0)).unwrap();
    assert_eq!((data["finished"].as_f64(), data["log_total"].as_u64()), (Some(123.0), Some(0)));
    data["log"] = json!([{"level": "info", "message": "hello", "stage": "upload", "t": 123.5}]);
    data["saved_options"] = json!({"display_name": "from another version"});
    let loaded: Job = serde_json::from_value(data).unwrap();
    assert_eq!(
        serde_json::to_value(&loaded.log[0]).unwrap(),
        json!({"t": 123.5, "level": "info", "message": "hello", "stage": "upload"})
    );
}

#[test]
fn a_deleted_job_does_not_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let store = JobStore::open(folder.path().into()).unwrap();
    let job = store.add(Job::new("j1".into(), "a.ipa".into(), false)).unwrap();
    store.delete("j1");
    job.update(|job| job.state = JobState::Done).unwrap(); // the signer was not quite done with it
    assert!(JobStore::open(folder.path().into()).unwrap().get("j1").is_none());
}

fn add(library: &Library, folder: &std::path::Path, id: usize) {
    let file = folder.join("in.ipa");
    std::fs::write(&file, b"PK").unwrap();
    let build = Build { build_id: format!("b{id}"), bundle_id: "com.x".into(), created: id as f64, ..Build::default() };
    library.add(build, &file, None, None).unwrap();
}

#[test]
fn old_builds_are_pruned_unless_all_are_kept() {
    let (folder, input) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let library = Library::open(folder.path().into(), -1).unwrap();
    (0..3).for_each(|id| add(&library, input.path(), id));
    assert_eq!(library.builds_of("com.x").len(), 3);
    library.set_keep_per_app(1);
    add(&library, input.path(), 3);
    let left = library.builds_of("com.x");
    assert_eq!((left.len(), left[0].build_id.as_str()), (1, "b3"));
    assert_eq!(std::fs::read_dir(folder.path().join("com.x")).unwrap().count(), 1);
}

#[test]
fn builds_of_the_first_version_can_still_be_installed() {
    let folder = tempfile::tempdir().unwrap();
    let write = |path: &str, id: &str, token: &str| {
        let build = folder.path().join(path);
        std::fs::create_dir_all(&build).unwrap();
        let data = json!({"name": "Old", "version": "1", "bundle_id": id, "build_id": "20260101-000000", "created": 5, "token": token, "verify": ["OK x"]});
        std::fs::write(build.join("meta.json"), data.to_string()).unwrap();
    };
    write("com.old/20260101-000000", "com.old", "t");
    write("com.evil/20260101-000000", "../../elsewhere", "evil");
    let library = Library::open(folder.path().into(), -1).unwrap();
    let old = library.by_token("t").unwrap();
    assert_eq!((old.name.as_str(), &old.verify["legacy_lines"]), ("Old", &json!(["OK x"])));
    assert!(library.by_token("evil").is_none());
}

#[test]
fn the_validity_counts_whole_days() {
    let build = |seconds: i64| Build {
        profile_expires: (jiff::Timestamp::now() + jiff::SignedDuration::from_secs(seconds))
            .strftime("%Y-%m-%dT%H:%M:%S")
            .to_string(),
        ..Build::default()
    };
    assert_eq!(build(10 * 86400 + 3600).days_left(), Some(10));
    assert_eq!(build(3600).days_left(), Some(0));
    assert_eq!(build(-3600).days_left(), Some(-1));
    assert_eq!(Build::default().days_left(), None);
}

#[test]
fn settings_come_from_the_environment() {
    let folder = tempfile::tempdir().unwrap();
    let secret = folder.path().join("pw");
    std::fs::write(&secret, "from-file-secret\n").unwrap();
    let loaded = settings(
        folder.path(),
        &[("KEEP_BUILDS", "3"), ("PUBLIC_URL", "https://s.example/"), ("APP_PASSWORD_FILE", secret.to_str().unwrap())],
    );
    assert_eq!((loaded.keep_builds, loaded.public_url.as_str(), loaded.cookie_secure), (3, "https://s.example", true));
    assert_eq!(loaded.app_password, "from-file-secret");
    assert_eq!(settings(folder.path(), &[]).keep_builds, -1);
    for (name, value) in [
        ("PUBLIC_URL", "s.example"),
        ("PUBLIC_URL", "https://user@s.example"),
        ("PUBLIC_URL", "https://s.example/\"><script>"),
        ("APP_PASSWORD", "short"),
        ("KEEP_BUILDS", "x"),
        ("KEEP_BUILDS", "0"),
        ("KEEP_BUILDS", "-2"),
        ("LOG_FORMAT", "xml"),
        ("COOKIE_SECURE", "maybe"),
        ("TRUSTED_PROXIES", "10.0.0.0/33"),
        ("CERT_P12", "/does/not/exist"),
    ] {
        let env = [
            ("DATA_DIR".to_owned(), folder.path().to_string_lossy().into_owned()),
            (name.to_owned(), value.to_owned()),
        ];
        assert!(Settings::load(env, None).is_err(), "{name}={value}");
    }
}

#[test]
fn proxies_are_trusted_by_range() {
    let folder = tempfile::tempdir().unwrap();
    let loaded = settings(folder.path(), &[("TRUSTED_PROXIES", "10.0.0.0/8, 192.168.1.5,fd00::/8")]);
    let trusted = |text: &str| loaded.trusted_proxies.iter().any(|network| network.contains(text.parse().unwrap()));
    assert!(trusted("10.9.8.7") && trusted("192.168.1.5") && trusted("fd12::1"));
    assert!(!trusted("11.0.0.1") && !trusted("192.168.1.6") && !trusted("::1"));
}
