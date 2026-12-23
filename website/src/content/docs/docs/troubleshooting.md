---
title: Troubleshooting
description: Fixes for problems with uploads, signing, installing and notifications.
---

Start with **Settings → Status**. It shows whether your certificate is valid and Apple can be reached. If signing failed, open the app under **Activity** and look at the log.

## Setup

### Someone else has already chosen the password

If you just started a new instance and never set a password, stop the container, delete the `data` folder and start again.

### Apple does not know the key

Check the Key ID and the Issuer ID. Make sure the key is listed under **Team Keys** and has the **Admin** role.

### Apple says I already have a certificate

The number of distribution certificates per account is limited. [Use the one you have or revoke an old one](/docs/apple-credentials/#certificate).

### Signing stays disabled

**Settings → Signing** needs all four parts: certificate, team key, Key ID and Issuer ID. If the certificate is rejected, check its password and make sure the `.p12` contains the private key.

### Settings can't be saved

Sign or discard all open apps first. Until then, only the password can be changed.

## Upload

### The upload fails with error 413

If the page names a limit in MB, raise **Largest upload** in **Settings → Apps**. Otherwise your reverse proxy blocks large requests. See the [nginx example](/docs/https/#nginx).

## Signing

### The app is still encrypted

The IPA comes straight from the App Store. You need a decrypted IPA.

### No device is registered

Add your iPhone in the [developer portal](/docs/apple-credentials/#devices), then upload the IPA again.

### The certificate is not in the developer account anymore

It was revoked or deleted. [Replace it](/docs/apple-credentials/#renew-it). Profiles are recreated the next time you sign.

### Getting permission from Apple is slow

Every part of the app needs several requests to Apple. An app with many extensions takes longer, above all the first time.

## Installing

### Nothing happens when I tap Install

- Open the link on the iPhone itself, in Safari.
- Check that **Address of this site** in **Settings → Apps** is the exact HTTPS address your iPhone uses.
- Check that Safari opens that address without a certificate warning.
- If a login proxy protects the service, [let the install links through](/docs/https/#if-you-add-a-login-in-front).

### Unable to install, integrity could not be verified

- The iPhone may not be part of the build. Register it, then press **Sign again**.
- The certificate may be revoked. Open **Settings → Status** and press **Check again**.

### The app crashes when it opens

This is usually a tweak that needs Cydia Substrate. See [If the app crashes](/docs/tweaks/#if-the-app-crashes).

## Notifications and extensions

### Notifications don't arrive

Open the app and look at **About this version**. **Notifications** must be **On**. They are off if you chose **Player controls on the lock screen** or another bundle ID. Press **Change and sign** to go back to the standard.

### Widgets or notification previews are empty

The extension can't read the app's data. Follow [Fix app groups](/docs/app-groups/).

### "The lock screen cannot open …"

Press **Change and sign** and choose **Player controls on the lock screen**. The app's notifications stop with this option.

## Still stuck?

[Open an issue](https://github.com/JaroxCraft/sideload-signer/issues) and attach the job log. It contains no secrets. For more detail, set `LOG_LEVEL` to `DEBUG` and check `docker compose logs`.
