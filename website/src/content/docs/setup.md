---
title: The setup, step by step
slug: docs/setup
description: What each step of the setup in the app does, where to find what it asks for, and what to do if it fails.
---

After you [install](/docs/install/) Sideload Signer and choose a password, its start page leads you through four steps. After the last one it shows your apps. This page has the same steps in the same order, with more detail.

You do this once. You can stop at any time, because every finished step is saved.

## Connect your Apple account

Sideload Signer creates certificates, App IDs and profiles in your Apple account. It needs a **team key** for that. You don't enter your Apple ID or its password.

1. Open [Team Keys](https://appstoreconnect.apple.com/access/integrations/api) in App Store Connect. The first time, the account holder has to request access there.
2. Create a key. Give it any name and the role **Admin**.
3. Download the `.p8` file. Apple only offers it once.
4. Copy the **Issuer ID** above the list of keys.
5. Choose the file in Sideload Signer. The **Key ID** is filled in from the file name. Paste the Issuer ID and press **Connect**.

The key is tested with Apple before it is saved.

:::caution
The key gives access to your developer account. Don't share it or commit it to Git.
:::

If the app shows a message:

- **Apple does not know this key.** Compare the Key ID and Issuer ID with App Store Connect. Make sure the key is listed under **Team Keys**, because individual keys don't work.
- **This key is not allowed to manage certificates.** It doesn't have the role **Admin**. Create a new key with that role.

## Get a certificate

The certificate proves that apps come from you. iOS doesn't install apps without one.

Press **Create a certificate**. Sideload Signer makes a private key on your server and has Apple issue an **Apple Distribution** certificate for it. The private key never leaves the server, so include the `data` folder in your [backups](/docs/updates-and-backups/#back-up).

### Use a certificate you already have

Choose **I already have a .p12 file**. The file must contain the certificate and its private key.

- **On a Mac:** Open Keychain Access, select the certificate under **My Certificates** and export it.
- **From PEM files:** Run this command and choose a password.

  ```sh
  openssl pkcs12 -export -inkey key.pem -in cert.pem -out distribution.p12
  ```

### If Apple says you already have a certificate

Apple only allows a few per account. Use the one you have, or revoke one you no longer need in the [developer portal](https://developer.apple.com/account/resources/certificates/list). Apps signed with a revoked certificate stop working.

## Register your iPhone

Signed apps only install on devices registered in your account. If yours are already registered, this step is done.

Otherwise you need the UDID, a number that identifies your iPhone:

1. Connect the iPhone to a computer.
2. Open it in Finder on a Mac, or in the Apple Devices app or iTunes on Windows.
3. Click the line below its name until the UDID appears, then copy it.
4. Enter it in Sideload Signer with a name you recognize, and press **Register**.

Apple allows 100 iPhones and 100 iPads per membership year. Removing one frees its place only when the membership renews.

## Set the address

Your iPhone downloads apps from this address. iOS only accepts HTTPS with a certificate it trusts, so an `http://` address doesn't work.

1. [Set up HTTPS](/docs/https/) for your server. Tailscale is the easiest way if you don't have a domain.
2. Enter the address, for example `https://signer.example.com`, and press **Open this address**.
3. Log in there and press **Use this address**.

If the page doesn't open, nothing has been changed. Go back to the old address and check your reverse proxy.

To use another address, open **Change the address** in this step. The step warns you if the saved address is not the one you opened the page with.

## After the setup

The start page now shows your apps. It is still empty, so [sign your first app](/docs/first-app/).

You can change everything from this setup later in **Settings**. To renew the certificate or add another iPhone, see [Certificate and devices](/docs/apple-credentials/).
