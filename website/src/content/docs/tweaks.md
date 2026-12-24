---
title: Add or remove tweaks
slug: docs/tweaks
description: Inject .dylib and .deb tweaks into an app, or remove tweaks it already contains.
---

A tweak is a small library that changes how an app behaves. You can add your own when you sign an app, and remove ones that are already inside.

## Add a tweak

1. Upload the IPA and scroll to **Tweaks**.
2. Add one or more `.dylib` or `.deb` files, up to 256 MiB each.
3. Turn on **Tweaks in extensions** if the tweak changes notifications, widgets or the share menu.
4. Press **Sign**.

Frameworks and resource bundles inside a `.deb` are copied into the app as well. Packages for rootless jailbreaks work too.

## Remove a tweak

Tweaks that came with the app are listed under **Already inside**. Turn one off to remove it.

:::caution
Don't remove `zxPluginsInject` from an app that came with it. Its extensions would lose access to the app's data.
:::

## If the app crashes

Many tweaks need Cydia Substrate. If the app includes `CydiaSubstrate.framework`, Sideload Signer connects the tweak to it automatically. If not, you get a warning and the app will most likely crash when it opens.

Use an IPA that already includes Cydia Substrate, or a version of the tweak that doesn't need it.
