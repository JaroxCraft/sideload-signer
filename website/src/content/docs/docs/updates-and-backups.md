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

Everything the service stores is in the `data` folder. Stop the service so the files don't change while you copy them:

```sh
docker compose stop
sudo rm -f sideload-signer-backup.tar.gz
sudo sh -c 'umask 077; tar -czf sideload-signer-backup.tar.gz compose.yaml data'
docker compose start
```

The second command deletes an older backup of that name. The new one can only be read by root.

If you have a `.env` file, back it up too. The same goes for files outside of `data` that `compose.yaml` refers to, such as [password files or mounted credentials](/docs/configuration/#docker-secrets). Without them the service does not start after a restore.

:::caution
The backup contains your certificate, its password and your API key. Store it somewhere safe.
:::

To save space, you can leave out `data/uploads` and `data/work`. They only hold unfinished uploads and jobs. Without `data/work`, jobs that wait for your settings cannot continue after a restore. Discard them and upload the app again.

## Restore

Unpack the backup into an empty folder and start the service:

```sh
sudo tar -xzf sideload-signer-backup.tar.gz
docker compose up -d --wait
```
