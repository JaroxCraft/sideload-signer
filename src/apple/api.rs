//! App Store Connect API client (provisioning endpoints only).
//!
//! Every request carries a short-lived token we sign ourselves. When Apple is briefly busy we try
//! again: reads after any temporary failure, writes only after an explicit server error, because a
//! write that timed out may still have succeeded.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use serde_json::{Value, json};

use super::identity::{is_for_key, pem_content};

pub const API_ROOT: &str = "https://api.appstoreconnect.apple.com";
const TOKEN_LIFETIME_SECONDS: u64 = 1200; // Apple allows at most 20 minutes
const TOKEN_RENEWAL_MARGIN_SECONDS: u64 = 60;
const MAX_ATTEMPTS: u32 = 4;
/// "Too busy" and "server trouble": worth another try.
const RETRYABLE: [u16; 5] = [429, 500, 502, 503, 504];
const LARGEST_ANSWER: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub detail: String,
    message: String,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ApiError {
    fn refused(status: u16, body: &str, method: &str, path: &str) -> ApiError {
        let answer: Value = serde_json::from_str(body).unwrap_or_default();
        let first = &answer["errors"][0];
        let code = first["code"].as_str().unwrap_or_default();
        let detail = first["detail"]
            .as_str()
            .filter(|detail| !detail.is_empty())
            .or(first["title"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| body.chars().take(300).collect());
        let message = format!("App Store Connect {method} {path} failed ({status} {code}): {detail}");
        ApiError { status, detail, message }
    }

    fn unreachable(reason: &dyn fmt::Display, method: &str, path: &str) -> ApiError {
        let detail = format!("Apple's server could not be reached ({reason})");
        ApiError { status: 0, message: format!("App Store Connect {method} {path} failed: {detail}"), detail }
    }
}

type Result<T> = std::result::Result<T, ApiError>;

struct Token {
    text: String,
    expires: u64,
}

pub struct AppStoreConnect {
    key: EcdsaKeyPair,
    key_id: String,
    issuer_id: String,
    root: String,
    agent: ureq::Agent,
    token: Mutex<Option<Token>>,
}

fn id_of(item: &Value) -> String {
    item["id"].as_str().unwrap_or_default().to_owned()
}

fn certificate_in(item: &Value) -> Option<Vec<u8>> {
    let content = STANDARD.decode(item["attributes"]["certificateContent"].as_str()?).ok()?;
    (!content.is_empty()).then_some(content)
}

impl AppStoreConnect {
    pub fn new(root: &str, key_id: &str, issuer_id: &str, private_key_pem: &[u8]) -> std::result::Result<Self, String> {
        const HINT: &str = "The App Store Connect key must be an EC P-256 private key (.p8)";
        let text = std::str::from_utf8(private_key_pem).map_err(|_| HINT)?;
        let pkcs8 = pem_content(text, "PRIVATE KEY").ok_or(HINT)?;
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &SystemRandom::new())
            .map_err(|_| HINT)?;
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("sideload-signer")
            .build()
            .into();
        Ok(AppStoreConnect {
            key,
            key_id: key_id.to_owned(),
            issuer_id: issuer_id.to_owned(),
            root: root.to_owned(),
            agent,
            token: Mutex::new(None),
        })
    }

    /// A login token, reused until shortly before it expires.
    fn token(&self) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let mut current = self.token.lock().unwrap();
        if let Some(token) = current.as_ref().filter(|token| now + TOKEN_RENEWAL_MARGIN_SECONDS < token.expires) {
            return token.text.clone();
        }
        let expires = now + TOKEN_LIFETIME_SECONDS;
        let header = json!({"alg": "ES256", "kid": self.key_id, "typ": "JWT"});
        let claims = json!({"iss": self.issuer_id, "iat": now, "exp": expires, "aud": "appstoreconnect-v1"});
        let encode = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let message = format!("{}.{}", encode(header), encode(claims));
        let signature = self.key.sign(&SystemRandom::new(), message.as_bytes()).expect("P-256 signing succeeds");
        let text = format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature));
        *current = Some(Token { text: text.clone(), expires });
        text
    }

    fn request(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("{}{path}", self.root);
        let plain_path = path.split('?').next().unwrap_or_default();
        let mut attempt = 0;
        loop {
            attempt += 1;
            let started = Instant::now();
            match self.send(method, &url, body.as_ref()) {
                Ok((status @ 200..300, text)) => {
                    log::debug!("ASC {method} {plain_path} -> {status} in {} ms", started.elapsed().as_millis());
                    if text.is_empty() {
                        return Ok(Value::Null);
                    }
                    return serde_json::from_str(&text)
                        .map_err(|_| ApiError::unreachable(&"unreadable answer", method, plain_path));
                }
                Ok((status, text)) => {
                    log::debug!("ASC {method} {plain_path} -> {status}");
                    if !RETRYABLE.contains(&status) || attempt == MAX_ATTEMPTS {
                        return Err(ApiError::refused(status, &text, method, plain_path));
                    }
                }
                Err(error) => {
                    log::warn!("ASC {method} {plain_path} network error: {error}");
                    if method != "GET" || attempt == MAX_ATTEMPTS {
                        return Err(ApiError::unreachable(&error, method, plain_path));
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1 << attempt)); // 2, 4, 8 seconds
        }
    }

    fn send(&self, method: &str, url: &str, body: Option<&Value>) -> std::result::Result<(u16, String), ureq::Error> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("Authorization", format!("Bearer {}", self.token()))
            .header("Content-Type", "application/json");
        let mut response = match body {
            Some(body) => self.agent.run(request.body(body.to_string())?)?,
            None => self.agent.run(request.body(())?)?,
        };
        let text = response.body_mut().with_config().limit(LARGEST_ANSWER).read_to_string()?;
        Ok((response.status().as_u16(), text))
    }

    /// Every item of a list, following Apple's links to the next page.
    fn list(&self, path: &str) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut next = Some(path.to_owned());
        while let Some(path) = next {
            let mut page = self.request("GET", &path, None)?;
            if let Value::Array(data) = page["data"].take() {
                items.extend(data);
            }
            // The token must never travel to another server, so only our own root is followed.
            next = page["links"]["next"].as_str().and_then(|link| link.strip_prefix(&self.root)).map(str::to_owned);
        }
        Ok(items)
    }

    /// The App ID with exactly this identifier.
    pub fn find_app_id(&self, identifier: &str) -> Result<Option<String>> {
        let matches = self.list(&format!("/v1/bundleIds?filter%5Bidentifier%5D={}&limit=200", encoded(identifier)))?;
        Ok(matches.iter().find(|item| item["attributes"]["identifier"] == identifier).map(id_of))
    }

    pub fn create_app_id(&self, identifier: &str, name: &str) -> Result<String> {
        let attributes = json!({"identifier": identifier, "name": name, "platform": "IOS"});
        let body = json!({"data": {"type": "bundleIds", "attributes": attributes}});
        Ok(id_of(&self.request("POST", "/v1/bundleIds", Some(body))?["data"]))
    }

    pub fn capabilities(&self, app_id: &str) -> Result<BTreeSet<String>> {
        let items = self.list(&format!("/v1/bundleIds/{app_id}/bundleIdCapabilities"))?;
        Ok(items.iter().filter_map(|item| Some(item["attributes"]["capabilityType"].as_str()?.to_owned())).collect())
    }

    pub fn enable_capability(&self, app_id: &str, capability: &str) -> Result<()> {
        let body = json!({"data": {
            "type": "bundleIdCapabilities",
            "attributes": {"capabilityType": capability},
            "relationships": {"bundleId": {"data": {"type": "bundleIds", "id": app_id}}},
        }});
        self.request("POST", "/v1/bundleIdCapabilities", Some(body)).map(drop)
    }

    pub fn profiles(&self, app_id: &str) -> Result<Vec<Value>> {
        self.list(&format!("/v1/bundleIds/{app_id}/profiles"))
    }

    pub fn profile_certificates(&self, profile: &str) -> Result<BTreeSet<String>> {
        Ok(self.list(&format!("/v1/profiles/{profile}/certificates"))?.iter().map(id_of).collect())
    }

    pub fn profile_devices(&self, profile: &str) -> Result<BTreeSet<String>> {
        Ok(self.list(&format!("/v1/profiles/{profile}/devices"))?.iter().map(id_of).collect())
    }

    pub fn profile(&self, profile: &str) -> Result<Value> {
        Ok(self.request("GET", &format!("/v1/profiles/{profile}"), None)?["data"].take())
    }

    pub fn create_profile(
        &self, name: &str, kind: &str, app_id: &str, certificate: &str, devices: &BTreeSet<String>,
    ) -> Result<Value> {
        let devices: Vec<Value> = devices.iter().map(|id| json!({"type": "devices", "id": id})).collect();
        let body = json!({"data": {
            "type": "profiles",
            "attributes": {"name": name, "profileType": kind},
            "relationships": {
                "bundleId": {"data": {"type": "bundleIds", "id": app_id}},
                "certificates": {"data": [{"type": "certificates", "id": certificate}]},
                "devices": {"data": devices},
            },
        }});
        Ok(self.request("POST", "/v1/profiles", Some(body))?["data"].take())
    }

    pub fn delete_profile(&self, profile: &str) -> Result<()> {
        self.request("DELETE", &format!("/v1/profiles/{profile}"), None).map(drop)
    }

    pub fn certificates(&self) -> Result<Vec<Value>> {
        self.list("/v1/certificates?limit=200")
    }

    /// Answer a certificate request with an Apple Distribution certificate.
    pub fn create_certificate(&self, request_pem: &str) -> Result<Vec<u8>> {
        let attributes = json!({"certificateType": "DISTRIBUTION", "csrContent": request_pem});
        let body = json!({"data": {"type": "certificates", "attributes": attributes}});
        let answer = self.request("POST", "/v1/certificates", Some(body))?;
        certificate_in(&answer["data"])
            .ok_or_else(|| ApiError::unreachable(&"unreadable certificate", "POST", "/v1/certificates"))
    }

    /// The certificate Apple already made for this private key (PKCS#8).
    pub fn find_certificate(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(self.certificates()?.iter().filter_map(certificate_in).find(|certificate| is_for_key(certificate, key)))
    }

    pub fn add_device(&self, name: &str, udid: &str) -> Result<()> {
        let attributes = json!({"name": name, "udid": udid, "platform": "IOS"});
        let body = json!({"data": {"type": "devices", "attributes": attributes}});
        self.request("POST", "/v1/devices", Some(body)).map(drop)
    }

    /// Enabled iPhones and iPads.
    pub fn devices(&self) -> Result<Vec<Value>> {
        let mut devices = self.list("/v1/devices?filter%5Bstatus%5D=ENABLED&limit=200")?;
        devices.retain(|device| matches!(device["attributes"]["platform"].as_str(), Some("IOS" | "UNIVERSAL")));
        Ok(devices)
    }
}

/// Percent-encode everything but letters, digits and a few harmless marks.
pub fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
