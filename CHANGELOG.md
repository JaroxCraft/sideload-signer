# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org).

## [2.2.0] - 2026-12-11

### Changed
- Every upload now stops at a settings screen before anything is signed. The screen uses plain
  language (app name, "Notifications" vs "Lock screen player"); everything
  else is under *Advanced settings*. App extensions are described by what they do ("Widgets on the
  Home and Lock Screen"). Technical tables and the log are collapsed under *Technical details*.
- Friendlier stage and state names ("Get permission from Apple", "Waiting for you", "Ready to install").

### Added
- Name, version and app icon appear on the job page (and in job lists) right after the upload, read
  straight from the IPA before it is unpacked. Apple's "CgBI" PNG icons are converted.

### Removed
- Options are no longer remembered per app. Every upload starts with the recommended settings, so the
  result never depends on what was chosen for an earlier version. **Sign again** reuses the settings
  of that build (without attached tweaks or icon); **Sign again with other settings** starts from
  them. `DELETE /api/preferences/{bundle_id}` is gone; the `remember` field is ignored.

### Fixed
- Job files with fields from other versions no longer fail to load.

## [2.1.0] - 2026-12-11

### Added
- Guided fixes: problems that need the developer portal (app groups) come with a step-by-step guide,
  the exact App ID and group, a direct link and an alternative.
- Bundle ID modes: keep the original (push works) or use the App ID (lock screen Now Playing, Handoff
  and widgets work), plus custom.
- Options are remembered per app and applied to later uploads automatically.
- The newest build of each app keeps its source IPA: **Sign again** and **Sign again with options**
  without uploading again.

### Changed
- `KEEP_BUILDS` accepts `-1` (keep every build) and defaults to it; `0` is rejected.
- App-group warnings are short and point to the guide instead of explaining everything in one line.

## [2.0.0] - 2026-12-11

### Added
- Pipeline with eight visible stages, timings, progress and live upload speed / ETA.
- Optional review step with advanced options: display name, bundle ID, version, minimum iOS,
  custom icon, per-extension removal, watch app / App Clip removal, `.dylib`/`.deb` tweak injection
  (also into extensions), removal of injected libraries, Files-app sharing, device restriction
  removal, compression level.
- Automatic repairs: broken or encrypted extensions are removed, extension IDs without the app prefix
  are fixed, duplicate extension IDs are made unique, leftover FairPlay data is deleted.
- Automatic retry without extensions that fail provisioning or verification.
- Build pages with QR code, public install page, IPA download, provisioning and verification tables.
- Status page (certificate OCSP, API, devices, storage), job history with downloadable logs.
- Structured logging (text or JSON) with job IDs; `LOG_LEVEL=DEBUG` traces zsign and API calls.
- App icons extracted from the signed app.
- Unit tests with synthetic Mach-O files and IPAs, CI with lint, types, tests and Docker build.

### Changed
- Shared app group is chosen by how many bundles use it, so apps like Spotify whose extensions use
  different groups no longer fail verification; mismatches are warnings instead of errors.
- UI and messages are in English.
- Packaged as `sideload_signer` with a console script; configuration validated on start.

## [1.0.0] - 2026-12-11

- First version: upload, provisioning via App Store Connect API, signing with patched zsign, OTA install.
