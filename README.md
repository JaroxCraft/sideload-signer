# ![Sideload Signer — Self-hosted iOS app signing](docs/images/banner.svg)

<p align="center">
  <a href="https://github.com/JaroxCraft/sideload-signer/releases/latest"><img src="https://img.shields.io/github/v/release/JaroxCraft/sideload-signer?label=release&amp;logo=github&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white&amp;color=7846CE" alt="Latest release"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/actions/workflows/docker.yml?query=branch%3Amain"><img src="https://img.shields.io/github/actions/workflow/status/JaroxCraft/sideload-signer/docker.yml?branch=main&amp;label=build&amp;logo=githubactions&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white" alt="Build status on main"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/commits/main/"><img src="https://img.shields.io/github/last-commit/JaroxCraft/sideload-signer/main?logo=git&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white&amp;color=3054AA" alt="Last commit on main"></a>
  <a href="pyproject.toml"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FJaroxCraft%2Fsideload-signer%2Fmain%2Fpyproject.toml&amp;query=%24.project%5B%27requires-python%27%5D&amp;label=Python&amp;logo=python&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white&amp;color=3054AA" alt="Required Python version"></a>
  <br>
  <a href="#quick-start"><img src="https://img.shields.io/badge/Docker-Compose-3054AA?logo=docker&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white" alt="Docker Compose"></a>
  <a href="#your-first-install"><img src="https://img.shields.io/badge/iOS-Over%20the%20air-3054AA?logo=apple&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white" alt="iOS over the air"></a>
  <a href="docs/signing.md#why-bundle-ids-matter-for-push-notifications"><img src="https://img.shields.io/badge/Push-Notifications-3054AA?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0xMCAzYTIgMiAwIDAgMSA0IDBxNSAyIDUgOHYzbDMgNHYxSDJ2LTFsMy00di0zcTAtNiA1LThNOSAyMGg2YTMgMyAwIDAgMS02IDAiLz48L3N2Zz4%3D&amp;style=plastic&amp;labelColor=111F40" alt="Push notifications"></a>
  <a href="https://github.com/zhlynn/zsign"><img src="https://img.shields.io/badge/Signed%20by-zsign-3054AA?logo=github&amp;style=plastic&amp;labelColor=111F40&amp;logoColor=white" alt="Signed by zsign"></a>
</p>

<p align="center">
  <strong>Drop in an IPA. Scan the QR code. Tap Install.</strong><br>
  Sign iOS apps on your own server with your Apple Developer account.<br>
  No Mac, no cable, no weekly refresh.
</p>

<p align="center">
  <a href="#try-it-locally">Try it locally</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="docs/configuration.md">Configuration</a> ·
  <a href="docs/troubleshooting.md">Troubleshooting</a>
</p>

## Your first install

1. **Pick an IPA.** Drop it into your browser to see the app and its extensions. Take a look around before you sign.
2. **Make it yours.** Give it a new name or [swap the icon](docs/advanced-options.md). Keep **Notifications** selected for production push, then tap **Sign app**.
3. **Grab your iPhone.** Scan the QR code, tap **Install**, and confirm. Already on your phone? Just open the install link.

> [!TIP]
> **Miss the old version?** Open the library and pick a previous build. Each one has its own install link and expiry date.

## Try it locally

Curious what’s inside an IPA? Run this from the repository root with Docker Compose v2 and Linux containers.

```sh
docker compose up --build
```

Open [localhost:8790](http://127.0.0.1:8790) and sign in with `local-preview`.
You can inspect a real IPA and explore its settings without an Apple account. Signing is disabled in preview mode.

## Quick start

Ready to sign apps for your phone? Use the deployment file below.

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

Open your HTTPS URL, sign in with the web UI password, and [sign your first app](#your-first-install).

## Dig deeper

| I want to… | Where to go |
| --- | --- |
| Set upload limits or keep fewer builds | [Configuration](docs/configuration.md) |
| Change an icon or remove an extension | [Advanced options](docs/advanced-options.md) |
| Understand push notifications and app groups | [How signing works](docs/signing.md) |
| Figure out why a build failed | [Troubleshooting](docs/troubleshooting.md) |
| Explore the code or run tests | [Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) |

## Credits

Sideload Signer uses [zsign](https://github.com/zhlynn/zsign) to sign iOS apps and their extensions.

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
