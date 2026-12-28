//! Login, uploads, settings and pages.

use std::time::{Duration, SystemTime};

use serde_json::json;
use sideload_signer::library::Build;
use sideload_signer::services::Services;

use crate::support::*;

fn instance(folder: &std::path::Path, more: &[(&str, &str)]) -> Server {
    let mut values = vec![("APP_PASSWORD", LOGIN), ("PUBLIC_URL", "https://sign.example")];
    values.extend(more);
    Server::start(Services::build(settings(folder, &values)).unwrap(), false)
}

fn make_old(file: &std::path::Path) {
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(2 * 86400)).unwrap();
}

#[test]
fn everything_private_needs_a_login() {
    let folder = tempfile::tempdir().unwrap();
    let server = instance(folder.path(), &[]);
    let visitor = server.visitor();
    for page in ["/", "/jobs", "/jobs/x", "/builds/x", "/settings", "/settings/apps", "/status", "/api"] {
        assert_eq!(visitor.get(page).status, 303, "{page}");
    }
    for address in ["/api/status", "/api/jobs/x", "/partials/jobs/x", "/api/builds/x/download", "/partials/running"] {
        assert_eq!(visitor.get(address).status, 401, "{address}");
    }
    assert_eq!(visitor.get("/jobs/abc").header("location"), "/login?next=%2Fjobs%2Fabc");
    assert_eq!(visitor.login(&[("password", "nope")]).header("location"), "/login?failed=1&next=%2F");
    assert_eq!(visitor.get("/api/status").status, 401);
    let owner = server.owner();
    assert_eq!(owner.get("/api/status").status, 200);
    // Other sites cannot add the header.
    assert_eq!(owner.send("POST", "/api/builds/x/resign", &[], b"").status, 403);
    assert_eq!(owner.post("/logout").status, 303);
    assert_eq!(owner.get("/api/status").status, 401);
}

#[test]
fn the_login_leads_only_to_our_own_pages() {
    let folder = tempfile::tempdir().unwrap();
    let keys = signing_server(folder.path(), &[]);
    let client = keys.0.visitor();
    let target = |next: &str| client.login(&[("password", LOGIN), ("next", next)]).header("location").to_owned();
    for path in
        ["/", "/settings", "/settings/access", "/status", "/api", "/jobs", "/jobs/20261212-120000-abc123", "/builds/b1"]
    {
        assert_eq!(target(path), path);
    }
    for path in [
        "https://example.com/",
        "//example.com",
        "/\\example.com",
        "/\t/example.com",
        "/%2fexample.com",
        "/jobs/../../outside",
        "/builds/a?next=//example.com",
        "/api/status",
    ] {
        assert_eq!(target(path), "/", "{path}");
    }
}

#[test]
fn sessions_survive_a_restart_but_not_another_password_or_instance() {
    let (folder, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cookie = instance(folder.path(), &[]).owner().cookie.lock().unwrap().clone();
    for (folder, password, expected) in
        [(folder.path(), LOGIN, 200), (other.path(), LOGIN, 401), (folder.path(), "another one", 401)]
    {
        let server = instance(folder, &[("APP_PASSWORD", password)]);
        let client = server.visitor();
        *client.cookie.lock().unwrap() = cookie.clone();
        assert_eq!(client.get("/api/status").status, expected);
    }
}

#[test]
fn the_cookie_is_secure_over_https_from_a_trusted_proxy() {
    let folder = tempfile::tempdir().unwrap();
    let local = [("PUBLIC_URL", "http://localhost:8000")];
    let form = [("content-type", "application/x-www-form-urlencoded"), ("x-forwarded-proto", "https")];
    let body = format!("password={LOGIN}");
    let login = |server: &Server| {
        server.visitor().send("POST", "/login", &form, body.as_bytes()).header("set-cookie").contains("; Secure")
    };
    assert!(!login(&instance(folder.path(), &local)));
    assert!(login(&instance(folder.path(), &[local[0], ("TRUSTED_PROXIES", "127.0.0.0/8")])));
    assert!(login(&instance(folder.path(), &[])));
}

#[test]
fn pages_forbid_scripts_and_frames_of_others() {
    let folder = tempfile::tempdir().unwrap();
    let server = instance(folder.path(), &[]);
    let answer = server.visitor().get("/login");
    assert!(answer.header("content-security-policy").contains("script-src 'self';"));
    assert!(answer.header("content-security-policy").contains("frame-ancestors 'none'"));
    assert_eq!(answer.header("x-content-type-options"), "nosniff");
    assert_eq!(answer.header("referrer-policy"), "no-referrer");
    assert_eq!(answer.header("cache-control"), "no-store");
    let page = answer.text();
    let style = page.split("href=\"/static/app.css").nth(1).unwrap().split('"').next().unwrap();
    let style = server.visitor().get(&format!("/static/app.css{style}"));
    assert_eq!(style.header("cache-control"), "public, max-age=31536000, immutable");
    assert_eq!(server.visitor().get("/static/..%2F..%2FCargo.toml").status, 404);
    assert_eq!(server.visitor().get("/__dev/revision").status, 404);
    assert_eq!(server.visitor().get("/healthz").json()["ok"], true);
}

#[test]
fn an_upload_can_be_resumed_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let data = ipa(&demo_app(&[], &[]));
    let owner = server.owner();
    let upload = owner.create_upload(data.len());
    assert_eq!(owner.append(&upload, "0", &data[..1]).header("upload-offset"), "1");
    drop(server);
    let (server, _apple) = signing_server(folder.path(), &[]);
    assert_eq!(server.visitor().offset(&upload).status, 401);
    let owner = server.owner();
    assert_eq!(owner.offset(&upload).header("upload-offset"), "1");
    assert_eq!(owner.append(&upload, "0", &data).status, 409);
    assert_eq!(owner.post(&format!("{upload}/finish")).status, 409);
    assert_eq!(owner.append(&upload, "1", &[&data[1..], b"more"].concat()).status, 413);
    let received: usize = owner.offset(&upload).header("upload-offset").parse().unwrap();
    assert_eq!(owner.append(&upload, &received.to_string(), &data[received..]).status, 204);
    let done = owner.post(&format!("{upload}/finish"));
    assert_eq!(done.status, 200, "{}", done.text());
    // The browser may not have heard the answer and asks again.
    let again = owner.post(&format!("{upload}/finish")).json();
    assert_eq!(again["job"], done.json()["job"]);
    assert_eq!((&done.json()["created"], &again["created"]), (&json!(true), &json!(false)));
    // Signing right away is something else: that job would never be signed by itself.
    assert_eq!(owner.post_json(&format!("{upload}/finish"), json!({})).status, 409);
    owner.wait_for(done.json()["job"].as_str().unwrap(), &["review"]);
}

#[test]
fn a_failed_hand_over_can_be_repeated() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let data = ipa(&demo_app(&[], &[]));
    let upload = owner.create_upload(data.len());
    owner.append(&upload, "0", &data);
    let jobs = folder.path().join("jobs");
    std::fs::rename(&jobs, folder.path().join("away")).unwrap(); // saving the job now fails
    assert_eq!(owner.post(&format!("{upload}/finish")).status, 500);
    assert!(server.services.store.all().is_empty());
    std::fs::rename(folder.path().join("away"), &jobs).unwrap();
    assert_eq!(owner.offset(&upload).header("upload-offset"), data.len().to_string());
    let job = owner.post(&format!("{upload}/finish")).json()["job"].as_str().unwrap().to_owned();
    owner.wait_for(&job, &["review"]);
}

#[test]
fn uploads_are_checked_before_anything_is_stored() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[("MAX_UPLOAD_MB", "1")]);
    let owner = server.owner();
    let create =
        |headers: &[(&str, &str)], body: &[u8]| owner.send("POST", "/api/uploads?filename=a.ipa", headers, body).status;
    assert_eq!(create(&[OWN, ("upload-length", "9")], b""), 412);
    assert_eq!(create(&[OWN, TUS], b""), 400);
    assert_eq!(create(&[OWN, TUS, ("upload-length", "0")], b""), 400);
    assert_eq!(create(&[OWN, TUS, ("upload-length", "2000000")], b""), 413);
    assert_eq!(create(&[OWN, TUS, ("upload-length", "9")], b"PK"), 400);
    let other = owner.send("POST", "/api/uploads?filename=a.zip", &[OWN, TUS, ("upload-length", "9")], b"");
    assert_eq!(other.status, 400);
    assert!(std::fs::read_dir(folder.path().join("uploads")).unwrap().next().is_none());

    let upload = owner.create_upload(5);
    assert_eq!(owner.send("PATCH", &upload, &[OWN, TUS], b"PK").status, 415);
    assert_eq!(owner.append(&upload, "-1", b"PK").status, 400);
    assert_eq!(owner.append(&upload, "0", b"hello").status, 204);
    assert_eq!(owner.post(&format!("{upload}/finish")).status, 400); // not a ZIP
    assert_eq!(owner.offset(&upload).status, 404);
}

#[test]
fn abandoned_uploads_disappear() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let file = |upload: &str| folder.path().join("uploads").join(upload.rsplit('/').next().unwrap()).join("file");
    let cancelled = owner.create_upload(12);
    assert_eq!(owner.send("DELETE", &cancelled, &[TUS], b"").status, 403);
    assert_eq!(owner.send("DELETE", &cancelled, &[OWN, TUS], b"").status, 204);
    assert_eq!(owner.offset(&cancelled).status, 404);
    let (expired, swept, recent) = (owner.create_upload(12), owner.create_upload(12), owner.create_upload(12));
    make_old(&file(&expired));
    assert_eq!(owner.offset(&expired).status, 410);
    assert!(!file(&expired).exists());
    make_old(&file(&swept));
    drop(server);
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    assert_eq!(owner.offset(&recent).status, 200);
    let started = std::time::Instant::now();
    while file(&swept).exists() {
        assert!(started.elapsed() < Duration::from_secs(10), "never swept");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn install_links_need_the_whole_secret() {
    let folder = tempfile::tempdir().unwrap();
    let server = instance(folder.path(), &[]);
    let file = folder.path().join("x.ipa");
    std::fs::write(&file, b"PK").unwrap();
    let build = Build {
        build_id: "b1".into(),
        bundle_id: "com.x".into(),
        name: "<X>".into(),
        version: "1.0".into(),
        ..Build::default()
    };
    let build = server.services.library.add(build, &file, None, None).unwrap();
    let phone = server.visitor();
    let page = format!("/i/{}", build.token);
    assert!(phone.get(&page).text().contains("&lt;X&gt;"));
    assert!(phone.get(&format!("{page}/manifest.plist")).text().contains("<string>com.x</string>"));
    assert_eq!(phone.get(&format!("{page}/app.ipa")).body, b"PK");
    assert_eq!(phone.get(&format!("{page}/qr.svg")).header("content-type"), "image/svg+xml");
    for wrong in ["/i/wrong/manifest.plist", &page[..page.len() - 1], "/i/b1"] {
        assert_eq!(phone.get(wrong).status, 404);
    }
    let owner = server.owner();
    let download = owner.get("/api/builds/b1/download");
    assert_eq!(download.header("content-disposition"), "attachment; filename=\"_X_-1.0-signed.ipa\"");
    assert_eq!(owner.send("DELETE", "/api/builds/b1", &[OWN], b"").status, 200);
    assert_eq!(phone.get(&page).status, 404);
}

fn save(client: &Client, fields: &[(&str, &str)], files: &[(&str, &str, &[u8])]) -> Answer {
    client.post_form("/api/settings", fields, files)
}

#[test]
fn first_setup_and_changing_everything_later() {
    let folder = tempfile::tempdir().unwrap();
    let private = folder.path().join("private");
    let start = || Server::start(Services::build(settings(folder.path(), &[])).unwrap(), false);
    let server = start();
    let code = std::fs::read_to_string(private.join("setup-code")).unwrap().trim().to_owned();
    let client = server.visitor();
    assert!(client.get("/login").text().contains(&code)); // filled in, so nobody has to copy it
    assert_eq!(save(&client, &[], &[]).status, 401);
    // A short password and the code itself are refused.
    for password in ["short", &code] {
        assert_eq!(
            client.login(&[("password", &code), ("new_password", password)]).header("location"),
            "/login?failed=2"
        );
    }
    assert_eq!(client.login(&[("password", &code), ("new_password", "permanent123")]).header("location"), "/");
    assert!(!private.join("setup-code").exists());
    assert!(client.get("/").text().contains("Set up signing"));
    assert_eq!(client.send("POST", "/api/uploads", &[OWN, TUS], b"").status, 409);
    assert_eq!(client.send("POST", "/api/settings", &[], b"").status, 403);

    let keys = credentials(TEAM);
    let files: [(&str, &str, &[u8]); 2] = [("CERT_P12", "cert.p12", &keys.p12), ("ASC_KEY_FILE", "key.p8", &keys.p8)];
    assert_eq!(save(&client, &[("KEEP_BUILDS", "0")], &[]).status, 400);
    assert_eq!(save(&client, &[], &[("ASC_KEY_FILE", "bad.p8", &vec![b'x'; 1 << 20])]).status, 400);
    assert_eq!(save(&client, &[("CERT_P12_PASSWORD", "wrong")], &files).status, 400);
    assert!(!server.services.ready());
    let fields = [
        ("CERT_P12_PASSWORD", EXPORT_PASSWORD),
        ("ASC_KEY_ID", "abc"),
        ("ASC_ISSUER_ID", "issuer"),
        ("KEEP_BUILDS", "3"),
        ("PUBLIC_URL", "https://sign.test/"),
    ];
    let answer = save(&client, &fields, &files);
    assert_eq!(answer.status, 200, "{}", answer.text());
    assert!(server.services.ready());
    let page = client.get("/settings").text();
    assert!(page.contains(TEAM) && !page.contains(EXPORT_PASSWORD) && !page.contains("permanent123"));
    let original = server.services.active().settings.cert_p12.clone().unwrap();
    // A bad change alters nothing and leaves no files behind.
    assert_eq!(save(&client, &[("ASC_KEY_ID", "changed")], &[("ASC_KEY_FILE", "bad.p8", b"invalid")]).status, 400);
    assert_eq!(server.services.active().settings.asc_key_id, "abc");
    assert_eq!(std::fs::read_dir(&private).unwrap().count(), 4); // two keys, the settings and the salt

    let old_session = client.cookie.lock().unwrap().clone();
    let others = credentials("OTHER");
    let files: [(&str, &str, &[u8]); 1] = [("CERT_P12", "cert.p12", &others.p12)];
    assert_eq!(save(&client, &[("APP_PASSWORD", "changed login")], &files).status, 200);
    assert!(!original.exists());
    assert_eq!(client.get("/settings").status, 200); // still logged in here
    assert!(!std::fs::read_to_string(private.join("settings.json")).unwrap().contains("changed login"));
    drop(server);

    let server = start();
    assert_eq!(server.services.active().identity.as_ref().unwrap().team_id, "OTHER");
    assert_eq!(server.services.active().settings.public_url, "https://sign.test");
    let client = server.visitor();
    *client.cookie.lock().unwrap() = old_session;
    assert_eq!(client.get("/api/status").status, 401);
    assert_eq!(client.login(&[("password", "changed login"), ("next", "/settings")]).header("location"), "/settings");
    assert_eq!(save(&client, &[("remove_CERT_P12", "on"), ("remove_ASC_KEY_FILE", "on")], &[]).status, 200);
    assert!(!server.services.ready());
    assert!(settings(folder.path(), &[]).cert_password.is_empty());
    assert_eq!(std::fs::read_dir(&private).unwrap().count(), 2);
}

#[test]
fn only_the_first_visitor_of_an_empty_instance_needs_no_code() {
    let folder = tempfile::tempdir().unwrap();
    let private = folder.path().join("private");
    let start = || Server::start(Services::build(settings(folder.path(), &[])).unwrap(), false);
    let code = || std::fs::read_to_string(private.join("setup-code")).unwrap().trim().to_owned();
    let server = start();
    let first = [("password", &*code()), ("new_password", "permanent123")];
    // A form from another site does not know the code.
    assert!(server.visitor().login(&first[1..]).header("location").contains("failed=1"));
    assert_eq!(server.visitor().login(&first).header("location"), "/");
    assert!(
        server.visitor().login(&[first[0], ("new_password", "someone else")]).header("location").contains("failed")
    );
    assert_eq!(server.visitor().login(&[("password", "permanent123")]).header("location"), "/");

    // Without its password, an instance that holds a key asks for the code again.
    let owner = server.visitor();
    owner.login(&[("password", "permanent123")]);
    assert_eq!(save(&owner, &[], &[("ASC_KEY_FILE", "key.p8", &credentials(TEAM).p8)]).status, 200);
    drop(server);
    let file = private.join("settings.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["password_hash"] = "".into();
    std::fs::write(&file, saved.to_string()).unwrap();
    let server = start();
    let page = server.visitor().get("/login").text();
    assert!(page.contains("setup-code") && !page.contains(&code()));
    let answer = server.visitor().login(&[("password", &code()), ("new_password", "permanent123")]);
    assert_eq!(answer.header("location"), "/");
}

#[test]
fn an_instance_with_jobs_or_uploads_does_not_give_its_code_away() {
    // In development, apps can be read without credentials, so these can be all there is.
    for (kept, shown) in [("jobs/old.json", false), ("uploads/20261224-120000-abcdef/file", false), ("", true)] {
        let folder = tempfile::tempdir().unwrap();
        if !kept.is_empty() {
            let file = folder.path().join(kept);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, r#"{"id":"old","state":"cancelled"}"#).unwrap();
        }
        let server = Server::start(Services::build(settings(folder.path(), &[])).unwrap(), true);
        let code = std::fs::read_to_string(folder.path().join("private/setup-code")).unwrap();
        assert_eq!(server.visitor().get("/login").text().contains(code.trim()), shown, "{kept}");
    }
}

#[test]
fn the_setup_leads_from_a_key_to_a_signed_app() {
    let folder = tempfile::tempdir().unwrap();
    let apple = Apple::start(1);
    apple.account.lock().unwrap().devices.clear();
    let values = settings(folder.path(), &[("APP_PASSWORD", LOGIN)]);
    let services = Services::with_api_root(values, &apple.root).unwrap();
    services.runner.start();
    let server = Server::start(services, false);
    let owner = server.owner();
    let requests = |start: &str| {
        apple.account.lock().unwrap().requests.iter().filter(|request| request.starts_with(start)).count()
    };
    let certificate = || owner.post(CREATE_CERTIFICATE);
    assert!(owner.get("/").text().contains("Connect your Apple account"));
    assert!(owner.get("/").text().contains(concat!("v", env!("CARGO_PKG_VERSION"))), "the sidebar names the version");
    assert_eq!((server.visitor().post(CREATE_CERTIFICATE).status, certificate().status), (401, 400));

    // A key Apple refuses is not stored.
    let key = credentials(TEAM).p8;
    let connect = |key: &[u8]| {
        let ids = [("ASC_KEY_ID", "KEY"), ("ASC_ISSUER_ID", "ISSUER")];
        owner.post_form("/api/setup/key", &ids, &[("ASC_KEY_FILE", "AuthKey_KEY.p8", key)])
    };
    apple.account.lock().unwrap().refuse.push(("GET /v1/certificates".into(), 403, json!({})));
    let refused = connect(&key);
    assert_eq!((refused.status, refused.text().contains("Admin role")), (400, true));
    assert_eq!(connect(b"nonsense").status, 400);
    assert!(server.services.active().settings.asc_key_file.is_none());
    assert_eq!(std::fs::read_dir(folder.path().join("private")).unwrap().count(), 1); // the session salt
    assert_eq!(connect(&key).status, 200);

    // The account is full, then there is room. A second click makes no second certificate.
    let full = json!({"errors": [{"detail": "You already have a certificate."}]});
    apple.account.lock().unwrap().refuse.push(("POST /v1/certificates".into(), 409, full));
    assert!(certificate().text().contains("You already have a certificate. Revoke"));
    assert!(!server.services.ready());
    // A page that still shows another account changes nothing in this one.
    let outdated = owner.post("/api/setup/certificate?key=OLD");
    assert_eq!((outdated.status, outdated.text().contains("Another team key")), (400, true));
    let made = certificate();
    assert_eq!(made.status, 200, "{}", made.text());
    assert_eq!((certificate().status, requests("POST /v1/certificates")), (400, 2));
    assert_eq!(server.services.active().identity.as_ref().unwrap().team_id, TEAM);

    assert!(owner.get("/partials/devices?key=KEY").text().contains("UDID"));
    let device = |key: &str, udid: &str| {
        owner.post_json(&format!("/api/setup/device?key={key}"), json!({"name": "My iPhone", "udid": udid})).status
    };
    assert_eq!((device("KEY", "00008110"), requests("POST /v1/devices")), (400, 0));
    assert_eq!((device("OLD", "00008110-000A1B2C3D4E5F60"), requests("POST /v1/devices")), (400, 0));
    assert_eq!(device("KEY", " 00008110-000A1B2C3D4E5F60 "), 200);
    assert!(owner.get("/partials/devices?key=KEY").text().contains("1 device: My iPhone"));
    assert!(owner.get("/").text().contains("Set the address"));
    assert_eq!(save(&owner, &[("PUBLIC_URL", "https://sign.example")], &[]).status, 200);
    let start = owner.get("/").text();
    assert!(start.contains("None yet") && !start.contains("Set the address"));

    // After a restart everything is still there.
    drop(server);
    let services = Services::with_api_root(settings(folder.path(), &[("APP_PASSWORD", LOGIN)]), &apple.root).unwrap();
    assert!(services.ready());
    // Only Apple knows the devices, so the page asks once more and then goes on by itself.
    let server = Server::start(services, false);
    let owner = server.owner();
    assert!(owner.get("/").text().contains("/partials/devices?key=KEY"));
    assert!(owner.get("/partials/devices?key=KEY").text().contains("data-outdated"));
    assert!(owner.get("/").text().contains("None yet"));
}

#[test]
fn only_one_first_password_wins() {
    for _ in 0..5 {
        let folder = tempfile::tempdir().unwrap();
        let server = Server::start(Services::build(settings(folder.path(), &[])).unwrap(), false);
        let code = std::fs::read_to_string(folder.path().join("private/setup-code")).unwrap().trim().to_owned();
        let choose = |password: &str| {
            let answer = server.visitor().login(&[("password", &code), ("new_password", password)]);
            answer.header("location") == "/"
        };
        let (first, second) = std::thread::scope(|scope| {
            let other = scope.spawn(|| choose("second password"));
            (choose("first password"), other.join().unwrap())
        });
        assert!(first != second, "{first} {second}");
        let works = |password: &str| server.visitor().login(&[("password", password)]).header("location") == "/";
        assert_eq!((works("first password"), works("second password")), (first, second));
    }
}

/// As the page of [`with_team_key`] asks for it.
const CREATE_CERTIFICATE: &str = "/api/setup/certificate?key=KEY";

/// A server whose settings hold a team key, but no certificate yet.
fn with_team_key(folder: &std::path::Path, more: &[(&str, &str)]) -> (Server, Apple) {
    let apple = Apple::start(1);
    let values = settings(folder, &[&[("APP_PASSWORD", LOGIN)], more].concat());
    let server = Server::start(Services::with_api_root(values, &apple.root).unwrap(), false);
    let ids = [("ASC_KEY_ID", "KEY"), ("ASC_ISSUER_ID", "ISSUER")];
    let answer = save(&server.owner(), &ids, &[("ASC_KEY_FILE", "key.p8", &credentials(TEAM).p8)]);
    assert_eq!(answer.status, 200, "{}", answer.text());
    (server, apple)
}

fn change(services: &std::sync::Arc<Services>, fields: &[(&str, &str)], files: Vec<(&str, Vec<u8>)>) {
    let fields = fields.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
    services.configure(fields, files.into_iter().map(|(name, data)| (name.to_owned(), data)).collect()).unwrap();
}

#[test]
fn a_new_certificate_never_replaces_newer_settings_and_is_not_lost() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = with_team_key(folder.path(), &[]);
    let owner = server.owner();
    let services = server.services.clone();
    let uploaded = credentials("OTHER").p12;
    let upload = move || change(&services, &[("CERT_P12_PASSWORD", EXPORT_PASSWORD)], vec![("CERT_P12", uploaded)]);
    apple.account.lock().unwrap().meanwhile = Some(("POST /v1/certificates".into(), Box::new(upload)));
    let answer = owner.post(CREATE_CERTIFICATE);
    assert_eq!((answer.status, answer.text().contains("changed somewhere else")), (400, true));
    assert_eq!(server.services.active().identity.as_ref().unwrap().team_id, "OTHER");

    // Once there is room for it, the one Apple already made is used.
    assert_eq!(save(&owner, &[("remove_CERT_P12", "on")], &[]).status, 200);
    let answer = owner.post(CREATE_CERTIFICATE);
    assert_eq!(answer.status, 200, "{}", answer.text());
    assert_eq!(server.services.active().identity.as_ref().unwrap().team_id, TEAM);
    let made =
        apple.account.lock().unwrap().requests.iter().filter(|request| *request == "POST /v1/certificates").count();
    assert_eq!(made, 1);
}

#[test]
fn a_certificate_whose_answer_got_lost_is_found_again() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = with_team_key(folder.path(), &[]);
    let owner = server.owner();
    apple.account.lock().unwrap().lose_certificate = true;
    let answer = owner.post(CREATE_CERTIFICATE);
    assert_eq!((answer.status, answer.text().contains("Try again")), (400, true), "{}", answer.text());
    assert!(server.services.active().identity.is_none());

    let answer = owner.post(CREATE_CERTIFICATE);
    assert_eq!(answer.status, 200, "{}", answer.text());
    assert_eq!(server.services.active().identity.as_ref().unwrap().team_id, TEAM);
    let made =
        apple.account.lock().unwrap().requests.iter().filter(|request| *request == "POST /v1/certificates").count();
    assert_eq!(made, 1);
}

#[test]
fn an_unsaved_certificate_survives_a_switch_to_another_account_and_back() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = with_team_key(folder.path(), &[]);
    let owner = server.owner();
    let services = server.services.clone();
    let switch = move || change(&services, &[("ASC_ISSUER_ID", "ANOTHER")], vec![]);
    apple.account.lock().unwrap().meanwhile = Some(("POST /v1/certificates".into(), Box::new(switch)));
    assert_eq!(owner.post(CREATE_CERTIFICATE).status, 400);
    // The other account gets its own, and the first one is still there afterwards.
    assert_eq!(owner.post(CREATE_CERTIFICATE).status, 200);
    assert_eq!(save(&owner, &[("remove_CERT_P12", "on"), ("ASC_ISSUER_ID", "ISSUER")], &[]).status, 200);
    assert_eq!(owner.post(CREATE_CERTIFICATE).status, 200);
    let made =
        apple.account.lock().unwrap().requests.iter().filter(|request| *request == "POST /v1/certificates").count();
    assert_eq!(made, 2);
}

#[test]
fn the_key_step_takes_nothing_but_the_key() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = with_team_key(folder.path(), &[]);
    let owner = server.owner();
    assert_eq!(owner.post_form("/api/setup/key", &[("ASC_KEY_ID", "KEY")], &[]).status, 200);
    let answer = owner.post_form("/api/setup/key", &[("ASC_KEY_ID", "KEY"), ("KEEP_BUILDS", "2")], &[]);
    assert_eq!((answer.status, answer.text().contains("Only the team key")), (400, true));
}

#[test]
fn devices_of_another_account_are_not_shown_and_do_not_finish_the_setup() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = with_team_key(folder.path(), &[]);
    change(&server.services, &[("PUBLIC_URL", "https://sign.example")], vec![]);
    assert_eq!(server.owner().post(CREATE_CERTIFICATE).status, 200);
    server.services.devices("KEY").unwrap().unwrap();
    assert!(server.services.is_set_up());
    // Other settings keep what is known, another account does not.
    change(&server.services, &[("KEEP_BUILDS", "3")], vec![]);
    assert!(server.services.is_set_up());
    let services = server.services.clone();
    let switch = move || change(&services, &[("ASC_ISSUER_ID", "ANOTHER")], vec![]);
    apple.account.lock().unwrap().meanwhile = Some(("GET /v1/devices".into(), Box::new(switch)));
    let shown = |key: &str| server.owner().get(&format!("/partials/devices?key={key}")).text();
    let page = shown("KEY");
    assert!(page.contains("data-outdated") && !page.contains("iPhone"), "{page}");
    assert!(!server.services.is_set_up());
    // Neither are those of the account in use on a page that still shows the old one.
    change(&server.services, &[("ASC_KEY_ID", "NEW"), ("PUBLIC_URL", "http://sign.example")], vec![]);
    assert!(!shown("KEY").contains("iPhone"));
    assert!(shown("NEW").contains("iPhone"));
    // Settings that do not change the account leave the answer alone.
    let services = server.services.clone();
    let keep = move || change(&services, &[("KEEP_BUILDS", "4")], vec![]);
    apple.account.lock().unwrap().meanwhile = Some(("GET /v1/devices".into(), Box::new(keep)));
    assert!(shown("NEW").contains("iPhone"));
}

/// A form upload that stops in the middle of its file until `finish` is called.
struct SlowForm {
    stream: std::net::TcpStream,
}

impl SlowForm {
    const REST: &str = "end\r\n--edge--\r\n";

    /// Returns once the server has let the request in and reads its body.
    fn start(server: &Server, client: &Client, path: &str, field: &str) -> SlowForm {
        use std::io::{Read, Write};
        let start = format!("--edge\r\ncontent-disposition: form-data; {field}\r\n\r\n");
        let mut stream = std::net::TcpStream::connect(server.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            stream,
            "POST {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\nexpect: 100-continue\r\ncookie: {}\r\n\
             x-requested-with: sideload-signer\r\ncontent-type: multipart/form-data; boundary=edge\r\n\
             content-length: {}\r\n\r\n",
            client.cookie.lock().unwrap(),
            start.len() + SlowForm::REST.len()
        )
        .unwrap();
        let mut answer = [0; 25];
        stream.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"HTTP/1.1 100 Continue\r\n\r\n");
        stream.write_all(start.as_bytes()).unwrap();
        SlowForm { stream }
    }

    fn finish(mut self) -> String {
        use std::io::{Read, Write};
        self.stream.write_all(SlowForm::REST.as_bytes()).unwrap();
        let mut answer = String::new();
        self.stream.read_to_string(&mut answer).unwrap();
        answer
    }
}

#[test]
fn a_session_that_ended_meanwhile_cannot_save_settings() {
    let folder = tempfile::tempdir().unwrap();
    let start = || Server::start(Services::build(settings(folder.path(), &[])).unwrap(), false);
    let server = start();
    let code = std::fs::read_to_string(folder.path().join("private/setup-code")).unwrap().trim().to_owned();
    let owner = server.visitor();
    owner.login(&[("password", &code), ("new_password", "first password")]);
    let other = server.visitor();
    other.login(&[("password", "first password")]);
    let form = SlowForm::start(&server, &other, "/api/settings", "name=\"APP_PASSWORD\"\r\n\r\ntaken over ");
    let key = SlowForm::start(&server, &other, "/api/setup/key", "name=\"ASC_KEY_ID\"");
    assert_eq!(save(&owner, &[("APP_PASSWORD", "second password")], &[]).status, 200);
    let answer = form.finish();
    assert!(answer.starts_with("HTTP/1.1 401") && !answer.contains("set-cookie"), "{answer}");
    let answer = key.finish();
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
    assert_eq!(server.visitor().login(&[("password", "second password")]).header("location"), "/");
}

#[test]
fn a_file_that_arrives_after_its_job_was_cancelled_is_dropped() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&[], &[])));
    owner.wait_for(&job, &["review"]);
    let path = format!("/api/jobs/{job}/attachments");
    let form = SlowForm::start(&server, &owner, &path, "name=\"file\"; filename=\"Tweak.dylib\"");
    let arriving = server.services.runner.attachments_dir(&job);
    let started = std::time::Instant::now();
    while std::fs::read_dir(&arriving).map_or(0, Iterator::count) == 0 {
        assert!(started.elapsed() < Duration::from_secs(10), "never stored");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(owner.post(&format!("/api/jobs/{job}/cancel")).status, 200);
    let answer = form.finish();
    assert!(answer.starts_with("HTTP/1.1 409"), "{answer}");
    let data = owner.get(&format!("/api/jobs/{job}")).json();
    assert_eq!((data["state"].as_str(), &data["attachments"]), (Some("cancelled"), &json!([])));
}

#[test]
fn a_job_is_either_cancelled_or_signed() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let data = ipa(&demo_app(&[], &[]));
    for round in 0..20 {
        let job = owner.upload(&data);
        let cancel = || assert_eq!(owner.post(&format!("/api/jobs/{job}/cancel")).status, 200);
        if round % 2 == 0 {
            cancel(); // while the app is read
            owner.wait_for(&job, &["cancelled"]);
            continue;
        }
        owner.wait_for(&job, &["review"]);
        std::thread::scope(|scope| {
            scope.spawn(cancel);
            owner.post_json(&format!("/api/jobs/{job}/options"), json!({}));
        });
        let job = owner.wait_for(&job, &["cancelled", "done", "failed"]);
        assert_ne!(job["state"], "failed", "{}", job["error"]);
    }
}

#[test]
fn finishing_an_upload_twice_at_once_makes_one_job() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let data = ipa(&demo_app(&[], &[]));
    for _ in 0..10 {
        let upload = owner.create_upload(data.len());
        assert_eq!(owner.append(&upload, "0", &data).status, 204);
        let finish = || owner.post(&format!("{upload}/finish"));
        let answers = std::thread::scope(|scope| {
            let other = scope.spawn(finish);
            [finish(), other.join().unwrap()]
        });
        // The slower one either hears of the same job or that the other is still at it.
        let statuses = answers.each_ref().map(|answer| answer.status);
        assert!(statuses.iter().all(|status| [200, 423].contains(status)), "{statuses:?}");
        // Only the one that made the job may cancel it.
        let makers = answers.iter().filter(|answer| answer.status == 200 && answer.json()["created"] == true);
        assert_eq!(makers.count(), 1);
    }
    assert_eq!(server.services.store.all().len(), 10);
}

#[test]
fn a_broken_certificate_can_be_removed() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = with_team_key(folder.path(), &[]);
    assert_eq!(server.owner().post(CREATE_CERTIFICATE).status, 200);
    let file = server.services.active().settings.cert_p12.clone().unwrap();
    drop(server);
    std::fs::remove_file(file).unwrap();
    let values = settings(folder.path(), &[("APP_PASSWORD", LOGIN)]);
    let server = Server::start(Services::with_api_root(values, &apple.root).unwrap(), false);
    let owner = server.owner();
    for page in ["/", "/settings"] {
        let page = owner.get(page).text();
        assert!(page.contains("certificate cannot be used") && !page.contains("Create a certificate"));
        assert!(page.contains("The new file has no password"));
    }
    assert!(owner.get("/settings").text().contains("Remove certificate"));
    assert_eq!(save(&owner, &[("remove_CERT_P12", "on")], &[]).status, 200);
    assert!(owner.get("/").text().contains("Create a certificate"));
    assert_eq!(owner.post(CREATE_CERTIFICATE).status, 200);
}

#[test]
fn the_setup_respects_a_certificate_password_from_the_environment() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = with_team_key(folder.path(), &[("CERT_P12_PASSWORD", EXPORT_PASSWORD)]);
    let owner = server.owner();
    let page = owner.get("/").text();
    assert!(page.contains("<code>CERT_P12_PASSWORD</code>") && !page.contains("Create a certificate"));
    assert!(!owner.get("/settings").text().contains("Create a certificate"));
    assert_eq!(save(&owner, &[], &[("CERT_P12", "cert.p12", &credentials(TEAM).p12)]).status, 200);
    assert!(server.services.ready());
}

#[test]
fn the_environment_locks_settings() {
    let folder = tempfile::tempdir().unwrap();
    let server = instance(folder.path(), &[("ASC_KEY_ID", "locked")]);
    let owner = server.owner();
    assert_eq!(save(&owner, &[("ASC_KEY_ID", "other")], &[]).status, 400);
    assert_eq!(save(&owner, &[("APP_PASSWORD", "other password")], &[]).status, 400);
    assert_eq!(save(&owner, &[("ASC_ISSUER_ID", "issuer")], &[]).status, 200);
    let saved = std::fs::read_to_string(folder.path().join("private/settings.json")).unwrap();
    assert!(saved.contains("issuer") && !saved.contains(LOGIN));
}

#[test]
fn settings_wait_for_unfinished_jobs() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&[], &[])));
    owner.wait_for(&job, &["review"]);
    let answer = save(&owner, &[("KEEP_BUILDS", "2")], &[]);
    assert_eq!((answer.status, answer.json()["detail"].as_str().unwrap().contains("pending jobs")), (400, true));
}

#[test]
fn development_reads_apps_without_credentials() {
    let folder = tempfile::tempdir().unwrap();
    let services = Services::build(settings(folder.path(), &[("APP_PASSWORD", LOGIN)])).unwrap();
    services.runner.start();
    let server = Server::start(services, true);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&["com.example.demo.share"], &[])));
    let data = owner.wait_for(&job, &["review", "failed"]);
    assert_eq!(data["app"]["bundles"].as_array().unwrap().len(), 2);
    let page = owner.get(&format!("/jobs/{job}")).text();
    assert!(page.contains("Development mode") && page.contains("<button class=\"button primary\" disabled>"));
    assert_eq!(owner.post_json(&format!("/api/jobs/{job}/options"), json!({})).status, 409);
    assert_eq!(owner.get("/__dev/revision").status, 200);
}
