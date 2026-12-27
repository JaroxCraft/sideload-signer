---
title: Signing options
slug: docs/signing-options
description: Every setting you can change before an app is signed.
---

You see these settings after each upload. All of them are optional, and every upload starts with the standard values. The overview marks what you changed, and **Back to standard** resets it.

## Name and version

| Setting | What it does |
| --- | --- |
| Name under the icon | Changes the name on the Home Screen, up to 64 characters. |
| Version | Changes the displayed version only. |
| Bundle ID | Another one installs a second copy next to the original. The app's notifications stop. |
| Icon | Replaces the icon with a PNG file. |

## Notifications or lock screen

| Setting | When to use it |
| --- | --- |
| Notifications | Right for almost every app. This is the standard. |
| Player controls on the lock screen | Only if you see "The lock screen cannot open …". The app's notifications stop. |

You can't have both. [How signing works](/docs/signing/#bundle-ids-and-push-notifications) explains why.

## Extensions

Extensions are extra parts such as widgets or the share menu. Turn off the ones you don't need, or choose **Remove all extensions**.

## Tweaks

| Setting | Standard | What it does |
| --- | --- | --- |
| Tweaks | None added | Adds `.dylib` or `.deb` files. See [Add or remove tweaks](/docs/tweaks/). |
| Already inside | Kept | Turn one off to remove it. Only shown if the app contains any. |
| Tweaks in extensions | Off | Loads the added tweaks in every extension too. |

## Compatibility and size

| Setting | Standard | What it does |
| --- | --- | --- |
| Lowest iOS version | Unchanged | Lets you install on an older iOS. The app may still not start there. |
| Compression | As in **Settings** | **None** is fastest. **Strong** makes the smallest file and takes several times longer. |
| Every iPhone and iPad | Off | Ignores which models the app asks for. Useful if the IPA was made for one model. |
| Show in Files | Off | Shows the app's documents in the Files app. |
| Remove Apple Watch app | On | Watch apps need a profile for a paired Apple Watch. |
| Remove App Clips | On | App Clips can't be installed this way. |

The last two only appear if the app contains such a part.
