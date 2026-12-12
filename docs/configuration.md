# Configuration

Set these values in [compose.example.yaml](../compose.example.yaml). For passwords, use the `_FILE` variables to read from mounted secrets.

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
