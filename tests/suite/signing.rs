//! From the uploaded IPA to the installable app, over HTTP and with a stand-in for Apple.

use base64::Engine;
use serde_json::{Value, json};
use sideload_signer::ipa::macho;
use sideload_signer::ipa::plists;

use crate::support::*;

fn installed(server: &Server, job: &Value) -> Vec<u8> {
    let answer = server.visitor().get(&format!("/i/{}/app.ipa", job["build"]["token"].as_str().unwrap()));
    assert_eq!(answer.status, 200);
    answer.body
}

#[test]
fn an_uploaded_app_is_signed_and_installable() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.signed(&ipa(&demo_app(&["com.example.demo.share"], &[])), json!({"display_name": "My Demo"}));
    assert_eq!(job["state"], "done", "{}", job["error"]);
    let build = &job["build"];
    assert_eq!((build["bundle_id"].as_str(), build["version"].as_str()), (Some("com.example.demo"), Some("1.2.3")));

    // Everything iOS asks for is there without a login.
    let page = format!("/i/{}", build["token"].as_str().unwrap());
    let phone = server.visitor();
    let manifest = phone.get(&format!("{page}/manifest.plist"));
    assert!(manifest.text().contains(&format!("https://sign.example{page}/app.ipa")));
    let part = phone.send("GET", &format!("{page}/app.ipa"), &[("range", "bytes=0-3")], b"");
    assert_eq!((part.status, part.body.as_slice()), (206, b"PK\x03\x04".as_slice()));

    let (tree, app) = open(&installed(&server, &job)).unwrap();
    assert_eq!(app.name, "My Demo");
    let resources = tree.read("Payload/Demo.app/_CodeSignature/CodeResources", 1 << 20).unwrap();
    let sealed = plists::parse_dictionary(&resources).unwrap();
    assert!(sealed["files2"].as_dictionary().unwrap().contains_key("Assets.car"));
    let ids: Vec<String> = app
        .bundles
        .iter()
        .map(|bundle| {
            let path = format!("{}/{}", app.path(&bundle.relpath), bundle.executable);
            let program = macho::inspect(&tree.read(&path, 1 << 24).unwrap());
            plists::text(program.entitlements().unwrap(), &["application-identifier"])
        })
        .collect();
    let app_id = "TEAMID1234.com.example.demo.TEAMID1234";
    assert_eq!(ids, [app_id.to_owned(), format!("{app_id}.share")]);
    let account = apple.account.lock().unwrap();
    assert!(account.capabilities.values().any(|enabled| enabled.contains("PUSH_NOTIFICATIONS")));
}

#[test]
fn signing_again_uses_the_stored_original_and_the_same_settings() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let first = owner.signed(&ipa(&demo_app(&[], &[])), json!({"display_name": "Kept", "version": "9.9"}));
    let build = first["build"]["build_id"].as_str().unwrap();
    let answer = owner.post(&format!("/api/builds/{build}/resign")).json();
    let second = owner.wait_for(answer["job"].as_str().unwrap(), &["done", "failed"]);
    assert_eq!((second["build"]["name"].as_str(), second["build"]["version"].as_str()), (Some("Kept"), Some("9.9")));
    assert_eq!(second["upload"]["reused"], true);
    // The profile of the first run still fits, so Apple is not asked for another one.
    let requests = apple.account.lock().unwrap().requests.clone();
    assert_eq!(requests.iter().filter(|request| *request == "POST /v1/profiles").count(), 1);
    // Only the newest build keeps its original.
    assert_eq!(owner.post(&format!("/api/builds/{build}/resign")).status, 409);

    let review = format!("/api/builds/{}/resign?review=1", second["build"]["build_id"].as_str().unwrap());
    let job = owner.post(&review).json()["job"].as_str().unwrap().to_owned();
    owner.wait_for(&job, &["review"]);
    let page = owner.get(&format!("/jobs/{job}")).text();
    assert!(page.contains("signed with before") && page.contains("value=\"Kept\"") && page.contains("value=\"9.9\""));
}

#[test]
fn an_extension_apple_refuses_is_left_out() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = signing_server(folder.path(), &[]);
    let refusal = json!({"errors": [{"detail": "An App ID with that name exists elsewhere"}]});
    let share = "GET /v1/bundleIds?filter%5Bidentifier%5D=com.example.demo.TEAMID1234.share";
    apple.account.lock().unwrap().refuse.push((share.into(), 409, refusal));
    let job = server.owner().signed(&ipa(&demo_app(&["com.example.demo.share"], &[])), json!({}));
    assert_eq!(job["state"], "done", "{}", job["error"]);
    assert!(job["warnings"][0].as_str().unwrap().contains("exists elsewhere"));
    assert_eq!(open(&installed(&server, &job)).unwrap().1.nested().len(), 0);
}

#[test]
fn a_refusal_for_the_app_itself_ends_the_job() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = signing_server(folder.path(), &[]);
    let refusal = json!({"errors": [{"detail": "The key was revoked"}]});
    apple.account.lock().unwrap().refuse.push(("GET /v1/devices".into(), 401, refusal));
    let owner = server.owner();
    let job = owner.signed(&ipa(&demo_app(&[], &[])), json!({}));
    assert_eq!((job["state"].as_str(), job["error"].as_str()), (Some("failed"), Some("The key was revoked")));
    assert!(owner.get(&format!("/jobs/{}", job["id"].as_str().unwrap())).text().contains("The key was revoked"));
    assert!(std::fs::read_dir(folder.path().join("work")).unwrap().next().is_none());
}

#[test]
fn missing_app_groups_come_with_instructions() {
    let folder = tempfile::tempdir().unwrap();
    let (server, apple) = signing_server(folder.path(), &[]);
    let files = ipa(&demo_app(&["com.example.demo.share"], &["group.com.example.demo"]));
    apple.account.lock().unwrap().groups.insert("com.example.demo.TEAMID1234".into(), vec!["group.mine".into()]);
    let owner = server.owner();
    let job = owner.signed(&files, json!({}));
    assert_eq!(job["fixes"].as_array().unwrap().len(), 1);
    assert_eq!(job["fixes"][0]["title"], "Give Share an app group");
    let page = owner.get(&format!("/builds/{}", job["build"]["build_id"].as_str().unwrap())).text();
    assert!(page.contains("<strong>group.mine</strong>") && page.contains("https://developer.apple.com/account/"));
}

#[test]
fn a_tweak_is_added_and_an_old_one_removed() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let mut files = demo_app(&[], &[]);
    let old = ["/usr/lib/libz.dylib", "@rpath/Old.dylib"];
    files.insert("Payload/Demo.app/Demo".into(), Program { libraries: &old, code: 9000, ..Default::default() }.build());
    files.insert("Payload/Demo.app/Frameworks/Old.dylib".into(), program(&[]));
    let owner = server.owner();
    let job = owner.upload(&ipa(&files));
    owner.wait_for(&job, &["review"]);
    let attached =
        owner.post_form(&format!("/api/jobs/{job}/attachments"), &[], &[("file", "New.dylib", &program(&[]))]);
    assert_eq!(attached.json()["name"], "New.dylib");
    let missing = owner.post_json(&format!("/api/jobs/{job}/options"), json!({"inject": ["Other.dylib"]}));
    assert_eq!(missing.status, 400);
    let options = json!({"inject": ["New.dylib"], "remove_dylibs": ["@rpath/Old.dylib"]});
    assert_eq!(owner.post_json(&format!("/api/jobs/{job}/options"), options).status, 200);
    let job = owner.wait_for(&job, &["done", "failed"]);
    assert_eq!(job["state"], "done", "{}", job["error"]);
    let (tree, app) = open(&installed(&server, &job)).unwrap();
    assert_eq!(app.main().dylibs.len(), 2, "{:?}", app.main().dylibs);
    assert!(app.main().dylibs[1].ends_with("New.dylib"));
    assert!(tree.files().any(|(path, _)| path.ends_with("/New.dylib")));
}

#[test]
fn every_level_of_compression_gives_a_whole_app() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    // Sign, then sign the result again: its programs are compressed, so their blocks can be reused.
    let first = owner.signed(&ipa(&demo_app(&["com.example.demo.share"], &[])), json!({}));
    let input = installed(&server, &first);
    for level in [0, 1, 6, 9] {
        let job = owner.signed(&input, json!({"zip_level": level}));
        assert_eq!(job["state"], "done", "{}", job["error"]);
        let (tree, _) = open(&installed(&server, &job)).unwrap();
        for (path, node) in tree.files() {
            tree.contents(node, 1 << 24).unwrap_or_else(|error| panic!("{path} at level {level}: {error}"));
        }
    }
}

#[test]
fn a_waiting_job_can_be_cancelled_and_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&[], &[])));
    owner.wait_for(&job, &["review"]);
    let address = format!("/api/jobs/{job}");
    assert_eq!(owner.send("DELETE", &address, &[OWN], b"").status, 409);
    assert_eq!(owner.post(&format!("{address}/cancel")).status, 200);
    assert_eq!(owner.get(&address).json()["state"], "cancelled");
    assert_eq!(owner.post_json(&format!("{address}/options"), json!({})).status, 400);
    assert_eq!(owner.send("DELETE", &address, &[OWN], b"").status, 200);
    assert_eq!(owner.get(&address).status, 404);
}

#[test]
fn an_open_page_hears_of_changes_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&[], &[])));
    owner.wait_for(&job, &["review"]);
    let live =
        |revision: u64, log: u64| owner.get(&format!("/partials/jobs/{job}?revision={revision}&log={log}")).json();
    let known = live(0, 0);
    assert_eq!(known["state"], "review");
    assert!(known["parts"]["job-main"].as_str().unwrap().contains("Sign Demo"));
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| live(known["revision"].as_u64().unwrap(), known["log_total"].as_u64().unwrap()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        server.owner().post(&format!("/api/jobs/{job}/cancel"));
        let news = waiting.join().unwrap();
        assert_eq!((news["state"].as_str(), news["finished"].as_bool()), (Some("cancelled"), Some(true)));
        assert_eq!(news["log"].as_array().unwrap().len(), 1);
    });
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn activity_does_not_offer_deleted_apps() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.signed(&ipa(&demo_app(&[], &[])), json!({}));
    let shown = |text: &str| owner.get("/jobs").text().contains(text);
    assert!(shown("Ready to install") && !shown("Deleted"));
    let build = job["build"]["build_id"].as_str().unwrap();
    assert_eq!(owner.send("DELETE", &format!("/api/builds/{build}"), &[OWN], b"").status, 200);
    assert!(shown("Deleted") && !shown("Ready to install"));
}

#[test]
fn a_library_is_replaced_by_one_with_the_same_name() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let mut files = demo_app(&[], &[]);
    let old = "@executable_path/Tweak.dylib";
    files.insert("Payload/Demo.app/Demo".into(), Program { libraries: &[old], ..Default::default() }.build());
    files.insert("Payload/Demo.app/Tweak.dylib".into(), program(&[]));
    let owner = server.owner();
    let job = owner.upload(&ipa(&files));
    owner.wait_for(&job, &["review"]);
    let new = Program { code: 9000, ..Default::default() }.build();
    owner.post_form(&format!("/api/jobs/{job}/attachments"), &[], &[("file", "Tweak.dylib", &new)]);
    let options = json!({"inject": ["Tweak.dylib"], "remove_dylibs": [old]});
    assert_eq!(owner.post_json(&format!("/api/jobs/{job}/options"), options).status, 200);
    let job = owner.wait_for(&job, &["done", "failed"]);
    assert_eq!(job["state"], "done", "{}", job["error"]);
    let (tree, app) = open(&installed(&server, &job)).unwrap();
    assert_eq!(app.main().dylibs, [old]);
    let node = tree.node("Payload/Demo.app/Tweak.dylib").expect("the new library is in the app");
    assert!(tree.size(node) >= new.len() as u64);
}

#[test]
fn a_new_icon_replaces_only_icons() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let mut files = demo_app(&[], &[]);
    let icons = plist::Value::Array(vec!["Icon.png".into(), "AppIcon".into()]);
    files.insert(
        "Payload/Demo.app/Info.plist".into(),
        info_plist("com.example.demo", "Demo", &[("CFBundleIconFiles", icons)]),
    );
    let icons = ["Icon.png", "Icon@2x.png", "Icon~ipad.png", "Icon@3x~iphone.png", "AppIcon83.5x83.5@2x~ipad.png"];
    let others = ["IconHelp.png", "Icon2.png", "Icon@2x-old.png", "AppIconBackground.png", "Icon~other.png"];
    for name in icons.iter().chain(&others) {
        files.insert(format!("Payload/Demo.app/{name}"), b"old".to_vec());
    }
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let picture = base64::engine::general_purpose::STANDARD.decode(pixel).unwrap();
    let owner = server.owner();
    let job = owner.upload(&ipa(&files));
    owner.wait_for(&job, &["review"]);
    owner.post_form(&format!("/api/jobs/{job}/attachments"), &[], &[("file", "new.png", &picture)]);
    assert_eq!(owner.post_json(&format!("/api/jobs/{job}/options"), json!({"icon": "new.png"})).status, 200);
    let job = owner.wait_for(&job, &["done", "failed"]);
    assert_eq!(job["state"], "done", "{}", job["error"]);
    let (tree, _) = open(&installed(&server, &job)).unwrap();
    let replaced = |name: &str| *tree.read(&format!("Payload/Demo.app/{name}"), 1000).unwrap() != *b"old";
    assert_eq!(icons.map(replaced), [true; 5]);
    assert_eq!(others.map(replaced), [false; 5]);
}
