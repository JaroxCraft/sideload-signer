# sideload-signer

Small self-hosted web service that re-signs iOS apps (IPAs) with your own Apple Developer
account so that the vendor's **push notifications keep working**, and installs them on your
iPhone over the air. Upload an IPA in the browser, tap *Installieren* on the iPhone. No Mac,
no Sideloadly, no browser session in the Apple portal.

The UI is German; code and docs are English.

## Why

Push notifications of apps like Instagram or TikTok only reach a re-signed app if

1. the app keeps its **original bundle ID** in `Info.plist` (the vendor's server addresses it), and
2. the signature carries `aps-environment = production`, which only a **Distribution (Ad Hoc)
   profile** for an explicit App ID with Push gives you.

Sideloadly with an Apple ID signs with a Development certificate, so pushes never arrive.
Every app extension (notification service, widgets, share, ...) also needs its own profile,
otherwise iOS refuses to install the app.

## What it does per upload

1. Reads the IPA: main app and every extension (`PlugIns/`, `Extensions/`), their bundle IDs
   and the entitlements of the input signature.
2. Uses the **App Store Connect API** to make sure an explicit App ID exists for every bundle
   (`<orig>.<TEAMID>` / `<orig>.<TEAMID>.<ext>`, the same scheme Sideloadly uses, so existing
   IDs are reused), Push is enabled on the app, and an active **Ad Hoc profile** with your
   Distribution certificate and all registered devices exists. Missing pieces are created,
   outdated profiles created by this tool are replaced.
3. Signs with a patched [zsign](https://github.com/zhlynn/zsign) (see below), keeping all
   `Info.plist` bundle IDs unchanged.
4. Verifies the result: every bundle has a matching profile, the app has production push, and
   all bundles share the same first app group.
5. Keeps the last two builds per app and serves an `itms-services://` install link.

### App groups (manual step for new apps)

The App Store Connect API can enable the *App Groups* capability but cannot assign a group to
an App ID ([Apple forum](https://developer.apple.com/forums/thread/861132)). For App IDs that
already have groups (e.g. created by Sideloadly) nothing is needed. For a new app or a new
extension that uses app groups, the job shows a warning with the portal link; assign the group
there once and upload again.

Tweaks such as RyukGram inject `zxPluginsInject`, which redirects every app-group access into
the *first* group of the bundle's own entitlements. Apple returns the groups of a profile in
arbitrary order, so the service picks one group (`group.<bundle id>.*`, else one shared by all
bundles) and the patched zsign moves it to the front for every bundle. Without that, e.g. the
Instagram notification preview stays empty.

## zsign patch

`zsign/sideloadly-appids-and-app-groups.patch` (applied in the Docker build on a pinned commit):

- `bundle.cpp`: upstream only assigns a profile to an extension when the profile's App ID ends
  with the extension's bundle ID. Sideloadly-style IDs put the team in the middle
  (`TEAM.com.app.TEAM.ext`), so the match also compares after removing the team segments.
- `openssl.cpp`: `ZSIGN_PRIMARY_GROUP_PREFIX` moves the matching app group to the front of the
  entitlements of every bundle.

## Configuration

| Variable | Meaning |
|---|---|
| `PUBLIC_URL` | HTTPS base URL the iPhone uses (OTA installs require a trusted certificate) |
| `CERT_P12`, `CERT_P12_PASSWORD_FILE` | Apple Distribution certificate + key as `.p12` (legacy encryption) and its password |
| `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_FILE` | App Store Connect API team key (role Admin, needed to create profiles) |
| `APP_PASSWORD_FILE` | Password for the web UI |
| `DATA_DIR` | Signed apps and cached profiles (default `/data`) |
| `COOKIE_SECURE` | Set to `0` only for local testing over plain HTTP |

See `compose.example.yaml`. The install endpoints under `/i/<token>/` need no login because
iOS downloads them itself; the random token is the secret. Keep the service private (LAN/VPN).

Create the `.p12` with `openssl pkcs12 -export -legacy ...`: iOS and older tools cannot read
OpenSSL 3's default AES-256 encryption.

## Development

```sh
python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
# zsign with the patch applied must be on PATH or in $ZSIGN
COOKIE_SECURE=0 PUBLIC_URL=http://127.0.0.1:8790 ... .venv/bin/python -m uvicorn app.main:app --port 8790
```
