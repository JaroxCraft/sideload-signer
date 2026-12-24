//! Signs an IPA on the command line with the code of the service, without Apple and without the web pages.
//! `benchmark/` measures it.
//!
//! sign ids <in.ipa>                                    bundle IDs that need a profile
//! sign <key.p12> <password> <level> <in.ipa> <out.ipa> <profile>...

use std::collections::BTreeMap;
use std::path::Path;

use sideload_signer::apple::identity::SigningIdentity;
use sideload_signer::archive::Archive;
use sideload_signer::ipa::inspect::inspect;
use sideload_signer::ipa::model::AppInfo;
use sideload_signer::ipa::profile::ProfileInfo;
use sideload_signer::ipa::tree::Tree;
use sideload_signer::signing::options::SigningOptions;
use sideload_signer::signing::prepare::prepare;
use sideload_signer::signing::sign::{SignJob, sign};
use sideload_signer::signing::verify::verify;

type Failure = Box<dyn std::error::Error>;

/// Read the app and leave out what the service leaves out, such as Apple Watch apps.
fn open(ipa: &str, team: &str) -> Result<(Tree, AppInfo), Failure> {
    let mut tree = Tree::new(Archive::open(Path::new(ipa))?)?;
    let mut app = inspect(&mut tree, &mut Vec::new())?;
    prepare(&mut tree, &mut app, &SigningOptions::default(), team)?;
    Ok((tree, app))
}

fn finish(job: SignJob, output: &Path, redirects_app_groups: bool) -> Result<(), Failure> {
    sign(job, output, &|_, _| true).map_err(|error| format!("{error:?}"))?;
    let report = verify(output, redirects_app_groups)?;
    if report.ok() { Ok(()) } else { Err(report.to_json().to_string().into()) }
}

fn main() -> Result<(), Failure> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments.as_slice() {
        ["ids", ipa] => open(ipa, "BENCHMARK1")?.1.bundles.iter().for_each(|bundle| println!("{}", bundle.bundle_id)),
        [key, password, level, ipa, output, profiles @ ..] => {
            let identity = SigningIdentity::from_p12(&std::fs::read(key)?, password)?;
            let (tree, app) = open(ipa, &identity.team_id)?;
            let mut known = BTreeMap::new();
            for path in profiles {
                let profile = ProfileInfo::parse(std::fs::read(path)?)?;
                known.insert(profile.application_identifier.clone(), profile);
            }
            let mut profiles = BTreeMap::new();
            for bundle in &app.bundles {
                let app_id = format!("{}.{}", identity.team_id, bundle.bundle_id);
                let profile = known.get(&app_id).ok_or_else(|| format!("no profile for {app_id}"))?;
                profiles.insert(bundle.relpath.clone(), profile.clone());
            }
            let job = SignJob {
                tree,
                app: &app,
                identity: &identity,
                profiles,
                primary_group: String::new(),
                add_libraries: Vec::new(),
                add_to_extensions: false,
                remove_libraries: Vec::new(),
                icon: None,
                zip_level: level.parse()?,
                recompress: false,
            };
            // The app is read while it is signed, so the output only gets its name at the end: it may be the
            // input itself, also through a link. Nothing can be in a new folder yet.
            let folder = format!("{output}.{}.part", std::process::id());
            std::fs::create_dir(&folder)?;
            let unfinished = Path::new(&folder).join("signed.ipa");
            let result = finish(job, &unfinished, app.redirects_app_groups)
                .and_then(|()| Ok(std::fs::rename(&unfinished, output)?));
            let _ = std::fs::remove_dir_all(&folder);
            result?;
        }
        _ => return Err("see the top of examples/sign.rs for how to call this".into()),
    }
    Ok(())
}
