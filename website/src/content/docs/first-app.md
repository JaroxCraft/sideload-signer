---
title: Sign your first app
slug: docs/first-app
description: Upload an IPA, check the settings and install the app on your iPhone.
---

You need a decrypted IPA. Files downloaded straight from the App Store are encrypted and can't be signed.

## Sign it

1. Drop the IPA anywhere on the page, or press **Sign an app** to choose it.
2. Check the settings. The standard ones work for almost every app, so you don't have to change anything.
3. Press **Sign**.

You can switch pages during the upload. If you reload or lose the connection, choose the same file again within 24 hours to resume.

The first time takes longest, because Apple has to create an App ID and a profile for each part of the app.

## Install it

1. Scan the QR code with your iPhone's camera. If you are already on the iPhone, skip this step.
2. Tap **Install**, then confirm the message from iOS.
3. Go to your Home Screen and watch the app download.

:::note
Installing replaces an app with the same bundle ID and keeps its data.
:::

## Update it

Upload the newer IPA and sign it the same way. Installing it updates the app on your iPhone.

Older versions stay available. Open the app and look under **Earlier versions**. Each has its own install link.

## Sign it again

An app needs a new signature before it expires, when you add a device or when you want other settings. The start page warns you 30 days before an app stops opening. Open the app and choose:

- **Sign again** to keep the same settings.
- **Change and sign** to change them first.

Neither needs a new upload, because the IPA of the newest version is kept. Your own icon and added tweaks are not kept, so add them again with **Change and sign**.
