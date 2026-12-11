# Troubleshooting

## Installing

**"Unable to install … integrity could not be verified".** Check *Status*: a revoked certificate
causes exactly this. Otherwise open the job's verification table; every bundle must be `ok`.
Devices that are not in the profile get the same message: register the device in the developer
portal and sign again (new profiles include all enabled devices).

**Nothing happens when tapping Install.** OTA installs only work in Safari on the device and only
over HTTPS with a certificate the device trusts. `PUBLIC_URL` must be the address the phone uses.

**The app installs but crashes on launch.** The IPA is still FairPlay-encrypted (the job fails early
for the app itself), or an injected tweak needs Cydia Substrate that the app does not ship.

## Push notifications and extensions

**No push notifications.** The verification table must show `production` for the app. Changing the
bundle ID in the advanced options always breaks vendor push notifications.

**Notification previews or widgets are empty.** The extension does not share the app's app group.
The job and the build page show a guide (*Let … see …'s data*) with the exact App ID, the group to
tick and a button that opens the right page in the developer portal; then press **Sign again**.

**"The lock screen cannot open …" or the app asks to be signed with `<bundle id>.<TEAMID>`.** iOS
looks some features up by the App ID. Press **Sign again with options** and choose *Bundle ID: use the
App ID*. Vendor push notifications stop with this choice.

**"… uses app groups, but its App ID … has none assigned".** The App Store Connect API cannot assign
groups. Open the link from the warning, configure App Groups for that App ID, and sign again.

## Signing

**"The signing certificate is not in the developer account anymore".** The certificate was revoked
or deleted. Create a new Apple Distribution certificate, export it as `.p12` (with `-legacy` on
OpenSSL 3) and replace the file. Profiles are recreated automatically.

**Provisioning is slow.** Every bundle needs a few API calls (App ID, capabilities, profiles with
their certificates and devices). 20–30 seconds for an app with ten extensions is normal.

**Logs.** Set `LOG_LEVEL=DEBUG` to log every zsign line and API request; each job's log can also be
downloaded from its page. `LOG_FORMAT=json` produces one JSON object per line with a `job_id` field.
