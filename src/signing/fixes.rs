//! Step-by-step instructions for problems the service cannot solve on its own.
//!
//! Apple's API cannot assign app groups to App IDs, so a few things need one visit to the developer
//! portal. Step texts may contain `**bold**` markers; everything else is plain text.

use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;

use crate::ipa::model::stem;

/// Something only the owner can do in Apple's portal.
#[derive(Serialize, ToSchema)]
pub struct Fix {
    key: String,
    title: String,
    problem: String,
    /// May contain `**bold**` parts.
    steps: Vec<String>,
    link: String,
    link_label: String,
    alternative: String,
    extra: FixDetails,
}

#[derive(Serialize, ToSchema)]
pub struct FixDetails {
    group: String,
    app_id: String,
}

impl Fix {
    fn to_json(&self) -> Value {
        serde_json::to_value(self).expect("instructions are plain data")
    }
}

fn portal_link(record_id: &str) -> String {
    let record_id = crate::apple::api::encoded(record_id);
    format!("https://developer.apple.com/account/resources/identifiers/bundleId/edit/{record_id}")
}

fn app_group_steps(app_id: &str, group: &str, already_enabled: bool) -> Vec<String> {
    let capability = if already_enabled {
        "In the list of capabilities, find **App Groups**. It is already ticked. Click **Edit** next to it \
         (on some accounts the button is called **Configure**)."
    } else {
        "In the list of capabilities, find **App Groups**, tick its checkbox, then click **Configure** next to it."
    };
    vec![
        format!("Open the App ID **{app_id}** in the Apple developer portal with the button below (log in if asked)."),
        capability.into(),
        format!(
            "In the window that opens, tick **{group}**. Leave every group that is already ticked as it is. \
             Click **Continue**."
        ),
        "Click **Save** at the top right of the page. Apple asks to confirm that profiles will be regenerated: \
         click **Confirm**. (This is expected; Sideload Signer creates the new profile for you.)"
            .into(),
        "Come back here and press **Sign again**. Then install the new version on your iPhone.".into(),
    ]
}

/// An extension cannot see the app's shared data.
pub fn group_not_shared(app: &str, relpath: &str, app_id: &str, record_id: &str, theirs: &str, ours: &str) -> Value {
    let name = stem(relpath);
    Fix {
        key: format!("group-shared:{relpath}"),
        title: format!("Let {name} see {app}'s data"),
        problem: format!(
            "{app} and its extension {name} are in different app groups: the app uses {ours}, the extension only has \
             {theirs}. This app contains a tweak that moves all shared data into one app group, so the extension looks \
             in the wrong place and shows nothing (for example empty widgets or notification previews). Everything \
             else in the app works."
        ),
        steps: app_group_steps(app_id, ours, true),
        link: portal_link(record_id),
        link_label: format!("Open {name}'s App ID"),
        alternative: format!(
            "Don't need {name}? Press **Change and sign**, turn off {name} under Extensions and sign. The warning \
             disappears and nothing else changes."
        ),
        extra: FixDetails { group: ours.into(), app_id: app_id.into() },
    }
    .to_json()
}

/// A part of the app needs an app group that its App ID lacks.
pub fn group_missing(app: &str, relpath: &str, app_id: &str, record_id: &str, group: &str) -> Value {
    let is_main = relpath.is_empty();
    let name = if is_main { app } else { stem(relpath) };
    let who = if is_main { app.to_owned() } else { format!("The extension {name}") };
    let wanted = if group.is_empty() { "the app group that ends with your Team ID" } else { group };
    let alternative = if is_main {
        String::new()
    } else {
        format!("Don't need {name}? Press **Change and sign**, turn it off under Extensions and sign.")
    };
    Fix {
        key: format!("group-missing:{relpath}"),
        title: format!("Give {name} an app group"),
        problem: format!(
            "{who} wants to share data through an app group, but its App ID {app_id} has none. Apple's API cannot \
             assign app groups, so this needs one change in the developer portal. Until then this part of the app \
             cannot save or read shared data."
        ),
        steps: app_group_steps(app_id, wanted, false),
        link: portal_link(record_id),
        link_label: format!("Open {name}'s App ID"),
        alternative,
        extra: FixDetails { group: group.into(), app_id: app_id.into() },
    }
    .to_json()
}
