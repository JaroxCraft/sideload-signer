# Settings

After every upload the app is read and its settings are shown. Nothing is signed until you press
**Sign**. The recommended settings work for almost every app.

| Option | Effect | Notes |
|---|---|---|
| Display name | Sets `CFBundleDisplayName` and the name in every `InfoPlist.strings` | |
| Version | Sets `CFBundleShortVersionString` | Cosmetic |
| Bundle ID: keep the original | Default. Bundle IDs stay as the vendor shipped them | The vendor's push notifications work |
| Bundle ID: use the App ID | Bundle IDs become the App IDs (`<bundle id>.<TEAMID>`, extensions follow) | Fixes features iOS looks up by App ID: lock screen Now Playing ("The lock screen cannot open …"), Handoff, widgets that open the app. **Vendor push stops** |
| Bundle ID: custom | Renames the app and all extensions (prefix replaced) | Lets you install a second copy, **but the vendor's push notifications stop working** |
| Minimum iOS | Sets `MinimumOSVersion` | Lowering it does not make the code run on older iOS |
| Custom icon | Replaces the app icon with a PNG | |
| Extensions | Unticked extensions are deleted before signing | Fewer App IDs and profiles; widgets/sharing of removed extensions disappear |
| Remove watch apps | Default **on** | Watch apps need profiles for a paired Apple Watch |
| Remove App Clips | Default **on** | App Clips cannot be installed with Ad Hoc profiles |
| Inject tweaks | `.dylib` files are injected; `.deb` packages are unpacked and their tweak dylibs injected, frameworks and bundles copied | See below |
| Also inject into extensions | Adds the tweak's load command to every extension | Needed by tweaks that hook notification or share extensions |
| Remove tweak libraries | Removes load commands of libraries already in the app | Removing `zxPluginsInject` breaks shared app data of tweaked apps |
| Files-app sharing | `UIFileSharingEnabled` and `UISupportsDocumentBrowser` | |
| Remove device restrictions | Deletes `UISupportedDevices` | For IPAs thinned to other device models |
| Compression | ZIP level of the signed IPA | *Strong* compresses everything again, which takes several times longer |

## Signing again

Settings are not stored per app: every upload starts with the recommended settings.

The uploaded IPA of the newest build of every app is kept. **Sign again** signs it with the same
settings as that build (attached tweaks and icon are not carried over) without uploading again, for
example after fixing an App ID in the developer portal. **Change settings** shows the settings first,
filled in with those of that build.

## Tweaks and Cydia Substrate

Jailbreak tweaks load Cydia Substrate from absolute paths that do not exist on a normal device.
When the app already ships `Frameworks/CydiaSubstrate.framework` (most tweaked IPAs do), those load
commands are rewritten to `@rpath/CydiaSubstrate.framework/CydiaSubstrate`. Otherwise the job warns
that the tweak will most likely crash on launch.

Rootless packages (`/var/jb/...`) and `TweakInject` folders are supported. `.deb` packages may
be compressed with gzip, xz, bzip2, lzma or zstd.
