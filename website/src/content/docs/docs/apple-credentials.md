---
title: Apple credentials
description: More about the team key, the certificate and devices, and how to renew them.
---

The setup on the start page asks for everything you need from Apple. This page explains the details and what to do later.

## Team key

The key lets Sideload Signer create certificates, App IDs and profiles in your account.

1. Open [Team Keys](https://appstoreconnect.apple.com/access/integrations/api) in App Store Connect. The first time, the account holder has to request access there.
2. Create a key with the **Admin** role. An individual key does not work.
3. Download the `.p8` file. Apple only lets you download it once.
4. Copy the **Issuer ID** above the list. The **Key ID** is part of the file name.

:::caution
The key gives access to your developer account. Don't share it or commit it to Git.
:::

## Certificate

With **Create a certificate**, Sideload Signer makes a private key on your server and has Apple issue an **Apple Distribution** certificate for it. The private key never leaves the server, so [back up](/docs/updates-and-backups/#back-up) the `data` folder.

Apple only allows a few of these certificates per account. If yours is full, revoke one you no longer use in the [developer portal](https://developer.apple.com/account/resources/certificates/list), or use one you already have.

### Use your own certificate

You need it as a `.p12` file together with its private key.

- **On a Mac:** Open Keychain Access, select the certificate under **My Certificates** and export it.
- **From PEM files:** Run this command and choose a password.

  ```sh
  openssl pkcs12 -export -inkey key.pem -in cert.pem -out distribution.p12
  ```

### Renew it

A certificate is valid for a year, and no app you sign lasts longer than that.

If Sideload Signer created it, open **Settings → Signing** and choose **Remove certificate**. Then press **Create a certificate** there. Sign your apps again afterwards.

Revoke the old certificate only after you have installed the newly signed apps, because apps signed with it stop working.

## Devices

Signed apps only install on iPhones and iPads registered in your account. Apple allows 100 of each per membership year, and removing one frees its place only when the membership renews.

You can register an iPhone during the setup or in the [developer portal](https://developer.apple.com/account/resources/devices/list). You need its UDID: connect it to a computer, open it in Finder, the Apple Devices app or iTunes, and click the line below its name until the UDID appears.

After you add a device, [sign your apps again](/docs/first-app/#sign-it-again) to include it.
