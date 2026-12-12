# Settings

After every upload the app is read and its settings are shown; nothing is signed until you tap
**Sign app**. The first screen only asks what a non-technical user can answer:

- **Name under the app icon**
- **What should work?** *Notifications* (recommended, keeps the original bundle IDs) or *Lock screen
  player and Handoff* (uses the App ID as bundle ID)
- **Use these settings again** for the next update of the same app

Everything else is under **Advanced settings** and optional. API clients can skip the review with
`POST /api/uploads?review=0`.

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
| Compression | ZIP level of the signed IPA | `None` is fastest; `Smallest` takes much longer for big apps |

## Remembered options and signing again

*Remember these options* (on by default) stores the choices per app (keyed by the original bundle ID).
Later uploads of the same app show them pre-filled; **Sign again** (without review) uses them directly.
Version and icon are never remembered. *Forget* on the build page removes them.

The uploaded IPA of the newest build of every app is kept, so **Sign again** and **Sign again with
options** work without uploading again (for example after fixing an App ID in the developer portal).

## Tweaks and Cydia Substrate

Jailbreak tweaks load Cydia Substrate from absolute paths that do not exist on a normal device.
When the app already ships `Frameworks/CydiaSubstrate.framework` (most tweaked IPAs do), those load
commands are rewritten to `@rpath/CydiaSubstrate.framework/CydiaSubstrate`. Otherwise the job warns
that the tweak will most likely crash on launch.

Rootless packages (`/var/jb/...`) and `TweakInject` folders are supported. `.deb` packages compressed
with zstd need the `zstd` binary, which the Docker image includes.
