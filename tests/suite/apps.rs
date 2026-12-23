//! Reading apps, changing them before signing, and adding tweaks.

use plist::Value;
use serde_json::json;
use sideload_signer::ipa::model::BundleKind;
use sideload_signer::ipa::{icon, inspect, macho, plists, tree::Tree};
use sideload_signer::signing::fixes;
use sideload_signer::signing::options::SigningOptions;
use sideload_signer::signing::prepare::{PrepareReport, prepare};
use sideload_signer::signing::tweaks::{SUBSTRATE_RPATH, TweakFile, prepare_tweaks};

use crate::support::*;

const APP: &str = "Payload/Demo.app";

fn with_watch_and_clip() -> Files {
    let mut files = demo_app(&["com.example.demo.share"], &[]);
    for (path, id) in [("Watch/W.app", "com.example.demo.watch"), ("AppClips/C.app", "com.example.demo.clip")] {
        files.insert(format!("{APP}/{path}/Info.plist"), info_plist(id, "X", &[]));
        files.insert(format!("{APP}/{path}/X"), program(&[]));
    }
    files
}

#[test]
fn an_app_and_its_parts_are_recognised() {
    let mut files = with_watch_and_clip();
    files.insert(format!("{APP}/Frameworks/X.framework/Helper.app/Info.plist"), info_plist("x.helper", "H", &[]));
    files.insert("__MACOSX/Payload/._Demo.app".into(), b"junk".to_vec());
    let (tree, app) = open(&ipa(&files)).unwrap();
    assert_eq!((app.bundle_id.as_str(), app.version.as_str(), app.build.as_str()), ("com.example.demo", "1.2.3", "45"));
    let kinds: Vec<_> = app.bundles.iter().map(|bundle| (bundle.relpath.as_str(), bundle.kind)).collect();
    assert_eq!(kinds[0], ("", BundleKind::App));
    for part in [
        ("PlugIns/Share.appex", BundleKind::Extension),
        ("Watch/W.app", BundleKind::WatchApp),
        ("AppClips/C.app", BundleKind::AppClip),
    ] {
        assert!(kinds.contains(&part), "{kinds:?}");
    }
    assert_eq!(kinds.len(), 4);
    assert!(!tree.files().any(|(path, _)| path.contains("MACOSX")));
}

#[test]
fn odd_archives_are_accepted() {
    // No Payload folder, and a name in UTF-8 without saying so.
    let mut files: Files = demo_app(&[], &[])
        .into_iter()
        .map(|(name, data)| (name.trim_start_matches("Payload/").to_owned(), data))
        .collect();
    files.insert("Demo.app/de.lproj/Grüße.txt".into(), b"x".to_vec());
    let (tree, app) = open(&ipa(&files)).unwrap();
    assert_eq!(app.folder, APP);
    assert!(tree.has_file(&format!("{APP}/de.lproj/Grüße.txt")));
}

#[test]
fn unusable_archives_say_why() {
    assert!(open(b"not a zip").is_err());
    assert!(
        open(&ipa(&Files::from([("Payload/readme.txt".into(), b"hi".to_vec())])))
            .err()
            .unwrap()
            .contains("No app found")
    );
    let mut files = demo_app(&[], &[]);
    files.remove(&format!("{APP}/Demo"));
    assert!(open(&ipa(&files)).err().unwrap().contains("executable is missing"));
}

#[test]
fn programs_tell_libraries_entitlements_and_protection() {
    let entitlements = dictionary(&[("aps-environment", "production".into())]);
    let libraries = ["@rpath/zxPluginsInject.dylib", "/usr/lib/libz.dylib"];
    let mut data =
        Program { entitlements: Some(entitlements), libraries: &libraries, encrypted: true, code: 0 }.build();
    // Apps often carry their original entitlements as data; only the signature counts.
    data.extend(b"<plist><dict><key>aps-environment</key><string>development</string></dict></plist>");
    let program = macho::inspect(&data);
    assert_eq!(program.dylibs, libraries);
    assert!(program.encrypted);
    assert_eq!(program.entitlements().unwrap()["aps-environment"].as_string(), Some("production"));
    assert!(macho::inspect(&Program::default().build()).entitlements().is_none());
    assert!(!macho::inspect(b"hello world, not a program").is_64_bit);

    let mut files = demo_app(&[], &[]);
    files.insert(format!("{APP}/Demo"), Program { libraries: &libraries, ..Default::default() }.build());
    let app = open(&ipa(&files)).unwrap().1;
    assert!(app.redirects_app_groups);
    assert_eq!(app.injected_dylibs, libraries[..1]);
}

fn prepared(files: &Files, options: serde_json::Value) -> (Tree, sideload_signer::ipa::model::AppInfo, PrepareReport) {
    let (mut tree, mut app) = open(&ipa(files)).unwrap();
    let options = SigningOptions::from_json(options.as_object().unwrap()).unwrap();
    let report = prepare(&mut tree, &mut app, &options, TEAM).unwrap();
    (tree, app, report)
}

fn info(tree: &Tree, relpath: &str) -> plist::Dictionary {
    inspect::read_info(tree, format!("{APP}/{relpath}").trim_end_matches('/')).unwrap()
}

#[test]
fn by_default_only_what_cannot_work_is_removed() {
    let mut files = with_watch_and_clip();
    files.insert(format!("{APP}/SC_Info/Demo.sinf"), b"fairplay".to_vec());
    let (tree, app, report) = prepared(&files, json!({}));
    assert_eq!(report.removed, ["AppClips/C.app", "Watch/W.app"]);
    assert_eq!(app.bundles.len(), 2);
    assert_eq!(info(&tree, "")["CFBundleIdentifier"].as_string(), Some("com.example.demo"));
    assert!(!tree.has_folder(&format!("{APP}/SC_Info")) && !tree.has_folder(&format!("{APP}/Watch/W.app")));
}

#[test]
fn bundle_ids_of_the_parts_follow_the_app() {
    let id = |tree: &Tree, relpath: &str| info(tree, relpath)["CFBundleIdentifier"].as_string().unwrap().to_owned();
    let share = "PlugIns/Share.appex";
    let files = demo_app(&["com.example.demo.share"], &[]);
    let (tree, _, report) = prepared(&files, json!({"bundle_id": "dev.me.demo"}));
    assert_eq!((id(&tree, ""), id(&tree, share)), ("dev.me.demo".into(), "dev.me.demo.share".into()));
    assert!(report.warnings[0].contains("push"));
    let (tree, ..) = prepared(&files, json!({"bundle_id_mode": "app_id"}));
    assert_eq!(id(&tree, share), "com.example.demo.TEAMID1234.share");
    // iOS refuses extensions whose ID does not start with the app's.
    let (tree, ..) = prepared(&demo_app(&["org.other.share"], &[]), json!({}));
    assert_eq!(id(&tree, share), "com.example.demo.share");
}

#[test]
fn chosen_and_broken_extensions_are_removed() {
    let mut files = demo_app(&["com.example.demo.share", "com.example.demo.widget"], &[]);
    files.remove(&format!("{APP}/PlugIns/Widget.appex/Widget"));
    let (_, app, report) = prepared(&files, json!({"remove_extensions": ["PlugIns/Share.appex"]}));
    assert_eq!(app.nested().len(), 0);
    assert_eq!(report.removed.len(), 2);
    assert!(report.warnings.len() == 1 && report.warnings[0].contains("broken"));
}

#[test]
fn name_version_and_switches_are_written() {
    let mut files = demo_app(&[], &[]);
    files.insert(
        format!("{APP}/en.lproj/InfoPlist.strings"),
        b"\"CFBundleDisplayName\" = \"Old\";\n\"Other\" = \"x\";\n".to_vec(),
    );
    let options =
        json!({"display_name": "My \"App\"", "version": "9.9", "minimum_os": "16.0", "enable_file_sharing": true});
    let (tree, ..) = prepared(&files, options);
    let info = info(&tree, "");
    let text = |key: &str| info[key].as_string().unwrap();
    assert_eq!(
        (text("CFBundleDisplayName"), text("CFBundleShortVersionString"), text("MinimumOSVersion")),
        ("My \"App\"", "9.9", "16.0")
    );
    assert_eq!(info["UIFileSharingEnabled"], Value::Boolean(true));
    let strings = tree.read(&format!("{APP}/en.lproj/InfoPlist.strings"), 1000).unwrap();
    assert_eq!(
        std::str::from_utf8(&strings).unwrap(),
        "\"CFBundleDisplayName\" = \"My \\\"App\\\"\";\n\"Other\" = \"x\";\n"
    );
}

#[test]
fn options_are_checked() {
    let read = |options: serde_json::Value| SigningOptions::from_json(options.as_object().unwrap());
    for wrong in [
        json!({"bundle_id": "has space"}),
        json!({"nope": 1}),
        json!({"inject": ["../x.dylib"]}),
        json!({"inject": ["x.exe"]}),
        json!({"icon": "x.gif"}),
        json!({"zip_level": 12}),
        json!({"version": "1.2.x"}),
        json!({"display_name": "a\nb"}),
        json!({"remove_watch_apps": "yes"}),
        json!({"bundle_id_mode": "other"}),
        json!({"bundle_id_mode": "app_id", "bundle_id": "com.x"}),
    ] {
        assert!(read(wrong.clone()).is_err(), "{wrong}");
    }
    let options =
        read(json!({"version": "2.0", "remove_watch_apps": false, "inject": ["a.dylib"], "icon": "i.png"})).unwrap();
    let kept = options.without_attachments();
    assert_eq!(kept.summary(), ["Version: 2.0", "Remove watch apps: off"]);
}

/// Four pixels in the iPhone-only form: blue first, "Sub" filter, no header on the compressed data.
fn iphone_picture(pixels: [[u8; 4]; 4]) -> Vec<u8> {
    use std::io::Write;
    let mut rows = Vec::new();
    for row in pixels.chunks(2) {
        let line: Vec<u8> = row.iter().flat_map(|[r, g, b, a]| [*b, *g, *r, *a]).collect();
        rows.push(1);
        rows.extend((0..8).map(|at| line[at].wrapping_sub(if at >= 4 { line[at - 4] } else { 0 })));
    }
    let mut packed = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    packed.write_all(&rows).unwrap();
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    let header = [&2u32.to_be_bytes()[..], &2u32.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    for (kind, content) in [
        (b"CgBI", vec![0x50, 0, 0x20, 2]),
        (b"IHDR", header),
        (b"IDAT", packed.finish().unwrap()),
        (b"IEND", Vec::new()),
    ] {
        data.extend((content.len() as u32).to_be_bytes());
        data.extend(kind);
        data.extend(&content);
        data.extend(crc32fast::hash(&[&kind[..], &content].concat()).to_be_bytes());
    }
    data
}

#[test]
fn the_largest_icon_becomes_a_normal_picture() {
    use std::io::Read;
    let pixels = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [10, 20, 30, 255]];
    let primary = dictionary(&[("CFBundleIconFiles", strings(&["AppIcon60x60"]))]);
    let icons = dictionary(&[("CFBundlePrimaryIcon", primary.into())]);
    let mut files = demo_app(&[], &[]);
    files.insert(format!("{APP}/Info.plist"), info_plist("com.x", "Demo", &[("CFBundleIcons", icons.into())]));
    files.insert(format!("{APP}/AppIcon60x60@2x.png"), iphone_picture(pixels));
    files.insert(format!("{APP}/AppIcon60x60.png"), b"\x89PNG\r\n\x1a\nbroken".to_vec());
    let (tree, app) = open(&ipa(&files)).unwrap();
    let picture = icon::find(&tree, &app.folder, &info(&tree, "")).unwrap().unwrap();
    let at = picture.windows(4).position(|kind| kind == b"IDAT").unwrap();
    let mut rows = Vec::new();
    flate2::read::ZlibDecoder::new(&picture[at + 4..]).read_to_end(&mut rows).unwrap();
    let found: Vec<&[u8]> = rows.chunks(9).flat_map(|row| row[1..].chunks(4)).collect();
    assert_eq!(found, pixels);
    let (tree, app) = open(&ipa(&demo_app(&[], &[]))).unwrap();
    assert!(icon::find(&tree, &app.folder, &info(&tree, "")).unwrap().is_none());
}

const SUBSTRATE: &str = "/Library/Frameworks/CydiaSubstrate.framework/CydiaSubstrate";

fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        archive.append_data(&mut header, name, *data).unwrap();
    }
    let data = archive.into_inner().unwrap().finish().unwrap();
    let mut package = b"!<arch>\n".to_vec();
    for (name, content) in
        [("debian-binary/", b"2.0\n".as_slice()), ("control.tar.gz/", b"abc"), ("data.tar.gz/", &data)]
    {
        package.extend(format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, content.len()).bytes());
        package.extend(content);
        package.extend(vec![b'\n'; content.len() % 2]);
    }
    package
}

#[test]
fn a_tweak_package_is_unpacked_and_pointed_to_the_apps_substrate() {
    let library = Program { libraries: &[SUBSTRATE, "/usr/lib/libz.dylib"], ..Default::default() }.build();
    let deb = package(&[
        ("Library/MobileSubstrate/DynamicLibraries/Tweak.dylib", &library),
        ("Library/MobileSubstrate/DynamicLibraries/Tweak.plist", b"{}"),
        ("Library/Application Support/Tweak.bundle/res.txt", b"x"),
    ]);
    let mut files = demo_app(&[], &[]);
    files.insert(format!("{APP}/Frameworks/CydiaSubstrate.framework/CydiaSubstrate"), library.clone());
    let (mut tree, _) = open(&ipa(&files)).unwrap();
    let result = prepare_tweaks(vec![TweakFile { name: "tweak.deb".into(), data: deb }], &mut tree, APP).unwrap();
    assert_eq!((result.dylibs.len(), result.dylibs[0].0.as_str()), (1, "Tweak.dylib"));
    assert_eq!(macho::inspect(&result.dylibs[0].1).dylibs, [SUBSTRATE_RPATH, "/usr/lib/libz.dylib"]);
    assert_eq!(result.dylibs[0].1.len(), library.len());
    assert!(tree.has_file(&format!("{APP}/Tweak.bundle/res.txt")));
    assert!(result.notes.iter().any(|note| note.contains("Cydia Substrate")));
    assert!(result.warnings.is_empty());

    let (mut tree, _) = open(&ipa(&demo_app(&[], &[]))).unwrap();
    let result = prepare_tweaks(vec![TweakFile { name: "T.dylib".into(), data: library }], &mut tree, APP).unwrap();
    assert!(result.warnings[0].contains("Cydia Substrate"));
}

#[test]
fn instructions_name_the_right_things() {
    let fix = fixes::group_not_shared(
        "Spotify",
        "PlugIns/WidgetExtension.appex",
        "com.s.T.widget",
        "RES1",
        "group.w",
        "group.n",
    );
    assert_eq!(fix["title"], "Let WidgetExtension see Spotify's data");
    assert!(fix["link"].as_str().unwrap().contains("RES1"));
    assert!(fix["steps"].to_string().contains("group.n"));
    assert!(fix["alternative"].as_str().unwrap().contains("turn off WidgetExtension"));
    assert_eq!(fixes::group_missing("App", "", "com.a.T", "R", "group.a")["alternative"], "");
}

#[test]
fn info_files_keep_their_form() {
    let info = dictionary(&[("A", "b".into())]);
    let mut binary = Vec::new();
    Value::from(info.clone()).to_writer_binary(&mut binary).unwrap();
    assert!(plists::is_binary(&plists::write_like(&binary, &info)));
    assert!(!plists::is_binary(&plists::write_like(&plists::to_xml(&info.clone().into()), &info)));
}
