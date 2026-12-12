# Sideload Signer

Self-hosted web service that re-signs iOS apps with **your own Apple Developer account** and
installs them on your iPhone over the air, **with the vendor's push notifications still working**.

Upload an IPA in the browser, tap **Install** on the iPhone. No Mac, no cable, no Apple ID login,
no weekly refresh.

- **Push notifications that work.** Apps keep their original bundle identifiers and are signed for
  the production push environment, so Instagram, TikTok, Spotify & co. still receive notifications.
- **Every extension, automatically.** Notification services, widgets, share sheets, Safari and
  ExtensionKit extensions each get their own App ID and Ad Hoc profile through the App Store Connect API.
- **Defaults that always work.** Broken or unsupported bundles (watch apps, App Clips, extensions
  without an executable, leftover FairPlay data, identifiers without the app prefix) are repaired or
  removed with a clear note instead of failing the install.
- **Simple by default:** after the upload you see the app with a few plain-language settings and one
  **Sign app** button; nothing happens before you confirm.
- **Advanced options when you want them:** display name, bundle ID, version, minimum iOS, custom icon,
  remove individual extensions, inject `.dylib`/`.deb` tweaks (also into extensions), remove injected
  libraries, Files-app sharing, remove device restrictions, compression level.
- **Everything visible.** Live upload speed and ETA, every pipeline stage with timings, bundle and
  provisioning tables, a verification report and a filterable, downloadable log.
- **Library with install links and QR codes**, the last builds of every app, icons, expiry dates.

## How it works

```
upload ─▶ unpack ─▶ inspect ─▶ prepare ─▶ provision ─▶ sign ─▶ verify ─▶ publish
                       │           │           │          │         │
                  bundles,     repairs &    App IDs,    patched   profile ↔
                  entitlements options      profiles    zsign     signature
```

1. **Inspect**: find the app and every nested bundle (`PlugIns/`, `Extensions/`, `Watch/`,
   `AppClips/`), read bundle IDs and the entitlements from the code signatures.
2. **Prepare**: apply repairs and the chosen options to the unpacked app.
3. **Provision**: for each bundle ensure an explicit App ID (`<bundle id>.<TEAMID>` for the app,
   `<app id>.<TEAMID>.<suffix>` for extensions – the same scheme Sideloadly uses, so existing IDs are
   reused), enable Push on the app and find or create an Ad Hoc profile with your Distribution
   certificate and all registered devices.
4. **Sign** with [zsign](https://github.com/zhlynn/zsign) plus a small patch (see below).
5. **Verify** every bundle: signature and embedded profile agree, the App ID belongs to the bundle,
   the app has production push. Failing extensions are removed and the app is signed again.
6. **Publish** the build with an `itms-services://` install link, a public install page and a QR code.

### Why push notifications usually break

A vendor's server addresses push notifications to the app's bundle identifier and only uses Apple's
production push servers. Re-signing tools that rename the bundle ID, or that sign with a free or
Development certificate (`aps-environment = development`), therefore never receive them. Sideload
Signer keeps the identifiers and signs with an Ad Hoc profile for an App ID that has Push enabled.

### App groups

The App Store Connect API can enable the *App Groups* capability but cannot assign a group to an App
ID ([Apple forum](https://developer.apple.com/forums/thread/861132)). When a new app or extension
needs a group, the job shows a warning with a direct link to the developer portal; assign the group
there once and sign again.

Tweaks like *zxPluginsInject* redirect every app-group access into the **first** group of each
process's entitlements. Apple returns a profile's groups in arbitrary order, so Sideload Signer picks
the group most bundles share and the patched zsign puts it first everywhere. Without this, for example,
Instagram's notification previews stay empty.

## Quick start

Requirements: a paid Apple Developer account, an **Apple Distribution** certificate, at least one
registered device, and a hostname with a **trusted HTTPS certificate** (iOS refuses OTA installs
otherwise; a reverse proxy with Let's Encrypt is fine).

1. Export the certificate and its private key as `.p12`. With OpenSSL 3 use the legacy algorithms,
   which iOS tooling expects:
   `openssl pkcs12 -export -legacy -inkey key.pem -in cert.pem -out distribution.p12`
2. Create an App Store Connect API **team key** with the role *Admin* (Users and Access →
   Integrations → App Store Connect API). Only Admin keys can create distribution profiles.
3. Put the files into `./secrets/` and start the container with
   [`compose.example.yaml`](compose.example.yaml).

## Configuration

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

The install endpoints under `/i/<token>/` need no login because iOS downloads them itself; the
random token per build is the secret. Run the service on a private network or behind a VPN.

## zsign patch

[`zsign/sideloadly-appids-and-app-groups.patch`](zsign/sideloadly-appids-and-app-groups.patch) is
applied to a pinned zsign commit during the Docker build:

- `bundle.cpp`: upstream assigns a profile to an extension only when the profile's App ID ends with
  the extension's bundle ID. Sideloadly-style IDs put the team in the middle
  (`TEAM.com.app.TEAM.ext`), so the match also compares after removing the team segments.
- `openssl.cpp`: `ZSIGN_PRIMARY_GROUP_PREFIX` moves the matching app group to the front of every
  bundle's entitlements.

## Documentation

- [Architecture](docs/architecture.md) – modules, data flow, persistence
- [Advanced options](docs/advanced-options.md) – what every option does and when to use it
- [Troubleshooting](docs/troubleshooting.md) – common errors and their causes
- [Contributing](CONTRIBUTING.md) – development setup, tests, conventions

## Development

With Docker Compose v2 and Linux containers, run `docker compose up --build` from the repository
root. Open http://127.0.0.1:8790 and use `local-preview`. No host Python, zsign or Apple account
is required. Upload a real IPA and inspect its settings; signing is disabled. Source edits reload
automatically. See [Contributing](CONTRIBUTING.md) for tests and opt-in signing.

## Image channels

`ghcr.io/jaroxcraft/sideload-signer:edge` follows main. `latest` follows stable releases only.
[Release Please](https://github.com/googleapis/release-please-action) opens a release PR based on
Conventional Commits. Merging it creates the GitHub release and tag. For example, `v2.3.1` publishes
`2.3.1`, `2.3`, `2` and `latest` via [Docker Metadata Action](https://github.com/docker/metadata-action).
Set `SIGNER_VERSION` in the deployment environment to pin a published version.
The example deployment uses `latest`; the development compose file never pulls that image.

## Credits

The web interface was redesigned with the passes of [unslop](https://github.com/heydamir/unslop) by
Damir Sokolovsky ([@heydamir](https://x.com/heydamir)), licensed under CC BY 4.0. Icons are from
[Lucide](https://lucide.dev) (ISC license).

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
