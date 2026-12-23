---
title: Overview
description: What Sideload Signer does, what you need, and where to start.
---

Sideload Signer is a web app for your own server. You upload an IPA, it signs the app with your Apple Developer account, and you install it on your iPhone by scanning a QR code.

Signed apps usually stay valid for a year. You don't need a Mac or a cable, and there is no weekly refresh.

## What you need

- **A paid Apple Developer account.** Free accounts don't work, because they have no access to the API and the certificate type used here.
- **An iPhone or iPad** registered in that account.
- **An x86-64 server** with Docker Compose. A home server or a small VM is enough.
- **An HTTPS address** your iPhone trusts. iOS refuses to install apps without one.

## Set it up

1. [Install Sideload Signer](/docs/install/). You start one container and choose a password.
2. [Follow the setup](/docs/setup/) in the app. It connects your Apple account and iPhone.
3. [Sign your first app](/docs/first-app/).

:::note
Only sign apps you are allowed to modify and install. Sideload Signer is not affiliated with Apple.
:::
