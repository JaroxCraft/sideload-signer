---
title: Configuration
slug: docs/configuration
description: Settings, environment variables and how to reset the password.
---

Most people only need the **Settings** page. Changes apply immediately. Sign or discard open apps before you save.

## Environment variables

You can also configure the service with environment variables, for example for an automated deployment. A variable wins over the saved setting and locks its field in **Settings**. Remove it to get the saved value back.

```yaml title="compose.yaml"
services:
  sideload-signer:
    environment:
      PUBLIC_URL: https://signer.example.com
      KEEP_BUILDS: "3"
```

Run `docker compose up -d` after each change.

### General

| Variable | Default | Meaning |
| --- | --- | --- |
| `PUBLIC_URL` | `http://localhost:8000` | HTTPS address your iPhone uses |
| `KEEP_BUILDS` | `-1` | Versions kept per app. `-1` keeps all |
| `MAX_UPLOAD_MB` | `4000` | Largest allowed IPA in MB |
| `ZIP_LEVEL` | `6` | Default compression, from `0` (none) to `9` (smallest). From `7` on, signing takes much longer |
| `DATA_DIR` | `/data` | Where everything is stored |

### Login and network

| Variable | Default | Meaning |
| --- | --- | --- |
| `APP_PASSWORD` | – | Login password, at least 8 characters |
| `SESSION_DAYS` | `30` | Days a browser stays logged in |
| `COOKIE_SECURE` | automatic | Send the login cookie over HTTPS only. On when the address uses HTTPS |
| `TRUSTED_PROXIES` | – | Addresses of your reverse proxies, see [Set up HTTPS](/docs/https/#see-real-addresses-in-the-log) |
| `HOST`, `PORT` | `0.0.0.0`, `8000` | Address the service listens on |

### Apple credentials

| Variable | Meaning |
| --- | --- |
| `CERT_P12` | Path to the `.p12` file inside the container |
| `CERT_P12_PASSWORD` | Password of the `.p12` file |
| `ASC_KEY_FILE` | Path to the `.p8` file inside the container |
| `ASC_KEY_ID` | Key ID |
| `ASC_ISSUER_ID` | Issuer ID |

Mounted files must be readable by user ID 1000.

### Logs

| Variable | Default | Meaning |
| --- | --- | --- |
| `LOG_LEVEL` | `INFO` | `DEBUG` also logs every request to Apple |
| `LOG_FORMAT` | `text` | `json` writes one JSON object per line |

## Docker secrets

To keep passwords out of `compose.yaml`, use `APP_PASSWORD_FILE` and `CERT_P12_PASSWORD_FILE`. Each takes the path of a file that contains the password.

## Reset a forgotten password

If the password is set outside of the app, change it there:

- **`APP_PASSWORD`:** change the variable, then run `docker compose up -d`.
- **`APP_PASSWORD_FILE`:** change the password in that file, then run `docker compose restart`.

Otherwise, follow these steps. They remove the login password and leave everything else as it is.

1. Clear the saved password and restart:

   ```sh
   docker compose exec -u app sideload-signer sed -i 's/"password_hash":"[^"]*"/"password_hash":""/' /data/private/settings.json
   docker compose restart
   ```

   If you changed `DATA_DIR`, use that path instead of `/data`, also in the next step.

2. [Read the setup code](/docs/install/#if-it-asks-for-a-setup-code) and choose a password.
