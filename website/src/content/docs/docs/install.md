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

Open `http://<your server>:8000` and choose a password.

:::caution
Open the page right after you start the container. Until a password is set, anyone who can reach the server can choose it. Keep the service on your private network or behind a VPN, also later. See [Security](/docs/security/).
:::

The start page now leads you through the rest: your Apple account, a certificate, your iPhone, an HTTPS address and your first app. Each step in the app links to its explanation in [The setup, step by step](/docs/setup/).

## If it asks for a setup code

An instance that already holds credentials or apps, but has no password, asks for a one-time code. This happens after you [reset the password](/docs/configuration/#reset-a-forgotten-password). Read the code on your server:

```sh
docker compose exec -u app sideload-signer cat /data/private/setup-code
```

In the web console of a Docker manager, run `start cat /data/private/setup-code` instead.
