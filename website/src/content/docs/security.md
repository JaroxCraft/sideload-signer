---
title: Security
slug: docs/security
description: What to protect, which addresses are public and how to run Sideload Signer safely.
---

Sideload Signer holds your certificate and an Admin key for your developer account. Anyone who can log in can sign apps in your name.

## Run it safely

- Keep it on a private network, behind a VPN or behind a login proxy. It is not made for the open internet.
- Choose a password right after you start the container. Until then, the first visitor can do it. Once credentials or apps are stored, setting a new password needs a code from the server.
- Use HTTPS for everything after that. Set it up before you add your credentials if others share your network.
- Protect the `data` folder and its backups. The login password is stored as a hash, but the certificate and its password must stay readable for the service.

## API token

A [token](/docs/api/) can sign and delete apps, but it can't change settings or read your credentials. Changing the login password does not revoke it. Replace or remove it in **Settings → Access**.

## Install links are public

iOS can't log in while it installs an app. Everything under `/i/` therefore works without a password.

Each build has its own long random link. Anyone who has the link and can reach your server can download that IPA, so treat links and QR codes like passwords. Delete a build to disable its link.

Downloading is not the same as installing. The app only runs on devices registered in your account.

## If your credentials leak

1. Revoke the team key in [App Store Connect](https://appstoreconnect.apple.com/access/integrations/api).
2. Revoke the certificate in the [developer portal](https://developer.apple.com/account/resources/certificates/list). Apps signed with it stop working.
3. Remove both in **Settings → Signing**, [add new ones](/docs/apple-credentials/) and sign your apps again.

## Report a vulnerability

Please report it privately through [GitHub security advisories](https://github.com/JaroxCraft/sideload-signer/security/advisories/new).
