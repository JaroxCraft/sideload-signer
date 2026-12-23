//! An app as we understand it: the main bundle and every nested bundle that needs its own signature.
//!
//! * **Bundle**: a folder iOS treats as one unit with its own name and signature: the app itself, or
//!   an extension, a watch app or an App Clip inside it.
//! * **relpath**: where a bundle sits inside the app folder, such as `PlugIns/Widget.appex`; empty for
//!   the app itself.
//! * **Bundle ID / App ID**: the name of a bundle on iOS, and the same kind of name as registered with
//!   Apple for a developer team.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleKind {
    App,
    Extension,
    WatchApp,
    AppClip,
}

impl BundleKind {
    pub fn noun(self) -> &'static str {
        match self {
            BundleKind::App => "app",
            BundleKind::Extension => "extension",
            BundleKind::WatchApp => "watch app",
            BundleKind::AppClip => "app clip",
        }
    }
}

/// Holds only short, flat values, whatever the app's own files contain.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bundle {
    pub relpath: String,
    pub kind: BundleKind,
    pub bundle_id: String,
    pub executable: String,
    pub name: String,
    pub extension_point: String,
    pub encrypted: bool,
    pub dylibs: Vec<String>,
    pub problems: Vec<String>,
    pub entitlement_keys: Vec<String>,
    pub app_groups: Vec<String>,
}

impl Bundle {
    pub fn is_main(&self) -> bool {
        self.kind == BundleKind::App
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppInfo {
    /// The app's folder in the archive, such as `Payload/Demo.app`.
    #[serde(skip)]
    pub folder: String,
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub build: String,
    pub minimum_os: String,
    /// The app itself comes first.
    pub bundles: Vec<Bundle>,
    /// Libraries the app loads that are not part of iOS.
    pub injected_dylibs: Vec<String>,
    /// A tweak such as zxPluginsInject moves all shared data into each bundle's first app group.
    pub redirects_app_groups: bool,
}

impl AppInfo {
    pub fn main(&self) -> &Bundle {
        &self.bundles[0]
    }

    pub fn nested(&self) -> &[Bundle] {
        &self.bundles[1..]
    }

    pub fn path(&self, relpath: &str) -> String {
        if relpath.is_empty() { self.folder.clone() } else { format!("{}/{relpath}", self.folder) }
    }
}

/// The last part of a path without its ending: `PlugIns/Widget.appex` becomes `Widget`.
pub fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| if stem.is_empty() { name } else { stem })
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
