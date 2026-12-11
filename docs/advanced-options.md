# Advanced options

Tick **Customize before signing** before uploading. The job stops after inspection and shows the
options with the app's real extensions and libraries. Every option is optional; *Sign with defaults*
skips them.

| Option | Effect | Notes |
|---|---|---|
| Display name | Sets `CFBundleDisplayName` and the name in every `InfoPlist.strings` | |
| Version | Sets `CFBundleShortVersionString` | Cosmetic |
| Bundle ID | Renames the app and all extensions (prefix replaced) | Lets you install a second copy, **but the vendor's push notifications stop working** |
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
| Compression | ZIP level of the signed IPA | `None` is fastest; `Smallest` takes much longer for big apps |

## Tweaks and Cydia Substrate

Jailbreak tweaks load Cydia Substrate from absolute paths that do not exist on a normal device.
When the app already ships `Frameworks/CydiaSubstrate.framework` (most tweaked IPAs do), those load
commands are rewritten to `@rpath/CydiaSubstrate.framework/CydiaSubstrate`. Otherwise the job warns
that the tweak will most likely crash on launch.

Rootless packages (`/var/jb/...`) and `TweakInject` folders are supported. `.deb` packages compressed
with zstd need the `zstd` binary, which the Docker image includes.
