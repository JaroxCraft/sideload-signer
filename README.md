# ![Sideload Signer — Self-hosted iOS app signing](docs/images/banner.svg)

Sign an IPA in your browser with your own Apple Developer account, then install it on your
iPhone over Wi-Fi or mobile data. No Mac, cable, or weekly refresh required.

[Quick start](#quick-start) · [Configuration](#configuration) · [Advanced options](docs/advanced-options.md) · [Troubleshooting](docs/troubleshooting.md)

## From IPA to iPhone

1. **Upload** an IPA to inspect the app and its extensions. Nothing changes until you confirm.
2. **Sign** with **Notifications** selected to keep the original bundle ID and use production push.
   Each supported extension gets its own App ID and provisioning profile.
3. **Install** from the link on your iPhone, or scan the QR code on your computer.
   Tap **Install** again when iOS asks you to confirm.

The library keeps previous builds, install links, and expiry dates. Each job includes live progress,
a verification report, and downloadable logs.

See [Advanced options](docs/advanced-options.md) to change the app icon, manage extensions, or add tweaks.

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

If you have PEM files, export the certificate and key with OpenSSL 3.

```sh
openssl pkcs12 -export -legacy -inkey key.pem -in cert.pem -out distribution.p12
```

### 2. Start the service

In [compose.example.yaml](compose.example.yaml), set `PUBLIC_URL`, `ASC_KEY_ID`, and
`ASC_ISSUER_ID`. Point your HTTPS reverse proxy at port `8000`, then run the following
from the directory containing the file.

```sh
docker compose -f compose.example.yaml up -d
```

Open your HTTPS URL, sign in with the web UI password, and choose an IPA.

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

The example deployment uses `latest` for stable releases. Set `SIGNER_VERSION` to a published
version to pin it, or use `edge` to follow `main`.

## Documentation

- [How signing works](docs/signing.md) – provisioning, verification, push notifications, and app groups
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

Sideload Signer uses [zsign](https://github.com/zhlynn/zsign) to sign iOS apps and their extensions.

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
