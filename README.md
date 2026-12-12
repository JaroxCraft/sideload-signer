# ![Sideload Signer — Self-hosted iOS app signing](docs/images/banner.svg)

Sign an IPA in your browser with your own Apple Developer account, then install it on your
iPhone over Wi-Fi or mobile data. No Mac, cable, or weekly refresh required.

[Quick start](#quick-start) · [Configuration](#configuration) · [Advanced options](docs/advanced-options.md) · [Troubleshooting](docs/troubleshooting.md)

## From IPA to iPhone

![Illustrated signing flow for a sample app. Choose IPA, review Notifications, select Sign app, then Install.](docs/images/signing-flow.svg)

1. **Upload** an IPA to inspect the app and its extensions. Nothing changes until you confirm.
2. **Sign** with **Notifications** selected to keep the original bundle ID and use production push.
   Each supported extension gets its own App ID and provisioning profile.
3. **Install** from the link on your iPhone, or scan the QR code on your computer.
   Tap **Install** again when iOS asks you to confirm.

The library keeps previous builds, install links, and expiry dates. Each job includes live progress,
a verification report, and downloadable logs.

<details>
<summary>What can I customize before signing?</summary>

Change the name, icon, bundle ID, version, or minimum iOS version. You can also remove extensions,
manage injected libraries and tweaks, enable Files sharing, adjust device restrictions, and choose
a compression level. See [Advanced options](docs/advanced-options.md) for trade-offs.

</details>

## Quick start

You'll need Docker Compose, a **paid Apple Developer account**, an Apple Distribution certificate
with its private key, a registered iPhone, and a hostname with **trusted HTTPS**.

> [!IMPORTANT]
> Keep the service on a private network or behind a VPN. iOS downloads builds without logging in,
> so anyone with a build’s install link can download it. Treat the link and QR code as secrets.

### 1. Prepare your credentials

Create an App Store Connect **team key** with the **Admin** role under **Users and Access →
Integrations → App Store Connect API**. Save the key ID and issuer ID for the next step.

Put these files in `./secrets/` alongside the Compose file.

| File | Contents |
| --- | --- |
| `distribution.p12` | Apple Distribution certificate and private key |
| `p12-password.txt` | Password for the certificate export |
| `AuthKey.p8` | Downloaded App Store Connect team key |
| `app-password.txt` | Web UI password, at least 8 characters |

<details>
<summary>Export a certificate with OpenSSL 3</summary>

```sh
openssl pkcs12 -export -legacy -inkey key.pem -in cert.pem -out distribution.p12
```

</details>

### 2. Start the service

In [compose.example.yaml](compose.example.yaml), set `PUBLIC_URL`, `ASC_KEY_ID`, and
`ASC_ISSUER_ID`. Point your HTTPS reverse proxy at port `8000`, then run the following
from the directory containing the file.

```sh
docker compose -f compose.example.yaml up -d
```

Open your HTTPS URL, sign in with the web UI password, and choose an IPA.

## Configuration

<details>
<summary>Environment variables and defaults</summary>

| Variable | Default | Meaning |
|---|---|---|
| `PUBLIC_URL` | – | HTTPS base URL the iPhone uses |
| `CERT_P12` | – | Path to the Apple Distribution certificate (`.p12`) |
| `CERT_P12_PASSWORD` / `_FILE` | – | Its password |
| `ASC_KEY_ID`, `ASC_ISSUER_ID` | – | App Store Connect API key ID and issuer ID |
| `ASC_KEY_FILE` | – | Path to the API key (`AuthKey_XXXX.p8`) |
| `APP_PASSWORD` / `_FILE` | – | Password for the web UI (min. 8 characters) |
| `DATA_DIR` | `/data` | Signed apps, jobs, profile cache, work folders |
| `KEEP_BUILDS` | `-1` | Signed builds kept per app; `-1` keeps all (only the newest also keeps its source IPA) |
| `MAX_UPLOAD_MB` | `4096` | Upload size limit |
| `ZIP_LEVEL` | `6` | Default compression of signed IPAs (0–9) |
| `LOG_LEVEL` | `INFO` | `DEBUG` logs every zsign line and API call |
| `LOG_FORMAT` | `text` | `json` for one JSON object per line |
| `COOKIE_SECURE` | `1` | Set to `0` only for local testing over plain HTTP |
| `SESSION_DAYS` | `30` | Login lifetime |

</details>

<details>
<summary>Container tags and version pinning</summary>

`ghcr.io/jaroxcraft/sideload-signer:edge` follows main. `latest` follows stable releases only.
[Release Please](https://github.com/googleapis/release-please-action) opens a release PR based on
Conventional Commits. Merging it creates the GitHub release and tag. For example, `v2.3.1` publishes
`2.3.1`, `2.3`, `2` and `latest` via [Docker Metadata Action](https://github.com/docker/metadata-action).
Set `SIGNER_VERSION` in the deployment environment to pin a published version.
The example deployment uses `latest`; the development compose file never pulls that image.

</details>

## How it works

<details>
<summary>Inspection, repairs, provisioning, and verification</summary>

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

</details>

<details>
<summary>Why bundle IDs matter for push notifications</summary>

A vendor's server addresses push notifications to the app's bundle identifier and only uses Apple's
production push servers. Re-signing tools that rename the bundle ID, or that sign with a free or
Development certificate (`aps-environment = development`), therefore never receive them. Sideload
Signer keeps the identifiers and signs with an Ad Hoc profile for an App ID that has Push enabled.

</details>

<details>
<summary>When to assign app groups manually</summary>

The App Store Connect API can enable the *App Groups* capability but cannot assign a group to an App
ID ([Apple forum](https://developer.apple.com/forums/thread/861132)). When a new app or extension
needs a group, the job shows a warning with a direct link to the developer portal. Assign the group
there once and sign again.

Tweaks like *zxPluginsInject* redirect every app-group access into the **first** group of each
process's entitlements. Apple returns a profile's groups in arbitrary order, so Sideload Signer picks
the group most bundles share and the patched zsign puts it first everywhere. Without this, for example,
Instagram's notification previews stay empty.

</details>

<details>
<summary>Changes to zsign</summary>

[`zsign/sideloadly-appids-and-app-groups.patch`](zsign/sideloadly-appids-and-app-groups.patch) is
applied to a pinned zsign commit during the Docker build.

- `bundle.cpp`: upstream assigns a profile to an extension only when the profile's App ID ends with
  the extension's bundle ID. Sideloadly-style IDs put the team in the middle
  (`TEAM.com.app.TEAM.ext`), so the match also compares after removing the team segments.
- `openssl.cpp`: `ZSIGN_PRIMARY_GROUP_PREFIX` moves the matching app group to the front of every
  bundle's entitlements.

</details>

## Documentation

- [Architecture](docs/architecture.md) – modules, data flow, persistence
- [Advanced options](docs/advanced-options.md) – what every option does and when to use it
- [Troubleshooting](docs/troubleshooting.md) – common errors and their causes
- [Contributing](CONTRIBUTING.md) – development setup, tests, conventions

## Development

With Docker Compose v2 and Linux containers, run `docker compose up --build` from the repository
root. Open http://127.0.0.1:8790 and use `local-preview`. No host Python, zsign or Apple account
is required. Upload a real IPA and inspect its settings. Signing is disabled. Source edits reload
automatically. See [Contributing](CONTRIBUTING.md) for tests and opt-in signing.

## Credits

The web interface was redesigned with the passes of [unslop](https://github.com/heydamir/unslop) by
Damir Sokolovsky ([@heydamir](https://x.com/heydamir)), licensed under CC BY 4.0. Icons are from
[Lucide](https://lucide.dev) (ISC license).

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
