---
title: Install Sideload Signer
description: Start one container. The setup in your browser does the rest.
---

## Start the container

Create an empty folder on your server and run:

```sh
curl -LO https://raw.githubusercontent.com/JaroxCraft/sideload-signer/main/compose.yaml
docker compose up -d --wait
```

Everything is stored in the `data` folder next to `compose.yaml`.

## Open it in your browser

Open `http://<your server>:8000` and choose a password. The start page then leads you through the setup:

1. **Connect your Apple account.** Upload a team key from App Store Connect. The page shows where to get it.
2. **Get a certificate.** Press a button and Sideload Signer creates one in your account. You can also upload your own.
3. **Register your iPhone,** if your account doesn't know it yet.
4. **Set the address.** Your iPhone needs an HTTPS address to install apps. [Set up HTTPS](/docs/https/) shows the easiest options. Open the page at the new address, log in and confirm it.
5. **Sign your first app.**

You can stop at any time and continue later.

:::caution
Open the page right after you start the container. Until a password is set, anyone who can reach the server can choose it. Keep the service on your private network or behind a VPN, also later. See [Security](/docs/security/).
:::

Next, [sign your first app](/docs/first-app/).

## If it asks for a setup code

An instance that already holds credentials or apps, but has no password, asks for a one-time code. This happens after you [reset the password](/docs/configuration/#reset-a-forgotten-password). Read the code on your server:

```sh
docker compose exec -u app sideload-signer cat /data/private/setup-code
```

In the web console of a Docker manager, run `start cat /data/private/setup-code` instead.
