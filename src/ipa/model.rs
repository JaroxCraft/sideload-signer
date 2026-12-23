//! An app as we understand it: the main bundle and every nested bundle that needs its own signature.
//!
//! * **Bundle**: a folder iOS treats as one unit with its own name and signature: the app itself, or
//!   an extension, a watch app or an App Clip inside it.
//! * **relpath**: where a bundle sits inside the app folder, such as `PlugIns/Widget.appex`; empty for
//!   the app itself.
//! * **Bundle ID / App ID**: the name of a bundle on iOS, and the same kind of name as registered with
//!   Apple for a developer team.

use serde::Serialize;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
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

/// The app itself or one of its parts.
// Holds only short, flat values, whatever the app's own files contain.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Bundle {
    /// Such as `PlugIns/Widget.appex`; empty for the app.
    #[schema(example = "PlugIns/Widget.appex")]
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

/// What was found in the IPA. Before the app is read, only its name, IDs and version are known.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[schema(as = App)]
pub struct AppInfo {
    /// The app's folder in the archive, such as `Payload/Demo.app`.
    #[serde(skip)]
    pub folder: String,
    #[schema(required = false, example = "My App")]
    pub name: String,
    #[schema(required = false, example = "com.example.app")]
    pub bundle_id: String,
    #[schema(required = false, example = "1.2.3")]
    pub version: String,
    #[schema(required = false, example = "45")]
    pub build: String,
    #[schema(required = false, example = "15.0")]
    pub minimum_os: String,
    /// The app itself comes first.
    #[schema(required = false)]
    pub bundles: Vec<Bundle>,
    /// Libraries the app loads that are not part of iOS.
    #[schema(required = false)]
    pub injected_dylibs: Vec<String>,
    /// A tweak such as zxPluginsInject moves all shared data into each bundle's first app group.
    #[schema(required = false)]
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
