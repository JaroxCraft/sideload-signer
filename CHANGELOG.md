# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org).

## [4.1.0](https://github.com/JaroxCraft/sideload-signer/compare/v4.0.0...v4.1.0) (2026-12-29)


### Features

* **app:** show the version in the sidebar ([#43](https://github.com/JaroxCraft/sideload-signer/issues/43)) ([ebd5db2](https://github.com/JaroxCraft/sideload-signer/commit/ebd5db224a6b9bd38d0cb6cbccdcc9bcbfe76015))
* **docker:** publish the image for ARM64 ([#41](https://github.com/JaroxCraft/sideload-signer/issues/41)) ([c510712](https://github.com/JaroxCraft/sideload-signer/commit/c5107127b6f7b5763cf10309fbaf3188ea24fc9c))

## [4.0.0](https://github.com/JaroxCraft/sideload-signer/compare/v3.0.0...v4.0.0) (2026-12-27)


### ⚠ BREAKING CHANGES

* The ZSIGN variable and the zsign field of /api/status are gone. X-Forwarded-For and X-Forwarded-Proto are only believed from addresses in TRUSTED_PROXIES. The data folder, settings and install links stay as they are.

### Features

* rewrite the service in Rust with a new interface ([#32](https://github.com/JaroxCraft/sideload-signer/issues/32)) ([6897345](https://github.com/JaroxCraft/sideload-signer/commit/6897345e9666d5041273b43cc0fc73f931f2f05c))
* **setup:** lead through the setup in the browser and add a website ([#34](https://github.com/JaroxCraft/sideload-signer/issues/34)) ([2db0d41](https://github.com/JaroxCraft/sideload-signer/commit/2db0d41385706825e667937439c5670071d28c15))


### Bug Fixes

* align the sign button and balance the Apps homepage layout ([#36](https://github.com/JaroxCraft/sideload-signer/issues/36)) ([97ac730](https://github.com/JaroxCraft/sideload-signer/commit/97ac7307f188362aaa012d08db49ed03d425163b))
* default to a 4000 MB upload limit ([#35](https://github.com/JaroxCraft/sideload-signer/issues/35)) ([6cbefec](https://github.com/JaroxCraft/sideload-signer/commit/6cbefec61a75bc24c3d30252b69d635fbe220716))

## [3.0.0](https://github.com/JaroxCraft/sideload-signer/compare/v2.3.1...v3.0.0) (2026-12-20)


### ⚠ BREAKING CHANGES

* **uploads:** POST /api/uploads now creates a tus session. Send IPA bytes with PATCH and POST to the session's /finish endpoint to create a review job. The raw-body upload and review=0 shortcut are removed.

### Features

* manage signing credentials in the web UI and speed up IPA review ([#17](https://github.com/JaroxCraft/sideload-signer/issues/17)) ([7e4c4db](https://github.com/JaroxCraft/sideload-signer/commit/7e4c4dbd30351d8bedc5e95cb8c6b97cee9d2499))
* **uploads:** resume IPA transfers across navigation and dev reloads ([#26](https://github.com/JaroxCraft/sideload-signer/issues/26)) ([d4abc02](https://github.com/JaroxCraft/sideload-signer/commit/d4abc02c263a6909c837574b3bdd884fa87aff11))
* **web:** redesign the layout and move frontend to TypeScript ([#20](https://github.com/JaroxCraft/sideload-signer/issues/20)) ([8e8d60b](https://github.com/JaroxCraft/sideload-signer/commit/8e8d60bc901b6787deb193d88191acc4802689c4))


### Bug Fixes

* **deps:** bump astral-sh/uv ([#31](https://github.com/JaroxCraft/sideload-signer/issues/31)) ([a8748b5](https://github.com/JaroxCraft/sideload-signer/commit/a8748b5223e9382324c995cf3d1e9f6ad5dfa32d))
* **deps:** bump the runtime group with 2 updates ([#30](https://github.com/JaroxCraft/sideload-signer/issues/30)) ([d0d32a2](https://github.com/JaroxCraft/sideload-signer/commit/d0d32a2612f4cdda2d92db4b109a88a3a1c4ff34))
* retry ad hoc profile creation when names collide ([#22](https://github.com/JaroxCraft/sideload-signer/issues/22)) ([16cacd4](https://github.com/JaroxCraft/sideload-signer/commit/16cacd4870f500f4245d9ae5d329746bf2db8565))
* **uploads:** accept empty chunked requests when creating tus sessions ([#28](https://github.com/JaroxCraft/sideload-signer/issues/28)) ([45c9e4c](https://github.com/JaroxCraft/sideload-signer/commit/45c9e4c69ed986ab01e801afe549c127e4c590bb))


### Documentation

* use make targets in local setup docs ([#27](https://github.com/JaroxCraft/sideload-signer/issues/27)) ([6d87cf5](https://github.com/JaroxCraft/sideload-signer/commit/6d87cf554a7c608d4ffd7fc4751bb6567b6912af))

## [2.3.1](https://github.com/JaroxCraft/sideload-signer/compare/v2.3.0...v2.3.1) (2026-12-12)


### Bug Fixes

* **deps:** make image builds reproducible and move to Python 3.14 on trixie ([#14](https://github.com/JaroxCraft/sideload-signer/issues/14)) ([d50cf99](https://github.com/JaroxCraft/sideload-signer/commit/d50cf991f297060922a3ddaf7812ab310aa5f594))
* **release:** bump the package version in uv.lock with each release ([#16](https://github.com/JaroxCraft/sideload-signer/issues/16)) ([ddbde12](https://github.com/JaroxCraft/sideload-signer/commit/ddbde120979dab8f3f55eab39ddbae0217280ace))
* **web:** restrict file picker to ipa files ([#15](https://github.com/JaroxCraft/sideload-signer/issues/15)) ([aacd9f8](https://github.com/JaroxCraft/sideload-signer/commit/aacd9f80c48b34d0da87c550a6d2d927c9691b56))


### Documentation

* add social preview image ([#10](https://github.com/JaroxCraft/sideload-signer/issues/10)) ([20907f0](https://github.com/JaroxCraft/sideload-signer/commit/20907f0b1819489583b6c79f0c9710ae17048871))
* improve formatting in SECURITY.md ([#11](https://github.com/JaroxCraft/sideload-signer/issues/11)) ([a0a16c5](https://github.com/JaroxCraft/sideload-signer/commit/a0a16c5b1b7c7437f9174d2b0dc78e8d9502ade7))
* refresh README with banner and live badges ([#8](https://github.com/JaroxCraft/sideload-signer/issues/8)) ([bda0fcf](https://github.com/JaroxCraft/sideload-signer/commit/bda0fcf5de080ab6a74c2a5f307a06a4aab6de8b))

## [2.3.0](https://github.com/JaroxCraft/sideload-signer/compare/v2.2.0...v2.3.0) (2026-12-12)

### Features

* add live Docker development and publish stable version tags
  ([b2f098c](https://github.com/JaroxCraft/sideload-signer/commit/b2f098ccda3b8ca749e075f45d7b06aaa4ced1e5))
* link the changelog and GitHub repository from the web footer
  ([b45cf59](https://github.com/JaroxCraft/sideload-signer/commit/b45cf59060d69810f63b42b1ea550db259ab1a81))

## [2.2.0] - 2026-12-11

### Changed

* The dashboard highlights the IPA drop target and shows the three most recent earlier
  builds with local signing times, sizes and direct links. Navigation sits beside
  the brand.
* Every upload now stops at a settings screen before anything is signed. The screen
  uses plain language (app name, "Notifications" vs "Lock screen player"); everything
  else is under *Advanced settings*. App extensions are described by what they do
  ("Widgets on the Home and Lock Screen"). Technical tables and the log are collapsed
  under *Technical details*.
* Friendlier stage and state names ("Get permission from Apple", "Waiting for you",
  "Ready to install").
* New look for the whole web interface, worked through with the
  [unslop](https://github.com/heydamir/unslop) passes: graphite surfaces with one
  ink-blue accent, a 4px spacing grid, one line-icon set, quiet state labels instead
  of coloured pills, and a seal next to every "valid until" date. A finished app
  is shown as a receipt with the install button, QR code and validity at the top
  of the job and app pages; the public install page uses the same layout with simple
  steps.
* The dashboard lists signed apps as rows with their validity, and the status pills
  became one quiet status line.

### Added

* Name, version and app icon appear on the job page (and in job lists) right after
  the upload, read straight from the IPA before it is unpacked. Apple's "CgBI" PNG
  icons are converted.

### Removed

* Options are no longer remembered per app. Every upload starts with the recommended
  settings, so the result never depends on what was chosen for an earlier version.
  **Sign again** reuses the settings of that build (without attached tweaks or icon);
  **Sign again with other settings** starts from them.
  `DELETE /api/preferences/{bundle_id}` is gone; the `remember` field is ignored.

### Fixed

* Job files with fields from other versions no longer fail to load.
* A cancelled job no longer shows the text "null" under the error.
* Stage details use proper plurals ("1 profile", "2 bundles") instead of
  "profile(s)".

## [2.1.0] - 2026-12-11

### Added

* Guided fixes: problems that need the developer portal (app groups) come with a
  step-by-step guide, the exact App ID and group, a direct link and an alternative.
* Bundle ID modes: keep the original (push works) or use the App ID (lock screen
  Now Playing, Handoff and widgets work), plus custom.
* Options are remembered per app and applied to later uploads automatically.
* The newest build of each app keeps its source IPA: **Sign again** and
  **Sign again with options** without uploading again.

### Changed

* `KEEP_BUILDS` accepts `-1` (keep every build) and defaults to it; `0` is rejected.
* App-group warnings are short and point to the guide instead of explaining
  everything in one line.

## [2.0.0] - 2026-12-11

### Added

* Pipeline with eight visible stages, timings, progress and live upload speed /
  ETA.
* Optional review step with advanced options: display name, bundle ID, version,
  minimum iOS, custom icon, per-extension removal, watch app / App Clip removal,
  `.dylib`/`.deb` tweak injection (also into extensions), removal of injected
  libraries, Files-app sharing, device restriction removal, compression level.
* Automatic repairs: broken or encrypted extensions are removed, extension IDs
  without the app prefix are fixed, duplicate extension IDs are made unique,
  leftover FairPlay data is deleted.
* Automatic retry without extensions that fail provisioning or verification.
* Build pages with QR code, public install page, IPA download, provisioning and
  verification tables.
* Status page (certificate OCSP, API, devices, storage), job history with
  downloadable logs.
* Structured logging (text or JSON) with job IDs; `LOG_LEVEL=DEBUG` traces zsign
  and API calls.
* App icons extracted from the signed app.
* Unit tests with synthetic Mach-O files and IPAs, CI with lint, types, tests and
  Docker build.

### Changed

* Shared app group is chosen by how many bundles use it, so apps like Spotify whose
  extensions use different groups no longer fail verification; mismatches are
  warnings instead of errors.
* UI and messages are in English.
* Packaged as `sideload_signer` with a console script; configuration validated on
  start.

## [1.0.0] - 2026-12-11

* First version: upload, provisioning via App Store Connect API, signing with patched
  zsign, OTA install.
