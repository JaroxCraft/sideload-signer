---
title: Certificate and devices
slug: docs/apple-credentials
description: Renew your certificate, add another iPhone and replace the team key.
---

You set these up once in [the setup](/docs/setup/). This page is for later.

## Renew the certificate

A certificate is valid for a year, and no app you sign lasts longer than that. The app warns you 30 days before it ends.

1. Open **Settings → Signing** and choose **Remove certificate**.
2. Press **Create a certificate**.
3. [Sign your apps again](/docs/first-app/#sign-it-again) and install them.

If Apple says you already have a certificate, there is no free place in your account. Revoke the old one in the [developer portal](https://developer.apple.com/account/resources/certificates/list) first. Apps signed with it stop working until you install the new versions.

If you use your own `.p12` file, choose **Replace the certificate** instead and upload the new one.

## Add another iPhone

1. [Find its UDID](/docs/setup/#register-your-iphone).
2. Add it under [Devices](https://developer.apple.com/account/resources/devices/list) in the developer portal.
3. [Sign your apps again](/docs/first-app/#sign-it-again). Apps signed earlier don't include the new device.

## Replace the team key

1. [Create a new key](/docs/setup/#connect-your-apple-account) in App Store Connect.
2. Open **Settings → Signing**, choose **Replace the key or its IDs** and enter the new values.
3. Revoke the old key in App Store Connect.

Apps you already signed are not affected.
