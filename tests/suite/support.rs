//! Test data made on the spot (programs, IPAs, certificates), a stand-in for Apple's server, and a
//! running instance to talk to.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use plist::{Dictionary, Value as Plist};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, PKCS_ECDSA_P256_SHA256, SerialNumber};
use serde_json::{Value, json};
use sideload_signer::archive::Archive;
use sideload_signer::config::Settings;
use sideload_signer::ipa::model::AppInfo;
use sideload_signer::ipa::tree::Tree;
use sideload_signer::ipa::{inspect, plists};
use sideload_signer::services::Services;
use sideload_signer::web;

pub const TEAM: &str = "TEAMID1234";
pub const EXPORT_PASSWORD: &str = "export secret";
pub const LOGIN: &str = "correct-horse";

// Files as they come from strangers

pub fn dictionary(entries: &[(&str, Plist)]) -> Dictionary {
    entries.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

pub fn strings(items: &[&str]) -> Plist {
    Plist::Array(items.iter().map(|item| Plist::String((*item).into())).collect())
}

pub fn info_plist(bundle_id: &str, executable: &str, more: &[(&str, Plist)]) -> Vec<u8> {
    let mut info = dictionary(&[
        ("CFBundleIdentifier", bundle_id.into()),
        ("CFBundleExecutable", executable.into()),
        ("CFBundleShortVersionString", "1.2.3".into()),
        ("CFBundleVersion", "45".into()),
    ]);
    info.extend(more.iter().map(|(key, value)| ((*key).to_owned(), value.clone())));
    plists::to_xml(&info.into())
}

/// A small arm64 program laid out like a real one: a text segment with the load commands and some
/// code, then the link data, which ends with the signature if there are entitlements.
#[derive(Default)]
pub struct Program<'a> {
    pub entitlements: Option<Dictionary>,
    pub libraries: &'a [&'a str],
    pub encrypted: bool,
    pub code: usize,
}

impl Program<'_> {
    pub fn build(&self) -> Vec<u8> {
        const TEXT: usize = 0x8000;
        let segment = |name: &str, offset: usize, size: usize| {
            let mut command = [0x19u32, 72].map(u32::to_le_bytes).concat();
            command.extend(format!("{name:\0<16}").bytes());
            for number in
                [0x1_0000_0000 + offset as u64, size.next_multiple_of(0x4000) as u64, offset as u64, size as u64]
            {
                command.extend(number.to_le_bytes());
            }
            command.extend([5u32, 5, 0, 0].map(u32::to_le_bytes).concat());
            command
        };
        let text = TEXT + self.code.next_multiple_of(0x4000);
        let signature = self.entitlements.as_ref().map(|entitlements| {
            let xml = plists::to_xml(&entitlements.clone().into());
            let mut blob = [0xfade_7171u32, 8 + xml.len() as u32].map(u32::to_be_bytes).concat();
            blob.extend(xml);
            let mut signature = [0xfade_0cc0u32, 20 + blob.len() as u32, 1, 5, 20].map(u32::to_be_bytes).concat();
            signature.extend(blob);
            signature.resize(signature.len().next_multiple_of(16), 0);
            signature
        });
        let link_data = 256;
        let mut commands = vec![
            segment("__TEXT", 0, text),
            segment("__LINKEDIT", text, link_data + signature.as_ref().map_or(0, Vec::len)),
        ];
        for name in self.libraries {
            let size = (24 + name.len() + 1).next_multiple_of(8);
            let mut command = [0x0cu32, size as u32, 24, 0, 0, 0].map(u32::to_le_bytes).concat();
            command.extend(name.bytes());
            command.resize(size, 0);
            commands.push(command);
        }
        commands.push([0x2cu32, 24, 0, 0, self.encrypted as u32, 0].map(u32::to_le_bytes).concat());
        if let Some(signature) = &signature {
            let place = [0x1du32, 16, (text + link_data) as u32, signature.len() as u32];
            commands.push(place.map(u32::to_le_bytes).concat());
        }
        let all = commands.concat();
        let header = [0xfeed_facfu32, 0x0100_000c, 0, 2, commands.len() as u32, all.len() as u32, 0, 0];
        let mut data = header.map(u32::to_le_bytes).concat();
        data.extend(all);
        data.resize(TEXT, 0);
        let mut state = 1u32;
        while data.len() < text {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            data.push((state >> 28) as u8);
        }
        data.resize(text + link_data, 0x11);
        data.extend(signature.unwrap_or_default());
        data
    }
}

pub fn program(entitlements: &[(&str, Plist)]) -> Vec<u8> {
    Program { entitlements: Some(dictionary(entitlements)), code: 40_000, ..Default::default() }.build()
}

pub type Files = BTreeMap<String, Vec<u8>>;

/// An app `com.example.demo` with extensions under PlugIns/.
pub fn demo_app(extensions: &[&str], groups: &[&str]) -> Files {
    let app = "Payload/Demo.app/";
    let entitlements = |id: &str| {
        let mut list = vec![("application-identifier", format!("OLDTEAM.{id}").into())];
        if !groups.is_empty() {
            list.push(("com.apple.security.application-groups", strings(groups)));
        }
        program(&list)
    };
    let id = "com.example.demo";
    let more = [("CFBundleDisplayName", "Demo".into()), ("MinimumOSVersion", "15.0".into())];
    let mut files = Files::from([
        (format!("{app}Info.plist"), info_plist(id, "Demo", &more)),
        (format!("{app}Demo"), entitlements(id)),
        (format!("{app}Assets.car"), b"pictures ".repeat(5000)),
    ]);
    for extension in extensions {
        let last = extension.rsplit('.').next().unwrap();
        let name = last[..1].to_uppercase() + &last[1..];
        let folder = format!("{app}PlugIns/{name}.appex/");
        let point = dictionary(&[("NSExtensionPointIdentifier", "com.apple.share-services".into())]);
        files.insert(format!("{folder}Info.plist"), info_plist(extension, &name, &[("NSExtension", point.into())]));
        files.insert(format!("{folder}{name}"), entitlements(extension));
    }
    files
}

/// A ZIP written by hand and without compression, so hostile entries are possible too.
pub fn zip_entries(entries: &[(&[u8], &[u8], u32)]) -> Vec<u8> {
    let (mut output, mut directory) = (Vec::new(), Vec::new());
    for (name, data, mode) in entries {
        let start = output.len() as u32;
        let crc = crc32fast::hash(data);
        let mut common = Vec::new();
        for number in [20u16, 0, 0, 0, 0x5a21] {
            common.extend(number.to_le_bytes());
        }
        for number in [crc, data.len() as u32, data.len() as u32] {
            common.extend(number.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        output.extend(b"PK\x03\x04");
        output.extend(&common);
        output.extend(*name);
        output.extend(*data);
        directory.extend(b"PK\x01\x02\x14\x03");
        directory.extend(&common);
        directory.extend([0; 6]);
        directory.extend((mode << 16).to_le_bytes());
        directory.extend(start.to_le_bytes());
        directory.extend(*name);
    }
    let (start, size, count) = (output.len() as u32, directory.len() as u32, entries.len() as u16);
    output.extend(directory);
    output.extend(b"PK\x05\x06\0\0\0\0");
    output.extend([count, count].map(u16::to_le_bytes).concat());
    output.extend([size, start].map(u32::to_le_bytes).concat());
    output.extend([0, 0]);
    output
}

pub fn ipa(files: &Files) -> Vec<u8> {
    let entries: Vec<_> = files.iter().map(|(name, data)| (name.as_bytes(), data.as_slice(), 0o100644)).collect();
    zip_entries(&entries)
}

/// The app in an IPA that was never on disk under its final name.
pub fn open(ipa: &[u8]) -> Result<(Tree, AppInfo), String> {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), ipa).unwrap();
    let readable = |error: std::io::Error| error.to_string();
    let mut tree = Tree::new(Archive::open(file.path()).map_err(readable)?).map_err(readable)?;
    let app = inspect::inspect(&mut tree, &mut Vec::new())?;
    Ok((tree, app))
}

pub fn profile(name: &str, app_id: &str, groups: &[String], expires: &str) -> Vec<u8> {
    let groups = Plist::Array(groups.iter().cloned().map(Plist::String).collect());
    let entitlements = dictionary(&[
        ("application-identifier", format!("{TEAM}.{app_id}").into()),
        ("com.apple.developer.team-identifier", TEAM.into()),
        ("aps-environment", "production".into()),
        ("get-task-allow", false.into()),
        ("com.apple.security.application-groups", groups),
    ]);
    let info = dictionary(&[
        ("Name", name.into()),
        ("TeamIdentifier", strings(&[TEAM])),
        ("ExpirationDate", Plist::Date(plist::Date::from_xml_format(expires).unwrap())),
        ("Entitlements", entitlements.into()),
    ]);
    // A real one is wrapped in Apple's signature; the content is found the same way.
    [b"\x30\x82\x10\x00\x06\x09".to_vec(), plists::to_xml(&info.into()), b"\xa0\x82\x05\x00".to_vec()].concat()
}

pub struct Credentials {
    pub p12: Vec<u8>,
    pub p8: Vec<u8>,
    pub serial: u64,
}

/// A certificate issued by a made-up authority, and a key for Apple's API.
pub fn credentials(team: &str) -> Credentials {
    let serial = 0xab_u64 + team.len() as u64;
    let named = |unit: &str, name: &str| {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name.push(DnType::CommonName, name);
        params.distinguished_name.push(DnType::OrganizationalUnitName, unit);
        params
    };
    let authority_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut authority = named("Test", "Test Authority");
    authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let authority_certificate = authority.self_signed(&authority_key).unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let mut ours = named(team, &format!("Apple Distribution: Test ({team})"));
    ours.serial_number = Some(SerialNumber::from(serial));
    let certificate = ours.signed_by(&key, &Issuer::new(authority, authority_key)).unwrap();

    let chain = [certificate.der().as_ref(), authority_certificate.der().as_ref()]
        .map(|der| p12_keystore::Certificate::from_der(der).unwrap());
    let mut store = p12_keystore::KeyStore::new();
    let entry = p12_keystore::PrivateKeyChain::new(
        "id",
        p12_keystore::PrivateKey::from_der(&key.serialize_der()).unwrap(),
        chain,
    );
    store.add_entry("test", p12_keystore::KeyStoreEntry::PrivateKeyChain(entry));
    let p12 = store.writer(EXPORT_PASSWORD).write().unwrap();
    Credentials {
        p12,
        p8: KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap().serialize_pem().into_bytes(),
        serial,
    }
}

/// What Apple does with a certificate request: check it and issue a certificate that names the team.
fn answer_request(pem: &str) -> Vec<u8> {
    let mut request = rcgen::CertificateSigningRequestParams::from_pem(pem).unwrap();
    let name = &mut request.params.distinguished_name;
    name.push(DnType::CommonName, format!("Apple Distribution: Made ({TEAM})"));
    name.push(DnType::OrganizationalUnitName, TEAM);
    request.params.serial_number = Some(SerialNumber::from(0xc5_u64));
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let authority = CertificateParams::new(Vec::<String>::new()).unwrap();
    request.signed_by(&Issuer::new(authority, key)).unwrap().der().to_vec()
}

// Apple

#[derive(Default)]
pub struct Account {
    pub serial: String,
    pub devices: Vec<(String, String)>,
    /// Record id to identifier.
    pub app_ids: BTreeMap<String, String>,
    pub capabilities: BTreeMap<String, BTreeSet<String>>,
    /// App groups by identifier; Apple's API cannot change these.
    pub groups: BTreeMap<String, Vec<String>>,
    pub profiles: Vec<Profile>,
    /// `POST /v1/profiles` and so on, in order.
    pub requests: Vec<String>,
    /// Answers given instead of the usual ones: how a request starts, status and body.
    pub refuse: Vec<(String, u16, Value)>,
    /// Runs once while a request that starts like this waits for its answer.
    pub meanwhile: Option<(String, Box<dyn FnOnce() + Send>)>,
    /// Until when new profiles are valid.
    pub expires: String,
    /// Apple makes the next certificate, but its answer comes without it.
    pub lose_certificate: bool,
    certificate: String,
    created: usize,
}

#[derive(Clone)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub app_id: String,
    pub kind: String,
    pub state: String,
    pub expires: String,
    pub certificates: Vec<String>,
    pub devices: Vec<String>,
}

pub struct Apple {
    pub root: String,
    pub account: Arc<Mutex<Account>>,
}

impl Apple {
    pub fn start(serial: u64) -> Apple {
        let account = Arc::new(Mutex::new(Account {
            serial: format!("00{serial:X}"),
            devices: vec![("PHONE".into(), "Nico's iPhone".into()), ("TABLET".into(), "iPad mini".into())],
            expires: "2095-12-19T10:00:00Z".into(),
            ..Account::default()
        }));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let shared = account.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let account = shared.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let request = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
                    let mut length = 0;
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                            break;
                        }
                        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0; length];
                    let _ = reader.read_exact(&mut body);
                    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let (status, answer) = account.lock().unwrap().answer(&request, &body);
                    let text = if answer.is_null() { String::new() } else { answer.to_string() };
                    let mut stream = stream;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} x\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                        text.len()
                    );
                });
            }
        });
        Apple { root, account }
    }
}

impl Account {
    fn answer(&mut self, request: &str, body: &Value) -> (u16, Value) {
        self.requests.push(request.to_owned());
        if let Some((_, action)) = self.meanwhile.take_if(|(start, _)| request.starts_with(&**start)) {
            action();
        }
        if let Some(index) = self.refuse.iter().position(|(start, ..)| request.starts_with(start)) {
            let (_, status, body) = self.refuse.remove(index);
            return (status, body);
        }
        let list = |items: Vec<Value>| (200, json!({"data": items, "links": {}}));
        let (method, address) = request.split_once(' ').unwrap();
        let (path, query) = address.split_once('?').unwrap_or((address, ""));
        let parts: Vec<&str> = path.trim_start_matches("/v1/").split('/').collect();
        let profile = |id: &str| self.profiles.iter().find(|profile| profile.id == id).cloned();
        let ids = |ids: &[String]| ids.iter().map(|id| json!({"id": id})).collect();
        match (method, parts.as_slice()) {
            ("GET", ["certificates"]) => {
                let attributes = json!({"serialNumber": self.serial, "certificateContent": self.certificate});
                list(vec![json!({"id": "CERT", "attributes": attributes})])
            }
            ("POST", ["certificates"]) => {
                let attributes = &body["data"]["attributes"];
                assert_eq!(attributes["certificateType"], "DISTRIBUTION");
                let certificate = answer_request(attributes["csrContent"].as_str().unwrap());
                self.serial = "C5".into();
                self.certificate = base64::engine::general_purpose::STANDARD.encode(certificate);
                if std::mem::take(&mut self.lose_certificate) {
                    return (201, json!({"data": {"id": "CERT"}}));
                }
                (201, json!({"data": {"id": "CERT", "attributes": {"certificateContent": self.certificate}}}))
            }
            ("POST", ["devices"]) => {
                let attributes = &body["data"]["attributes"];
                let text = |name: &str| attributes[name].as_str().unwrap().to_owned();
                self.devices.push((text("udid"), text("name")));
                (201, json!({"data": {"id": text("udid")}}))
            }
            ("GET", ["devices"]) => list(
                self.devices
                    .iter()
                    .map(|(id, name)| json!({"id": id, "attributes": {"name": name, "platform": "IOS"}}))
                    .collect(),
            ),
            ("GET", ["bundleIds"]) => list(
                self.app_ids
                    .iter()
                    .filter(|(_, identifier)| query.contains(&format!("={identifier}&")))
                    .map(|(id, identifier)| json!({"id": id, "attributes": {"identifier": identifier}}))
                    .collect(),
            ),
            ("POST", ["bundleIds"]) => {
                self.created += 1;
                let id = format!("APP{}", self.created);
                let identifier = body["data"]["attributes"]["identifier"].as_str().unwrap().to_owned();
                self.app_ids.insert(id.clone(), identifier);
                (201, json!({"data": {"id": id}}))
            }
            ("GET", ["bundleIds", id, "bundleIdCapabilities"]) => {
                let known = self.capabilities.get(*id).cloned().unwrap_or_default();
                list(known.iter().map(|name| json!({"id": name, "attributes": {"capabilityType": name}})).collect())
            }
            ("POST", ["bundleIdCapabilities"]) => {
                let id = body["data"]["relationships"]["bundleId"]["data"]["id"].as_str().unwrap().to_owned();
                let name = body["data"]["attributes"]["capabilityType"].as_str().unwrap().to_owned();
                self.capabilities.entry(id).or_default().insert(name);
                (201, json!({"data": {"id": "CAP"}}))
            }
            ("GET", ["bundleIds", id, "profiles"]) => list(
                self.profiles
                    .iter()
                    .filter(|profile| profile.app_id == *id)
                    .map(|profile| self.show(profile))
                    .collect(),
            ),
            ("GET", ["profiles", id, "certificates"]) => list(ids(&profile(id).unwrap().certificates)),
            ("GET", ["profiles", id, "devices"]) => list(ids(&profile(id).unwrap().devices)),
            ("POST", ["profiles"]) => {
                self.created += 1;
                let data = &body["data"];
                let related = |name: &str| -> Vec<String> {
                    let items = data["relationships"][name]["data"].as_array().unwrap();
                    items.iter().map(|item| item["id"].as_str().unwrap().to_owned()).collect()
                };
                let profile = Profile {
                    id: format!("PROFILE{}", self.created),
                    name: data["attributes"]["name"].as_str().unwrap().into(),
                    app_id: data["relationships"]["bundleId"]["data"]["id"].as_str().unwrap().into(),
                    kind: data["attributes"]["profileType"].as_str().unwrap().into(),
                    state: "ACTIVE".into(),
                    expires: self.expires.clone(),
                    certificates: related("certificates"),
                    devices: related("devices"),
                };
                self.profiles.push(profile.clone());
                (201, json!({"data": self.show(&profile)}))
            }
            ("DELETE", ["profiles", id]) => {
                self.profiles.retain(|profile| profile.id != *id);
                (204, Value::Null)
            }
            _ => (404, json!({"errors": [{"code": "NOT_FOUND", "detail": request}]})),
        }
    }

    fn show(&self, item: &Profile) -> Value {
        let identifier = &self.app_ids[&item.app_id];
        let groups = self.groups.get(identifier).cloned().unwrap_or_default();
        let content = profile(&item.name, identifier, &groups, &item.expires);
        json!({"id": item.id, "attributes": {
            "name": item.name, "profileType": item.kind, "profileState": item.state, "expirationDate": item.expires,
            "profileContent": base64::engine::general_purpose::STANDARD.encode(content),
        }})
    }
}

// A running instance

pub struct Server {
    pub services: Arc<Services>,
    pub address: SocketAddr,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Server {
    pub fn start(services: Arc<Services>, development: bool) -> Server {
        Server::start_at(services, development, 0)
    }

    pub fn start_at(services: Arc<Services>, development: bool, port: u16) -> Server {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let shared = services.clone();
        let address = runtime.block_on(async move {
            let app = web::app(shared, development).unwrap();
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
            });
            address
        });
        Server { services, address, runtime: Some(runtime) }
    }

    /// Without a session.
    pub fn visitor(&self) -> Client {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();
        Client { agent, root: format!("http://{}", self.address), cookie: Mutex::default() }
    }

    pub fn owner(&self) -> Client {
        let client = self.visitor();
        let answer = client.login(&[("password", LOGIN)]);
        assert_eq!(answer.status, 303);
        assert!(!answer.header("location").contains("failed"), "{}", answer.header("location"));
        client
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.runtime.take().unwrap().shutdown_background();
    }
}

pub struct Client {
    agent: ureq::Agent,
    root: String,
    pub cookie: Mutex<String>,
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: ureq::http::HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.text()))
    }
}

/// Every call of our own pages carries this.
pub const OWN: (&str, &str) = ("x-requested-with", "sideload-signer");
pub const TUS: (&str, &str) = ("tus-resumable", "1.0.0");
const CHUNK: (&str, &str) = ("content-type", "application/offset+octet-stream");

impl Client {
    pub fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
        let mut request = ureq::http::Request::builder().method(method).uri(format!("{}{path}", self.root));
        let cookie = self.cookie.lock().unwrap().clone();
        if !cookie.is_empty() {
            request = request.header("cookie", cookie);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut answer = self.agent.run(request.body(body).unwrap()).unwrap();
        if let Some(cookie) = answer.headers().get("set-cookie") {
            *self.cookie.lock().unwrap() = cookie.to_str().unwrap().split(';').next().unwrap().to_owned();
        }
        Answer {
            status: answer.status().as_u16(),
            headers: answer.headers().clone(),
            body: answer.body_mut().with_config().limit(1 << 30).read_to_vec().unwrap(),
        }
    }

    pub fn get(&self, path: &str) -> Answer {
        self.send("GET", path, &[], b"")
    }

    pub fn post(&self, path: &str) -> Answer {
        self.send("POST", path, &[OWN], b"")
    }

    pub fn post_json(&self, path: &str, body: Value) -> Answer {
        self.send("POST", path, &[OWN, ("content-type", "application/json")], body.to_string().as_bytes())
    }

    pub fn login(&self, fields: &[(&str, &str)]) -> Answer {
        let encoded = |text: &str| text.bytes().map(|byte| format!("%{byte:02X}")).collect::<String>();
        let form: Vec<String> = fields.iter().map(|(name, value)| format!("{name}={}", encoded(value))).collect();
        self.send("POST", "/login", &[("content-type", "application/x-www-form-urlencoded")], form.join("&").as_bytes())
    }

    /// Fields, and files as (field, file name, content).
    pub fn post_form(&self, path: &str, fields: &[(&str, &str)], files: &[(&str, &str, &[u8])]) -> Answer {
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend(
                format!("--edge\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes(),
            );
        }
        for (name, file, content) in files {
            body.extend(
                format!("--edge\r\ncontent-disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\r\n")
                    .bytes(),
            );
            body.extend(*content);
            body.extend(b"\r\n");
        }
        body.extend(b"--edge--\r\n");
        self.send("POST", path, &[OWN, ("content-type", "multipart/form-data; boundary=edge")], &body)
    }

    pub fn create_upload(&self, size: usize) -> String {
        let answer =
            self.send("POST", "/api/uploads?filename=demo.ipa", &[OWN, TUS, ("upload-length", &size.to_string())], b"");
        assert_eq!(answer.status, 201, "{}", answer.text());
        answer.header("location").to_owned()
    }

    pub fn append(&self, upload: &str, offset: &str, data: &[u8]) -> Answer {
        self.send("PATCH", upload, &[OWN, TUS, CHUNK, ("upload-offset", offset)], data)
    }

    pub fn offset(&self, upload: &str) -> Answer {
        self.send("HEAD", upload, &[OWN, TUS], b"")
    }

    /// Upload a whole file; returns the job's id.
    pub fn upload(&self, data: &[u8]) -> String {
        let upload = self.create_upload(data.len());
        assert_eq!(self.append(&upload, "0", data).status, 204);
        let answer = self.post(&format!("{upload}/finish"));
        assert_eq!(answer.status, 200, "{}", answer.text());
        answer.json()["job"].as_str().unwrap().to_owned()
    }

    /// The job once it is in one of these states.
    pub fn wait_for(&self, job: &str, states: &[&str]) -> Value {
        let started = Instant::now();
        loop {
            let data = self.get(&format!("/api/jobs/{job}")).json();
            if states.contains(&data["state"].as_str().unwrap_or_default()) {
                return data;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "still {}: {}", data["state"], data["log"]);
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    pub fn signed(&self, data: &[u8], options: Value) -> Value {
        let job = self.upload(data);
        self.wait_for(&job, &["review"]);
        let answer = self.post_json(&format!("/api/jobs/{job}/options"), options);
        assert_eq!(answer.status, 200, "{}", answer.text());
        self.wait_for(&job, &["done", "failed"])
    }
}

pub fn settings(folder: &Path, more: &[(&str, &str)]) -> Settings {
    let mut values = vec![("DATA_DIR".to_owned(), folder.to_string_lossy().into_owned())];
    values.extend(more.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())));
    Settings::load(values, None).unwrap()
}

/// An instance that can sign, with Apple replaced.
pub fn signing_server(folder: &Path, more: &[(&str, &str)]) -> (Server, Apple) {
    let keys = credentials(TEAM);
    let (p12, p8) = (folder.join("test-cert.p12"), folder.join("test-key.p8"));
    std::fs::write(&p12, &keys.p12).unwrap();
    std::fs::write(&p8, &keys.p8).unwrap();
    let mut values = vec![
        ("PUBLIC_URL", "https://sign.example"),
        ("APP_PASSWORD", LOGIN),
        ("CERT_P12", p12.to_str().unwrap()),
        ("CERT_P12_PASSWORD", EXPORT_PASSWORD),
        ("ASC_KEY_FILE", p8.to_str().unwrap()),
        ("ASC_KEY_ID", "KEY"),
        ("ASC_ISSUER_ID", "ISSUER"),
    ];
    values.extend(more);
    let apple = Apple::start(keys.serial);
    let services = Services::with_api_root(settings(folder, &values), &apple.root).unwrap();
    assert!(services.ready());
    services.runner.start();
    (Server::start(services, false), apple)
}
