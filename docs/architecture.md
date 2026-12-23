# Architecture

Sideload Signer is one Rust program: an [axum](https://docs.rs/axum) web server and one worker thread
that signs. It starts no other programs. Pages are rendered on the server; a small TypeScript layer adds
uploads and live progress.

```
src/
├── main.rs              start, health check
├── config.rs            saved settings and environment overrides
├── limits.rs            upper bounds for everything read from strangers' files
├── services.rs          the parts that live as long as the service; switching settings
├── jobs.rs              jobs (steps, log, results) and how they are saved
├── pipeline.rs          the worker and the signing pipeline
├── library.rs           signed builds on disk, install tokens, pruning
├── archive.rs           reading ZIPs through a memory map, writing them
├── splice.rs            reusing parts of compressed data
├── hashing.rs           page hashes, eight at a time on processors with AVX2
├── apple/
│   ├── api.rs           App Store Connect client (tokens, retries, pages)
│   ├── provisioning.rs  App IDs, capabilities, Ad Hoc profiles
│   ├── identity.rs      the certificate and the CMS signatures made with it
│   ├── pkcs12.rs        reading .p12 files
│   ├── x509.rs          reading certificates
│   ├── ocsp.rs          asking Apple whether the certificate was revoked
│   └── der.rs           reading and writing DER
├── ipa/
│   ├── tree.rs          the files of an IPA as a list that can be changed
│   ├── inspect.rs       finding the app and describing its parts
│   ├── macho.rs         reading programs: entitlements, libraries, encryption
│   ├── plists.rs        property lists, with budgets
│   ├── profile.rs       provisioning profiles
│   └── icon.rs          the app's icon as a normal PNG
├── signing/
│   ├── options.rs       everything a user can choose, with validation
│   ├── prepare.rs       repairs and chosen changes
│   ├── tweaks.rs        .dylib and .deb files
│   ├── codesign.rs      the signature of one program
│   ├── sign.rs          signing a whole app into a new IPA
│   ├── verify.rs        reading the result again
│   └── fixes.rs         instructions for what only the owner can do
└── web/
    ├── pages/           one module per page, plus the frame and pieces they share
    ├── api.rs           JSON API
    ├── openapi.rs       its description, collected from the handlers and types
    ├── introduction.md  the first chapter of the page /api
    ├── uploads.rs       resumable uploads
    ├── settings.rs      reading the settings form
    ├── install.rs       public install links
    ├── auth.rs          login and session cookie
    └── assets.rs        files built from frontend/, packed into the program
```

## From upload to install

1. The browser uploads in 8 MiB pieces with [tus 1.0](https://tus.io/protocols/resumable-upload).
   `POST /api/uploads?filename=example.ipa` with `Upload-Length` opens a session, `PATCH` appends, `HEAD`
   tells how much arrived and `DELETE` cancels. Requests need the session cookie,
   `X-Requested-With: sideload-signer` and `Tus-Resumable: 1.0.0`. `POST /api/uploads/<id>/finish` moves
   the file to `work/<id>/upload.ipa` and queues one job. Asking again gives the same answer.
2. The worker reads names, icons, property lists and programs, then waits for the settings.
3. An attempt runs prepare, provision, sign, verify and publish. Extensions that Apple refuses or that
   fail verification are left out and the attempt starts over, at most three times. Problems with the
   app itself end the job.
4. The signed IPA, its icon and `meta.json` go to `DATA_DIR/apps/<bundle id>/<build id>/`.

An open job page asks `GET /partials/jobs/<id>?revision=<n>&log=<n>`. The answer comes as soon as
something changes and holds the changed parts of the page and the new log lines.

## Why signing is fast

* **Nothing is unpacked to disk.** The upload is mapped into memory; `ipa::tree` is a list of its files
  with changes on top. This also means links and odd paths in an archive cannot reach anything outside.
* **Compressed data is reused.** Unchanged files are copied as they are. Of a program, only its first
  blocks and the signature at the end are compressed again.
* **Programs stream by.** Each one is unpacked, hashed and written in one pass, several at a time.

## Persistence

| Path | Content |
|---|---|
| `private/` | settings, uploaded credentials, session salt |
| `jobs/<id>.json`, `<id>.png` | state, log and icon of a job (written at most once per second while it runs) |
| `apps/<bundle>/<build>/` | `app.ipa`, `icon.png`, `meta.json` with the install token; the newest build also keeps `source.ipa` |
| `profiles/` | the last profile per App ID |
| `uploads/<id>/` | an unfinished upload; removed 24 hours after the last write |
| `work/<job>/` | the upload and attached files; removed when the job ends |

On start, jobs that were running are marked as failed. Jobs waiting for settings stay.

## Decisions

* **One job at a time.** Signing uses every core, and provisioning changes the developer account.
* **Few dependencies.** Small formats such as DER, certificates and `.p12` are read by a few lines here instead
  of a library. The browser code has no dependencies at all.
* **Existing App IDs only ever get Push.** Changing capabilities invalidates every profile of that App
  ID, which would break other installs. New App IDs get what the app needs.
* **Entitlements come from the signature.** Many apps also carry their original ones as plain data.

## Docker images

`frontend` builds the browser files with Bun, `build` the program. `runtime` is Debian with that one
program. It starts as root to give a new `/data` folder to uid 1000, then continues as that user.
`dev` compiles the mounted source again after every change.
