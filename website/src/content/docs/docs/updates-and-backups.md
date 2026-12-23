---
title: Updates and backups
description: Update Sideload Signer, pin a version and back up your data.
---

## Update

Check the [changelog](https://github.com/JaroxCraft/sideload-signer/blob/main/CHANGELOG.md) for breaking changes, then run this next to `compose.yaml`:

```sh
docker compose pull
docker compose up -d --wait
```

Update when no job is running. A restart stops running and waiting jobs. Jobs that wait for your settings are kept.

## Pin a version

By default you get the latest stable release. To stay on one version, create a `.env` file next to `compose.yaml`:

```ini title=".env"
SIGNER_VERSION=4.0.0
```

To go back to an older version, enter its number here and run the update commands again. Make a backup first, because an older version may not read newer data. `edge` follows the development branch.

## Back up

Everything is in the `data` folder. Stop the service so the files don't change while you copy them:

```sh
docker compose stop
sudo tar -czf sideload-signer-backup.tar.gz compose.yaml data
docker compose start
```

If you have a `.env` file, back it up too.

:::caution
The backup contains your certificate, its password and your API key. Store it somewhere safe.
:::

To save space, you can leave out `data/uploads` and `data/work`. They only hold unfinished uploads and jobs.

## Restore

Unpack the backup into an empty folder and start the service:

```sh
sudo tar -xzf sideload-signer-backup.tar.gz
docker compose up -d --wait
```
