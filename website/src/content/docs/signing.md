---
title: How signing works
slug: docs/signing
description: What happens between the upload and the install link, and why notifications keep working.
---

Every app goes through the same steps. The page shows them while they run.

1. **Read the app.** The app and its extensions are inspected. Encrypted apps are rejected here.
2. **Prepare.** Your settings are applied. Broken extensions, watch apps and App Clips are removed.
3. **Get permission from Apple.** Each part gets an App ID and an Ad Hoc profile that covers all your registered devices. Existing ones are reused.
4. **Sign.** Every program and library in the app is signed with your certificate.
5. **Double-check.** Every part of the signed app is verified before you can install it.
6. **Ready to install.** The app gets its own install link and QR code.

If an extension can't be signed, it is removed and the app is signed again without it. You see a warning. A problem with the app itself stops the job.

## Bundle IDs and push notifications

An app's servers send notifications to its **bundle ID**, such as `com.example.app`, through Apple's production push service. Many signing tools change that ID or use a development certificate, so notifications never arrive.

Sideload Signer keeps the original bundle ID and signs for production push.

There is one trade-off. The **App ID** registered in your account has to be unique, so it gets your team ID added: `com.example.app.TEAMID`. A few iOS features, such as the player on the lock screen, expect both IDs to match. The option **Player controls on the lock screen** makes them match, but then the app's notifications stop.

## What changes in your Apple account

- New App IDs, one for the app and one for each extension.
- New Ad Hoc profiles, with names that start with `sideload-signer`. Outdated ones with that prefix are deleted.
- Push Notifications is turned on for the app's App ID. Nothing else changes on App IDs that already exist.

## How long apps last

An app opens until its profile expires, usually after a year and never later than your certificate. Profiles are renewed when you sign an app with less than 30 days left, but only if your certificate lasts more than a day longer than the profile.

The start page shows the time left for every app. [Sign it again](/docs/first-app/#sign-it-again) before it runs out. If your certificate ends around the same time, signing again changes nothing until you [replace the certificate](/docs/apple-credentials/).
