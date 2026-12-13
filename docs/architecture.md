# Architecture

Sideload Signer is a single Python process (FastAPI + one background worker thread) that shells out
to a patched `zsign` for the actual code signing.

```
src/sideload_signer/
├── __main__.py          entry point, starts uvicorn with the app factory
├── config.py            Persistent settings and environment overrides
├── log.py               text / JSON log formatters
├── services.py          signing configuration, shared worker and cached status
├── jobs.py              Job model (stages, log, results) + JSON persistence
├── pipeline.py          Runner (worker thread) and the signing pipeline
├── library.py           signed builds on disk, install tokens, pruning
├── apple/
│   ├── api.py           App Store Connect API client (JWT, retries, pagination)
│   └── provisioning.py  App IDs, capabilities, Ad Hoc profiles, signing identity
├── ipa/
│   ├── macho.py         Mach-O reader: code-signature entitlements, encryption, dylibs
│   ├── profile.py       provisioning profile parsing (no OpenSSL needed)
│   ├── icon.py          app icon lookup and CgBI → PNG conversion
│   ├── model.py         AppInfo / Bundle data model
│   └── reader.py        safe extraction and inspection of IPAs
├── signing/
│   ├── options.py       SigningOptions (all advanced options + validation)
│   ├── prepare.py       repairs and option changes on the unpacked app
│   ├── tweaks.py        .dylib/.deb handling, substrate load-path rewriting
│   ├── zsign.py         zsign wrapper (streaming output, certificate check)
│   └── verify.py        post-signing verification straight from the ZIP
└── web/
    ├── app.py           routes: pages, JSON API, public install endpoints
    ├── auth.py          single-password session cookie
    ├── uploads.py       resumable IPA transfers and expiration
    ├── settings.py      bounded credential uploads and form validation
    ├── templates/       Jinja2 pages
    └── static/          CSS and JavaScript built from frontend/
```

## Docker images

The `zsign` stage compiles the patched binary. The shared `base` stage installs it alongside
Python dependencies from `uv.lock`. Both images use the same health check and startup command.
On a fresh bind mount, `chown` gives the app ownership of the directory. Then `setpriv` runs
the requested command as the app user.

The `dev` stage adds test tools and runs Uvicorn against the mounted source. The final
`runtime` stage installs the package and runs `sideload-signer`.

## Data flow

1. **Breaking change.** The former single-request IPA upload and `review=0` option are removed.
   `POST /api/uploads?filename=example.ipa` creates a [tus 1.0](https://tus.io/protocols/resumable-upload)
   session with an empty body and `Upload-Length`. The browser sends 8 MiB chunks via `PATCH`
   to the returned `Location`, uses `HEAD` to resume and `DELETE` to cancel. These requests
   require the session cookie, `X-Requested-With: sideload-signer` and `Tus-Resumable: 1.0.0`.
   Once complete, `POST /api/uploads/<id>/finish` moves the IPA to `work/<id>/upload.ipa`
   and queues one review job. Retrying completion returns the same job.
2. The `Runner` processes one job at a time. Review reads the icon, bundle plists and executables.
   The original IPA stays in the data folder while the user chooses options. Signing unpacks the
   full IPA into a temporary directory on the worker and removes it after the attempt.
3. `_sign_attempt` runs prepare → provision → sign → verify → publish. Extensions that cannot be
   provisioned or fail verification are removed and the whole attempt restarts from the upload
   (at most three attempts). Problems with the app itself are fatal.
4. The signed IPA, its icon and `meta.json` go to `DATA_DIR/apps/<bundle id>/<build id>/`.

The web UI polls `GET /api/jobs/<id>?since=<n>` once per second; the response contains the full job
state plus only the log lines the client has not seen yet.

## Persistence

| Path | Content |
|---|---|
| `jobs/<id>.json` | job state and log (rewritten at most once per second while running) |
| `jobs/<id>.png` | app icon extracted during inspection |
| `apps/<bundle>/<build>/` | `app.ipa`, `icon.png`, `meta.json` (with the install token); the newest build also keeps `source.ipa`. `KEEP_BUILDS` limits builds per app (default `-1`: keep all) |
| `profiles/` | the last downloaded profile per App ID |
| `uploads/<id>/` | Partial IPA and metadata. Sessions expire after 24 hours without writes and are swept hourly. |
| `work/<job>/` | upload and unpacked app; deleted when the job finishes |

On start, jobs that were running are marked as failed and orphaned work folders are removed. Jobs
waiting for options survive restarts: the app is unpacked again when the user continues.

## Design decisions

- **Sequential worker.** Signing is disk- and CPU-heavy and provisioning mutates the developer
  account; running jobs one after the other keeps both predictable.
- **Never change existing App IDs beyond Push.** Changing capabilities invalidates every profile of
  that App ID, which would break other installs. New App IDs get the capabilities the app needs.
- **Verification reads the ZIP, not the binary text.** Entitlements come from the code-signature blob
  of every Mach-O slice; many apps embed their original entitlements as plain data.
- **No JavaScript build step.** The UI is server-rendered Jinja2 plus small vanilla JS files so
  contributors can change it without a Node toolchain.
