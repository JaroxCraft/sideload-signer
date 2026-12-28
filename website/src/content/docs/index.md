---
title: Overview
slug: docs
description: What Sideload Signer does, what you need, and where to start.
---

Sideload Signer is a web app for your own server. You upload an IPA, it signs the app with your Apple Developer account, and you install it on your iPhone by scanning a QR code.

Signed apps usually stay valid for a year. You don't need a Mac, installing works without a cable, and there is no weekly refresh.

## What you need

- **A paid Apple Developer account.** It costs 99 US dollars a year, or the local price. Free accounts don't work, because they have no access to the API and the certificate type used here.
- **An iPhone or iPad.** You register it with Apple during the setup. Up to 100 of each fit into a membership year.
- **A computer and a cable, once,** if your device is not registered with Apple yet. A Mac or a Windows PC shows you [its UDID](/docs/setup/#register-your-iphone).
- **A server that stays on,** x86-64 or 64-bit ARM, with Docker Compose. An old PC, a Raspberry Pi or a small rented server is enough.
- **An HTTPS address** your iPhone trusts. iOS refuses to install apps without one. [With Tailscale](/docs/https/#tailscale) you get one without a domain.

## Set it up

1. [Install Sideload Signer](/docs/install/). You start one container and choose a password.
2. [Follow the setup](/docs/setup/) in the app. It connects your Apple account and iPhone.
3. [Sign your first app](/docs/first-app/).

:::note
Only sign apps you are allowed to modify and install. Sideload Signer is not affiliated with Apple.
:::
