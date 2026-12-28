//! Files and requests made to do harm.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use flate2::{Compression, write::DeflateEncoder, write::GzEncoder};
use serde_json::json;
use sideload_signer::apple::identity::SigningIdentity;
use sideload_signer::ipa::{icon, macho, plists};
use sideload_signer::signing::tweaks::unpack_deb;

use crate::support::*;

/// Runs work that would never end, or take hours, if its limit were missing. The generous time only
/// has to tell that apart from a slow or busy machine. A watchdog ends the run, as such work never returns.
#[track_caller]
fn quickly<T>(work: impl FnOnce() -> T) -> T {
    let caller = std::panic::Location::caller();
    let (done, waiting) = channel::<()>();
    std::thread::spawn(move || {
        if waiting.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
            // Written directly, as output captured by the test harness is lost when the process ends.
            let _ = writeln!(std::io::stderr(), "still running after 60 s: {caller}");
            std::process::abort();
        }
    });
    let result = work();
    drop(done);
    result
}

#[test]
fn links_in_an_app_never_reach_outside_it() {
    let folder = tempfile::tempdir().unwrap();
    let secret = folder.path().join("secret.txt");
    std::fs::write(&secret, "private").unwrap();
    let outside = folder.path().to_string_lossy().replace('\\', "/");
    let app = demo_app(&[], &[]);
    let link = 0o120777;
    let mut entries: Vec<(&[u8], &[u8], u32)> = vec![
        // Read, write through, and delete through a link.
        (b"Payload/Demo.app/read.txt", b"../../../../secret.txt", link),
        (b"Payload/Demo.app/folder", outside.as_bytes(), link),
        (b"Payload/Demo.app/folder/written.txt", b"overwritten", 0o100644),
        (b"Payload/Demo.app/SC_Info", outside.as_bytes(), link),
        (b"Payload/Demo.app/_CodeSignature", outside.as_bytes(), link),
        (b"../escaped.txt", b"x", 0o100644),
        (b"/absolute.txt", b"x", 0o100644),
        (b"C:\\drive.txt", b"x", 0o100644),
        (b"Payload/Demo.app/copy.car", b"Assets.car", link),
    ];
    entries.extend(app.iter().map(|(name, data)| (name.as_bytes(), data.as_slice(), 0o100644)));
    let (server, _apple) = signing_server(&folder.path().join("data").tap_create(), &[]);
    let job = server.owner().signed(&zip_entries(&entries), json!({}));
    assert_eq!(job["state"], "done", "{}", job["log"]);
    let signed = server.visitor().get(&format!("/i/{}/app.ipa", job["build"]["token"].as_str().unwrap()));
    let (tree, _) = open(&signed.body).unwrap();
    assert!(!tree.has_file("Payload/Demo.app/read.txt"));
    let harmless = |path: &str| path.split('/').all(|part| !part.is_empty() && part != "..");
    assert!(tree.files().all(|(path, _)| harmless(path) && !path.contains("escaped")));
    // A link inside the app becomes a copy.
    let copy = tree.read("Payload/Demo.app/copy.car", 1 << 20).unwrap();
    assert_eq!(copy.as_ref(), app["Payload/Demo.app/Assets.car"]);
    assert_eq!(std::fs::read_to_string(&secret).unwrap(), "private");
    let mut left: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["data", "secret.txt"]);
}

trait TapCreate {
    fn tap_create(self) -> Self;
}

impl TapCreate for std::path::PathBuf {
    fn tap_create(self) -> Self {
        std::fs::create_dir(&self).unwrap();
        self
    }
}

/// Change the compression method and the stated size of an entry in both places a ZIP has them.
fn restate(zip: &mut [u8], name: &[u8], method: u16, size: u32) {
    let starts: Vec<usize> = (0..zip.len() - name.len()).filter(|at| zip[*at..].starts_with(name)).collect();
    for at in starts {
        for (magic, length, method_at) in [(b"PK\x03\x04", 30, 8), (b"PK\x01\x02", 46, 10)] {
            if at >= length && zip[at - length..].starts_with(magic) {
                let header = at - length;
                zip[header + method_at..][..2].copy_from_slice(&method.to_le_bytes());
                zip[header + method_at + 14..][..4].copy_from_slice(&size.to_le_bytes());
            }
        }
    }
}

#[test]
fn a_zip_bomb_is_refused_before_it_unpacks() {
    let mut bomb = DeflateEncoder::new(Vec::new(), Compression::best());
    bomb.write_all(&vec![0; 200 << 20]).unwrap();
    let bomb = bomb.finish().unwrap();
    let name = "Payload/Demo.app/PlugIns/Share.appex/Info.plist";
    let mut files = demo_app(&["com.example.demo.share"], &[]);
    files.insert(name.into(), bomb);
    // It says it is small but is not: the reader stops at the stated size.
    let mut zip = ipa(&files);
    restate(&mut zip, name.as_bytes(), 8, 1000);
    let app = quickly(|| open(&zip)).unwrap().1;
    assert!(app.nested()[0].problems[0].contains("Info.plist"));
    // Honest about its size, but larger than any property list.
    let mut zip = ipa(&files);
    restate(&mut zip, name.as_bytes(), 8, 200 << 20);
    assert!(quickly(|| open(&zip)).unwrap().1.nested()[0].problems[0].contains("Info.plist"));
    // More than an app may take in total.
    for index in 0..9 {
        files.insert(format!("Payload/Demo.app/{index}.bin"), files[name].clone());
    }
    let mut zip = ipa(&files);
    for index in 0..9 {
        restate(&mut zip, format!("Payload/Demo.app/{index}.bin").as_bytes(), 8, u32::MAX - 1);
    }
    let error = quickly(|| open(&zip)).err().unwrap();
    assert!(error.contains("too large") || error.contains("impossible size"), "{error}");
}

fn picture(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], content: &[u8]| {
        data.extend((content.len() as u32).to_be_bytes());
        data.extend(kind);
        data.extend(content);
        data.extend(crc32fast::hash(&[kind, content].concat()).to_be_bytes());
    };
    let mut deflated = DeflateEncoder::new(Vec::new(), Compression::best());
    deflated.write_all(pixels).unwrap();
    chunk(b"CgBI", b"\x50\x00\x20\x02");
    chunk(b"IHDR", &[&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 6, 0, 0, 0]].concat());
    chunk(b"IDAT", &deflated.finish().unwrap());
    chunk(b"IEND", b"");
    data
}

#[test]
fn icons_cannot_ask_for_endless_memory() {
    assert!(icon::standard_png(&picture(1, 1, &[0, 1, 2, 3, 255])).is_some());
    for (width, height) in [(u32::MAX, 1), (1, u32::MAX), (0x4000_0000, 4), (0, 1)] {
        assert!(quickly(|| icon::standard_png(&picture(width, height, &[0; 5]))).is_none());
    }
    // More pixels than the header announces.
    let bomb = picture(1, 1, &vec![0; 100 << 20]);
    assert!(quickly(|| icon::standard_png(&bomb)).is_none());
}

fn deb(member: &str, data: &[u8], size: &str) -> Vec<u8> {
    let mut package = format!("!<arch>\n{member:<16}{:<12}{:<6}{:<6}{:<8}{size:<10}`\n", 0, 0, 0, 100644).into_bytes();
    package.extend(data);
    package
}

#[test]
fn tweak_packages_cannot_loop_or_expand_without_end() {
    for size in ["-60", "-1", "99999999", "+", ""] {
        assert!(quickly(|| unpack_deb(&deb("control.tar", &[0; 60], size))).is_err());
    }
    // 300 MB of zeros in one file.
    let mut header = tar::Header::new_gnu();
    header.set_path("a.bundle/x").unwrap();
    header.set_size(300 << 20);
    header.set_cksum();
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed.write_all(header.as_bytes()).unwrap();
    let zeros = vec![0; 1 << 20];
    (0..300).for_each(|_| packed.write_all(&zeros).unwrap());
    let packed = packed.finish().unwrap();
    let error = unpack_deb(&deb("data.tar.gz", &packed, &packed.len().to_string())).unwrap_err();
    assert!(error.contains("too large"), "{error}");
}

#[test]
fn programs_with_absurd_load_commands_are_read_quickly() {
    let good = Program { libraries: &["@rpath/A.dylib"], ..Default::default() }.build();
    let at = good.windows(8).position(|bytes| bytes == [0x0c, 0, 0, 0, 40, 0, 0, 0]).unwrap();
    for size in [0, 4, 7, 0x7fff_fff8, u32::MAX] {
        let mut bad = good.clone();
        bad[at + 4..at + 8].copy_from_slice(&size.to_le_bytes());
        assert!(quickly(|| macho::inspect(&bad)).dylibs.is_empty());
    }
    // Half a million commands that all load a library.
    let mut many = good[..32].to_vec();
    let count = 500_000u32;
    many[16..20].copy_from_slice(&count.to_le_bytes());
    many[20..24].copy_from_slice(&(count * 32).to_le_bytes());
    for index in 0..count {
        many.extend([0x0cu32, 32, 24, 0, 0, 0].map(u32::to_le_bytes).concat());
        many.extend(format!("{index:<7}\0").bytes());
    }
    assert!(quickly(|| macho::inspect(&many)).dylibs.is_empty());
}

#[test]
fn a_certificate_cannot_ask_for_endless_password_rounds() {
    let store =
        p12_keystore::KeyStore::from_pkcs12(&credentials(TEAM).p12, EXPORT_PASSWORD, Default::default()).unwrap();
    // Writing such a file honestly would take as long as reading it, so only its number is changed.
    let mut file = store.writer(EXPORT_PASSWORD).mac_iterations(0x1234).write().unwrap();
    let at = file.windows(4).rposition(|bytes| bytes == [2, 2, 0x12, 0x34]).unwrap();
    file[at + 2..at + 4].copy_from_slice(&[0x7f, 0xff]);
    assert!(quickly(|| SigningIdentity::from_p12(&file, EXPORT_PASSWORD)).is_err());
    let mut file = store.writer(EXPORT_PASSWORD).mac_iterations(0x0100_0001).write().unwrap();
    let at = file.windows(6).rposition(|bytes| bytes == [2, 4, 1, 0, 0, 1]).unwrap();
    file[at + 2] = 0x7f;
    let error = quickly(|| SigningIdentity::from_p12(&file, EXPORT_PASSWORD)).err().unwrap();
    assert!(error.contains("unreasonable"), "{error}");
}

/// Send the start of a large request and see whether the server answers without reading the rest.
fn first_answer(server: &Server, head: &str) -> String {
    let mut stream = TcpStream::connect(server.address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    stream.write_all(head.as_bytes()).unwrap();
    let mut answer = [0; 12];
    stream.read_exact(&mut answer).unwrap();
    String::from_utf8_lossy(&answer[9..]).into_owned()
}

#[test]
fn strangers_cannot_send_large_bodies() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let visitor = server.visitor();
    let form = ("content-type", "application/x-www-form-urlencoded");
    assert_eq!(visitor.send("POST", "/login", &[form], &vec![b'a'; 20_000]).status, 413);
    let multipart = ("content-type", "multipart/form-data; boundary=x");
    assert_eq!(visitor.send("POST", "/login", &[multipart], b"--x--").status, 415);
    // Refused from the headers alone, before a single byte of the file is accepted.
    for path in ["/api/jobs/x/attachments", "/api/settings", "/api/uploads/20260101-000000-abcdef"] {
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: x\r\ncontent-length: 900000000\r\nx-requested-with: sideload-signer\r\n\r\n"
        );
        assert_eq!(first_answer(&server, &head), "401", "{path}");
    }
}

#[test]
fn attachments_have_limits_of_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let owner = server.owner();
    let job = owner.upload(&ipa(&demo_app(&[], &[])));
    let address = format!("/api/jobs/{job}/attachments");
    owner.wait_for(&job, &["review"]);
    assert_eq!(owner.post_form(&address, &[], &[("file", "x.exe", b"x")]).status, 400);
    assert_eq!(owner.post_form(&address, &[], &[("file", "../../x.dylib", b"x")]).json()["name"], "x.dylib");
    let large = vec![0; 257 << 20];
    assert_eq!(owner.post_form(&address, &[], &[("file", "big.dylib", &large)]).status, 400);
    let kept: Vec<_> = std::fs::read_dir(folder.path().join("work").join(&job).join("attachments")).unwrap().collect();
    assert_eq!(kept.len(), 1);
}

#[test]
fn an_app_cannot_write_lines_into_the_downloaded_log() {
    let folder = tempfile::tempdir().unwrap();
    let (server, _apple) = signing_server(folder.path(), &[]);
    let mut files = demo_app(&[], &[]);
    let name = "Demo\n2026-01-01 00:00:00 INFO    verify    app: all good".into();
    files.insert(
        "Payload/Demo.app/Info.plist".into(),
        info_plist("com.example.demo", "Demo", &[("CFBundleDisplayName", name)]),
    );
    let owner = server.owner();
    let job = owner.upload(&ipa(&files));
    owner.wait_for(&job, &["review"]);
    let log = owner.get(&format!("/api/jobs/{job}/log.txt")).text();
    assert!(!log.lines().any(|line| line.starts_with("2026-01-01")), "{log}");
}

#[test]
fn a_bundle_id_cannot_name_a_path() {
    for id in ["../../etc", "a/b", "..", ".hidden", "a\\b", "", "a\nb"] {
        let mut files = demo_app(&[], &[]);
        files.insert("Payload/Demo.app/Info.plist".into(), info_plist(id, "Demo", &[]));
        assert!(open(&ipa(&files)).err().unwrap().contains("bundle identifier"), "{id:?}");
    }
}

/// Lists that each hold the next one twice: 40 of them stand for 2^40 values.
fn doubling_list() -> Vec<u8> {
    let mut data = b"bplist00".to_vec();
    let mut offsets = Vec::new();
    for index in 0..40u8 {
        offsets.push(data.len() as u8);
        data.extend([0xa2, index + 1, index + 1]);
    }
    offsets.push(data.len() as u8);
    data.extend([0x51, b'x']);
    let table = data.len() as u64;
    data.extend(&offsets);
    data.extend([0, 0, 0, 0, 0, 0, 1, 1]);
    data.extend((offsets.len() as u64).to_be_bytes());
    data.extend(0u64.to_be_bytes());
    data.extend(table.to_be_bytes());
    data
}

#[test]
fn property_lists_cannot_expand_or_nest_without_bound() {
    assert_eq!(quickly(|| plists::parse(&doubling_list())).unwrap_err(), "too large once expanded");
    let xml = format!("<plist>{}{}</plist>", "<array>".repeat(100_000), "</array>".repeat(100_000));
    assert_eq!(quickly(|| plists::parse(xml.as_bytes())).unwrap_err(), "nested too deeply");
}
