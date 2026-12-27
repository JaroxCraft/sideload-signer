---
title: Architecture
slug: docs/architecture
description: How the code is organized, for contributors.
---

Sideload Signer is one Rust program: an [axum](https://docs.rs/axum) web server and one worker thread that signs. It doesn't start any other programs.

## Code

| Path | Content |
| --- | --- |
| `src/web/` | Pages, JSON API, login, uploads and install links |
| `src/pipeline.rs` | The worker and the signing steps |
| `src/ipa/` | Reads the contents of IPAs |
| `src/signing/` | Options, preparation, tweaks, signatures and verification |
| `src/apple/` | App Store Connect API, App IDs, profiles and certificates |
| `src/archive.rs`, `src/splice.rs` | Reading and writing ZIP files, reusing compressed data |
| `src/config.rs` | Settings and environment variables |
| `src/services.rs` | The long-lived parts, rebuilt when settings change |
| `src/hashing.rs` | SHA-1 and SHA-256 for code signatures |
| `src/logging.rs` | Log lines as text or JSON |
| `src/limits.rs` | Upper bounds for everything read from uploaded files |
| `src/jobs.rs`, `src/library.rs` | Jobs with their logs, and signed apps |
| `frontend/` | TypeScript and CSS, built into `static/` |
| `examples/sign.rs`, `benchmark/` | Signing without the service, and measuring it |
| `website/` | This website |

Pages are rendered on the server. A small TypeScript layer adds uploads and live progress.

## Data

There is no database. Everything is a file in the data folder.

| Path | Content |
| --- | --- |
| `private/` | Saved settings, credentials and the setup code |
| `apps/<bundle ID>/<build>/` | Signed IPA, icon and `meta.json`. The newest build also has the original IPA |
| `jobs/` | Job state, log and icon |
| `profiles/` | Last profile for each App ID |
| `uploads/` | Unfinished uploads, deleted after 24 hours without progress |
| `work/` | Files of open jobs |

## Why signing is fast

- **Nothing is unpacked to disk.** The IPA is mapped into memory and handled as a list of files.
- **Compressed data is reused.** Unchanged files are copied as they are. Only the changed parts of a program are compressed again.
- **Programs are hashed while they are read,** several at a time.

The [benchmark](/docs/benchmark/) compares it with zsign.

## Uploads

The browser uploads IPAs with [tus 1.0](https://tus.io/protocols/resumable-upload) in 8 MiB pieces, so an upload can resume after a lost connection. When it is complete, `POST /api/uploads/<id>/finish` creates the job.

## Design decisions

- **One job at a time.** Signing uses every core, and jobs share one developer account.
- **Leave existing App IDs alone.** Changing their capabilities invalidates profiles that other apps may use. Only push is turned on.
- **Remove, don't fail.** A broken extension is dropped with a warning instead of stopping the job.
- **Trust no file.** Every size, count and depth in an upload is checked against a limit first.
- **Verify the result.** The finished IPA is read again before it is offered for installation.

The layout of the signatures follows [zsign](https://github.com/zhlynn/zsign), which signed the apps in versions 1 to 3.

To build and test the project, see [Contributing](https://github.com/JaroxCraft/sideload-signer/blob/main/CONTRIBUTING.md).
