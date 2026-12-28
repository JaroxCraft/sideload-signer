# ![Sideload Signer — Self-hosted iOS app signing](.github/banner.png)

<p align="center">
  <a href="https://github.com/JaroxCraft/sideload-signer/releases/latest"><img src="https://img.shields.io/github/v/release/JaroxCraft/sideload-signer?label=release&amp;logo=github&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white&amp;color=FF6A2B" alt="Latest release"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/actions/workflows/docker.yml?query=branch%3Amain"><img src="https://img.shields.io/github/actions/workflow/status/JaroxCraft/sideload-signer/docker.yml?branch=main&amp;label=build&amp;logo=githubactions&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Build status on main"></a>
  <a href="https://github.com/JaroxCraft/sideload-signer/commits/main/"><img src="https://img.shields.io/github/last-commit/JaroxCraft/sideload-signer/main?logo=git&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white&amp;color=FF6A2B" alt="Last commit on main"></a>
  <br>
  <a href="#quick-start"><img src="https://img.shields.io/badge/Docker-Compose-FF6A2B?logo=docker&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Docker Compose"></a>
  <a href="#your-first-install"><img src="https://img.shields.io/badge/iOS-Over%20the%20air-FF6A2B?logo=apple&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="iOS over the air"></a>
  <a href="https://sideload.jarox.dev/docs/signing/#bundle-ids-and-push-notifications"><img src="https://img.shields.io/badge/Push-Notifications-FF6A2B?logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0xMCAzYTIgMiAwIDAgMSA0IDBxNSAyIDUgOHYzbDMgNHYxSDJ2LTFsMy00di0zcTAtNiA1LThNOSAyMGg2YTMgMyAwIDAgMS02IDAiLz48L3N2Zz4%3D&amp;style=plastic&amp;labelColor=171717" alt="Push notifications"></a>
  <a href="https://sideload.jarox.dev/docs/architecture/"><img src="https://img.shields.io/badge/Written%20in-Rust-FF6A2B?logo=rust&amp;style=plastic&amp;labelColor=171717&amp;logoColor=white" alt="Written in Rust"></a>
</p>

<p align="center">
  <strong>Drop in an IPA. Scan the QR code. Tap Install.</strong><br>
  Sign iOS apps on your own server with your Apple Developer account.<br>
  No Mac, no cable, no weekly refresh.
</p>

<p align="center">
  <a href="#try-it-locally">Try it locally</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="https://sideload.jarox.dev/docs/">Documentation</a> ·
  <a href="https://sideload.jarox.dev/docs/troubleshooting/">Troubleshooting</a>
</p>

## Your first install

1. **Pick an IPA.** Drop it anywhere on the page. You can switch pages while it uploads. After a full refresh, choose the same file to resume.
2. **Make it yours.** Give it a new name or [swap the icon](https://sideload.jarox.dev/docs/signing-options/). Keep **Notifications** selected for production push, then press **Sign**.
3. **Grab your iPhone.** Scan the QR code, tap **Install**, and confirm. Already on your phone? Just open the install link.

> [!TIP]
> **Miss the old version?** Open the app and pick an earlier version. Each one has its own install link and expiry date.

## Try it locally

Curious what’s inside an IPA? With Git, GNU Make and Docker Compose v2 using Linux containers,
run this from the repository root. The first start compiles everything and takes a few minutes.

```sh
make dev
```

When the stack is ready, `make dev` prints its address. Open it
(default [localhost:8790](http://127.0.0.1:8790)) and choose a password. Without an Apple account you can inspect IPAs. Add credentials
in **Settings** to enable signing in the same container. Use `make stop` to shut down the local stack.

## Quick start

You need a **paid Apple Developer account**, an x86-64 or 64-bit ARM server with Docker Compose and an **HTTPS address**
your iPhone trusts.

1. Save [compose.yaml](compose.yaml) in an empty folder on your server and start the service.

   ```sh
   docker compose up -d --wait
   ```

2. Open `http://<your server>:8000` and choose a password.
3. Follow the setup on the start page. It connects your Apple account, creates the certificate, registers
   your iPhone and sets the address. Then sign your first app.

Every step links to its explanation in [the setup guide](https://sideload.jarox.dev/docs/setup/).

> [!IMPORTANT]
> The first address is not encrypted. On a network you don’t fully trust, [use HTTPS or an SSH tunnel](https://sideload.jarox.dev/docs/install/#on-a-network-you-dont-trust)
> before you enter a password or upload keys.
>
> Keep the service on a private network or behind a VPN. iOS downloads builds without logging in,
> so anyone with a build’s install link can download it. Treat the link and QR code as secrets.

## Documentation

Read the full documentation at **[sideload.jarox.dev](https://sideload.jarox.dev/docs/)**. Its source is in [website/](website/src/content/docs).

## Credits

The signature layout follows [zsign](https://github.com/zhlynn/zsign), which signed the apps in
versions 1 to 3.

## Disclaimer

Only sign apps you are allowed to modify and install. This project is not affiliated with Apple.
