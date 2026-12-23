# Configuration

Start [compose.yaml](../compose.yaml) with `docker compose up -d`. All environment variables are optional.
On first launch, run `docker compose exec -u app sideload-signer cat /data/private/setup-code`
or use `start cat /data/private/setup-code` in the web console of a Docker manager. Enter the code
in the browser to set your permanent password. Restarting before setup replaces the code.
The service deletes the code once a login password is configured.

**Settings** accepts the certificate and team key, their IDs and passwords, the public URL,
build limits, compression level and session lifetime. Blank password fields keep the previous
values. Complete or cancel pending jobs before saving. Changes apply immediately.
Use its **Status** tab to verify Apple access after saving. Removing credentials disables new signing
and leaves existing install links intact.

Compose mounts `./data/` from the stack directory at `/data`. Back up this folder
alongside the Compose file. The single container starts by assigning a root-owned
`/data` folder to UID 1000, then drops privileges before starting the signer. It leaves files
inside the folder untouched. If another UID owns the folder, ensure UID 1000 has write access.

The service stores credentials in `./data/private/`. The login password is hashed.
The signing key and certificate password must remain readable by the service. Protect the
folder and backups, and use HTTPS. The data survives `docker compose down`.

For automated deployments, set any of the following environment variables on the service.
They take precedence and lock the corresponding controls. Removing an override restores the
saved value. Existing file mounts and password `_FILE` variables remain supported.

| Variable | Default | Meaning |
|---|---|---|
| `PUBLIC_URL` | `http://localhost:8000` | HTTPS base URL the iPhone uses |
| `CERT_P12` | – | Path to the Apple Distribution certificate (`.p12`) |
| `CERT_P12_PASSWORD` / `_FILE` | – | Its password |
| `ASC_KEY_ID`, `ASC_ISSUER_ID` | – | App Store Connect API key ID and issuer ID |
| `ASC_KEY_FILE` | – | Path to the API key (`AuthKey_XXXX.p8`) |
| `APP_PASSWORD` / `_FILE` | – | Password for the web UI (min. 8 characters) |
| `DATA_DIR` | `/data` | Signed apps, jobs, profile cache, work folders |
| `KEEP_BUILDS` | `-1` | Signed builds kept per app; `-1` keeps all (only the newest also keeps its source IPA) |
| `MAX_UPLOAD_MB` | `4096` | Upload size limit |
| `ZIP_LEVEL` | `6` | Default compression of signed IPAs (0–9). Up to 6, files that are already compressed are reused, which is fastest. From 7 on, everything is compressed again |
| `LOG_LEVEL` | `INFO` | `DEBUG` logs every request to Apple |
| `LOG_FORMAT` | `text` | `json` for one JSON object per line |
| `COOKIE_SECURE` | automatic | Secure cookies for HTTPS requests or an HTTPS public URL |
| `SESSION_DAYS` | `30` | Login lifetime |
| `TRUSTED_PROXIES` | – | Addresses or ranges of your reverse proxies, such as `172.16.0.0/12,10.0.0.5`. Only their `X-Forwarded-For` and `X-Forwarded-Proto` headers are believed. Without it, failed logins are logged with the proxy's address |
| `HOST`, `PORT` | `0.0.0.0`, `8000` | Address the service listens on |

The default deployment uses `latest` for stable releases. Set `SIGNER_VERSION` to a published
version to pin it, or use `edge` to follow `main`. Pull requests have test images such as `pr-32`;
give those their own data folder.
