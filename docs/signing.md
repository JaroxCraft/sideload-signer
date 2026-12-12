# How signing works

## Inspection, repairs, provisioning, and verification

1. **Inspect**: find the app and every nested bundle (`PlugIns/`, `Extensions/`, `Watch/`,
   `AppClips/`), read bundle IDs and the entitlements from the code signatures.
2. **Prepare**: apply your settings and report any repairs or removals, including unsupported
   watch apps, App Clips, and extensions missing an executable.
3. **Provision**: for each bundle ensure an explicit App ID (`<bundle id>.<TEAMID>` for the app,
   `<app id>.<TEAMID>.<suffix>` for extensions – the same scheme Sideloadly uses, so existing IDs are
   reused), enable Push on the app and find or create an Ad Hoc profile with your Distribution
   certificate and all registered devices.
4. **Sign** with [zsign](https://github.com/zhlynn/zsign) plus a small patch (see below).
5. **Verify** every bundle: signature and embedded profile agree, the App ID belongs to the bundle,
   the app has production push. Failing extensions are removed and the app is signed again.
6. **Publish** the build with an `itms-services://` install link, a public install page and a QR code.

## Why bundle IDs matter for push notifications

A vendor's server addresses push notifications to the app's bundle identifier and only uses Apple's
production push servers. Re-signing tools that rename the bundle ID, or that sign with a free or
Development certificate (`aps-environment = development`), therefore never receive them. Sideload
Signer keeps the identifiers and signs with an Ad Hoc profile for an App ID that has Push enabled.

## When to assign app groups manually

The App Store Connect API can enable the *App Groups* capability but cannot assign a group to an App
ID ([Apple forum](https://developer.apple.com/forums/thread/861132)). When a new app or extension
needs a group, the job shows a warning with a direct link to the developer portal. Assign the group
there once and sign again.

Tweaks like *zxPluginsInject* redirect every app-group access into the **first** group of each
process's entitlements. Apple returns a profile's groups in arbitrary order, so Sideload Signer picks
the group most bundles share and the patched zsign puts it first everywhere. Without this, for example,
Instagram's notification previews stay empty.

## Changes to zsign

[`zsign/sideloadly-appids-and-app-groups.patch`](../zsign/sideloadly-appids-and-app-groups.patch) is
applied during the Docker build to the zsign commit pinned by the `zsign/upstream` submodule.
Dependabot proposes each new upstream commit as a pull request; CI then checks that the patch still
applies and zsign builds.

- `bundle.cpp`: upstream assigns a profile to an extension only when the profile's App ID ends with
  the extension's bundle ID. Sideloadly-style IDs put the team in the middle
  (`TEAM.com.app.TEAM.ext`), so the match also compares after removing the team segments.
- `openssl.cpp`: `ZSIGN_PRIMARY_GROUP_PREFIX` moves the matching app group to the front of every
  bundle's entitlements.
