# ![Sideload Signer — Self-hosted iOS app signing](docs/images/banner.png)

<p align="center">
  <a href="https://github.com/JaroxCraft/sideload-signer/releases/latest"><img src="https://img.shields.io/github/v/release/JaroxCraft/sideload-signer?label=release&amp;logo=github&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white&amp;color=FF6A2B" alt="Latest release"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/actions/workflows/docker.yml?query=branch%3Amain"><img src="https://img.shields.io/github/actions/workflow/status/JaroxCraft/sideload-signer/docker.yml?branch=main&amp;label=build&amp;logo=githubactions&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Build status on main"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/commits/main/"><img src="https://img.shields.io/github/last-commit/JaroxCraft/sideload-signer/main?logo=git&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white&amp;color=FF6A2B" alt="Last commit on main"></a>
  <br>
  <a href="#quick-start"><img src="https://img.shields.io/badge/Docker-Compose-FF6A2B?logo=docker&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Docker Compose"></a>
  <a href="#your-first-install"><img src="https://img.shields.io/badge/iOS-Over%20the%20air-FF6A2B?logo=apple&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="iOS over the air"></a>
  <a href="docs/signing.md#why-bundle-ids-matter-for-push-notifications"><img src="https://img.shields.io/badge/Push-Notifications-FF6A2B?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0xMCAzYTIgMiAwIDAgMSA0IDBxNSAyIDUgOHYzbDMgNHYxSDJ2LTFsMy00di0zcTAtNiA1LThNOSAyMGg2YTMgMyAwIDAgMS02IDAiLz48L3N2Zz4%3D&amp;style=plastic&amp;labelColor=171717" alt="Push notifications"></a>
  <a href="docs/architecture.md"><img src="https://img.shields.io/badge/Written%20in-Rust-FF6A2B?logo=rust&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Written in Rust"></a>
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

1. **Pick an IPA.** Drop it anywhere on the page. You can switch pages while it uploads. After a full refresh, choose the same file to resume.
2. **Make it yours.** Give it a new name or [swap the icon](docs/advanced-options.md). Keep **Notifications** selected for production push, then press **Sign**.
3. **Grab your iPhone.** Scan the QR code, tap **Install**, and confirm. Already on your phone? Just open the install link.

> [!TIP]
> **Miss the old version?** Open the app and pick an earlier version. Each one has its own install link and expiry date.

## Try it locally

Curious what’s inside an IPA? With Git, GNU Make and Docker Compose v2 using Linux containers,
run this from the repository root. The first start compiles everything and takes a few minutes.

```sh
make dev
```

When the stack is ready, `make dev` prints the local URL. Use `make url` to print it again
or `make open` to open it in your default browser. You can also start and open the app
in one step with `make dev open`.

For your first login, run this command to display the one-time setup code.

```sh
make setup-code
```

Open the printed URL (default [localhost:8790](http://127.0.0.1:8790)) and use the setup code
to create your login. Without an Apple account you can inspect IPAs. Add credentials
in **Settings** to enable signing in the same container. Use `make stop` to shut down the local stack.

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

If you have PEM files, export the certificate and key with OpenSSL.

```sh
openssl pkcs12 -export -inkey key.pem -in cert.pem -out distribution.p12
```

### 2. Start the service

Save [compose.yaml](compose.yaml) in a directory and point your HTTPS reverse proxy at port 8000.

```sh
docker compose up -d --wait
docker compose exec -u app sideload-signer cat /data/private/setup-code
```

In the web console of a Docker manager, run `start cat /data/private/setup-code` instead.
Open your HTTPS URL and enter the code to create your login password.
In **Settings**, set the public HTTPS URL, upload the
`.p12` and enter its password, then upload the `.p8` and enter both IDs. Save and check
**Settings → Status** before you [sign your first app](#your-first-install).

All persistent data lives in `./data/` beside the Compose file. Protect this folder and its backups,
as it contains your credentials as well as your builds.
See [configuration](docs/configuration.md) for optional environment overrides.

## Dig deeper

| I want to… | Where to go |
| --- | --- |
| Set upload limits or keep fewer builds | [Configuration](docs/configuration.md) |
| Change an icon or remove an extension | [Advanced options](docs/advanced-options.md) |
| Understand push notifications and app groups | [How signing works](docs/signing.md) |
| Figure out why a build failed | [Troubleshooting](docs/troubleshooting.md) |
| Sign from scripts and other programs | [API](docs/api.md) |
| Explore the code or run tests | [Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) |

## Credits

The signature layout follows [zsign](https://github.com/zhlynn/zsign), which signed the apps in
versions 1 to 3.

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
