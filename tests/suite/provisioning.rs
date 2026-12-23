//! What is asked of Apple, and what is reused.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::json;
use sideload_signer::apple::api::AppStoreConnect;
use sideload_signer::apple::identity::SigningIdentity;
use sideload_signer::apple::provisioning::{
    LONGEST_PROFILE_NAME, MANAGED_PROFILE_PREFIX, PROFILE_TYPE, ProvisionedBundle, Provisioner, ProvisioningError,
    app_id_identifier, can_be_extended,
};
use sideload_signer::pipeline::choose_primary_app_group;

use crate::support::*;

#[test]
fn app_ids_follow_the_known_scheme() {
    let id = |main: &str, bundle: &str| app_id_identifier(TEAM, main, bundle);
    assert_eq!(id("com.a", "com.a"), "com.a.TEAMID1234");
    assert_eq!(id("com.a", "com.a.share"), "com.a.TEAMID1234.share");
    assert_eq!(id("com.a", "org.b.x"), "org.b.x.TEAMID1234");
    assert_eq!(id("com.a.TEAMID1234", "com.a.TEAMID1234"), "com.a.TEAMID1234");
    assert_eq!(id("com.a.TEAMID1234", "com.a.TEAMID1234.share"), "com.a.TEAMID1234.share");
}

#[test]
fn the_shared_app_group_is_the_one_most_parts_have() {
    let groups = |list: &[&str]| list.iter().map(|group| (*group).to_owned()).collect::<Vec<_>>();
    let main = groups(&["group.com.s.widget", "group.com.s.notification"]);
    let parts = [
        main.clone(),
        groups(&["group.com.s.notification"]),
        groups(&["group.com.s.notification"]),
        groups(&["group.com.s.widget"]),
    ];
    assert_eq!(choose_primary_app_group(&main, &parts, "com.s"), "group.com.s.notification");
    let main = groups(&["group.com.facebook.family", "group.com.burbn.instagram"]);
    let parts = [main.clone(), main.clone()];
    assert_eq!(choose_primary_app_group(&main, &parts, "com.burbn.instagram"), "group.com.burbn.instagram");
    assert_eq!(choose_primary_app_group(&[], &[Vec::new()], "com.x"), "");
}

struct Setup {
    apple: Apple,
    provisioner: Provisioner,
    folder: tempfile::TempDir,
}

const APP_ID: &str = "com.example.demo.TEAMID1234";

fn setup() -> Setup {
    let keys = credentials(TEAM);
    let apple = Apple::start(keys.serial);
    apple.account.lock().unwrap().app_ids.insert("APP".into(), APP_ID.into());
    let client = AppStoreConnect::new(&apple.root, "K", "I", &keys.p8).unwrap();
    let identity = Arc::new(SigningIdentity::from_p12(&keys.p12, EXPORT_PASSWORD).unwrap());
    let folder = tempfile::tempdir().unwrap();
    Setup { apple, provisioner: Provisioner::new(client, identity, folder.path().into()), folder }
}

impl Setup {
    fn profile(&self, id: &str, change: impl FnOnce(&mut Profile)) {
        let mut profile = Profile {
            id: id.into(),
            name: format!("{MANAGED_PROFILE_PREFIX} {id}"),
            app_id: "APP".into(),
            kind: PROFILE_TYPE.into(),
            state: "ACTIVE".into(),
            expires: "2095-01-01T00:00:00Z".into(),
            certificates: vec!["CERT".into()],
            devices: vec!["PHONE".into(), "TABLET".into()],
        };
        change(&mut profile);
        self.apple.account.lock().unwrap().profiles.push(profile);
    }

    fn run(&self) -> Result<ProvisionedBundle, ProvisioningError> {
        let app = open(&ipa(&demo_app(&[], &[]))).unwrap().1;
        let devices = BTreeSet::from(["PHONE".to_owned(), "TABLET".to_owned()]);
        self.provisioner.provision(app.main(), &app.bundle_id, &app.name, &devices, &|_| {}, &|_| {})
    }

    fn requests(&self, start: &str) -> Vec<String> {
        let account = self.apple.account.lock().unwrap();
        account.requests.iter().filter(|request| request.starts_with(start)).cloned().collect()
    }
}

#[test]
fn a_fitting_profile_is_reused_and_only_promising_ones_are_checked() {
    let setup = setup();
    setup.profile("expired", |profile| profile.state = "INVALID".into());
    setup.profile("development", |profile| profile.kind = "IOS_APP_DEVELOPMENT".into());
    setup.profile("other-certificate", |profile| profile.certificates = vec!["OTHER".into()]);
    setup.profile("missing-device", |profile| profile.devices = vec!["PHONE".into()]);
    setup.profile("good", |_| {});
    setup.profile("foreign", |profile| (profile.name, profile.state) = ("My own".into(), "INVALID".into()));
    let result = setup.run().unwrap();
    assert!(!result.created_profile && !result.created_app_id);
    assert_eq!(
        setup.requests("GET /v1/profiles/"),
        [
            "GET /v1/profiles/other-certificate/certificates",
            "GET /v1/profiles/missing-device/certificates",
            "GET /v1/profiles/missing-device/devices",
            "GET /v1/profiles/good/certificates",
            "GET /v1/profiles/good/devices",
        ]
    );
    let left: Vec<String> =
        setup.apple.account.lock().unwrap().profiles.iter().map(|profile| profile.id.clone()).collect();
    assert_eq!(left, ["good", "foreign"]);
    assert!(setup.folder.path().join(format!("{APP_ID}.mobileprovision")).is_file());
}

fn in_days(days: i64) -> String {
    (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(days * 24)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

#[test]
fn a_profile_that_ends_soon_is_renewed() {
    let setup = setup();
    setup.profile("ending", |profile| profile.expires = in_days(5));
    let result = setup.run().unwrap();
    assert!(result.created_profile);
    assert!(result.profile.expires_text() > in_days(30));
    // Apple still knows the old one only if the new one could not be made.
    assert_eq!(setup.apple.account.lock().unwrap().profiles.len(), 1);
}

#[test]
fn a_profile_that_ends_soon_is_used_when_apple_refuses_a_new_one() {
    let setup = setup();
    setup.profile("ending", |profile| profile.expires = in_days(5));
    let account = &setup.apple.account;
    account.lock().unwrap().refuse.push(("POST /v1/profiles".into(), 409, refusal("Too many profiles")));
    let result = setup.run().unwrap();
    assert!(!result.created_profile && result.profile.name.ends_with("ending"));
    assert_eq!(account.lock().unwrap().profiles.len(), 1);
}

#[test]
fn no_profile_outlives_the_certificate() {
    let moment = |days| in_days(days).parse().unwrap();
    assert!(can_be_extended(moment(5), moment(200)));
    // Asking Apple again would give a profile with the same end every time.
    assert!(!can_be_extended(moment(5), moment(5)) && !can_be_extended(moment(5), moment(-1)));
}

fn refusal(detail: &str) -> serde_json::Value {
    json!({"errors": [{"code": "CONFLICT", "detail": detail}]})
}

#[test]
fn a_taken_profile_name_is_replaced_by_a_unique_one() {
    let setup = setup();
    setup.profile("old", |profile| profile.state = "INVALID".into());
    let taken = refusal("Multiple profiles found with the name 'x'.");
    setup.apple.account.lock().unwrap().refuse.push(("POST /v1/profiles".into(), 409, taken));
    let result = setup.run().unwrap();
    assert!(result.created_profile);
    let account = setup.apple.account.lock().unwrap();
    let names: Vec<&String> = account.profiles.iter().map(|profile| &profile.name).collect();
    assert_eq!(names.len(), 1);
    let plain = format!("{MANAGED_PROFILE_PREFIX} {APP_ID}");
    assert!(names[0].starts_with(&plain) && names[0].len() > plain.len() && names[0].len() <= LONGEST_PROFILE_NAME);
}

#[test]
fn existing_profiles_stay_when_a_new_one_fails() {
    let setup = setup();
    setup.profile("old", |profile| profile.state = "INVALID".into());
    let account = &setup.apple.account;
    account.lock().unwrap().refuse.push(("POST /v1/profiles".into(), 409, refusal("Invalid certificate")));
    let error = setup.run().err().unwrap();
    assert!(error.fatal && error.message.contains("Invalid certificate"));
    assert_eq!(account.lock().unwrap().profiles.len(), 1);
}

#[test]
fn a_revoked_certificate_is_explained() {
    let setup = setup();
    setup.apple.account.lock().unwrap().serial = "1234".into();
    assert!(setup.run().err().unwrap().message.contains("not in the developer account anymore"));
}

#[test]
fn apple_being_busy_is_waited_out() {
    let setup = setup();
    setup.apple.account.lock().unwrap().refuse.push(("GET /v1/devices".into(), 503, json!({})));
    assert_eq!(setup.provisioner.devices().unwrap().len(), 2);
}

#[test]
fn certificates_of_every_common_tool_are_read() {
    use p12_keystore::{EncryptionAlgorithm::*, KeyStore, MacAlgorithm::*};
    let store = KeyStore::from_pkcs12(&credentials(TEAM).p12, EXPORT_PASSWORD, Default::default()).unwrap();
    for encryption in [PbeWithHmacSha256AndAes256, PbeWithShaAnd3KeyTripleDesCbc, PbeWithShaAnd40BitRc4Cbc] {
        for check in [HmacSha1, HmacSha256, HmacSha384, HmacSha512] {
            let file = store.writer(EXPORT_PASSWORD).encryption_algorithm(encryption).mac_algorithm(check);
            let file = file.write().unwrap();
            assert_eq!(SigningIdentity::from_p12(&file, EXPORT_PASSWORD).unwrap().team_id, TEAM);
            assert!(SigningIdentity::from_p12(&file, "wrong").err().unwrap().contains("password is wrong"));
        }
    }
}
