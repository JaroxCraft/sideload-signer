# Contributing

Thanks for helping! Bug reports with a job log (download it from the job page; it contains no secrets)
are just as welcome as pull requests.

## Docker development

Install Docker Engine with Compose v2 or Docker Desktop using Linux containers. From the checkout:

```sh
docker compose up --build
# In another terminal:
docker compose run --rm web python -m pytest -p no:cacheprovider
docker compose run --rm web ruff check --no-cache src tests devserver.py
docker compose run --rm web mypy --cache-dir=/tmp/mypy
docker compose down
```

Open http://127.0.0.1:8790 (`local-preview`). Set `DEV_PORT` in `.env` to change the host port.
Preview uses the real upload and inspection pipeline, but has no signing tools or Apple secrets.
Do not expose it beyond localhost. Source files are mounted read-only. Saving templates, JS or CSS
refreshes the browser; saving Python under `src` restarts the worker and refreshes the browser.
This can discard unsaved form values and interrupt jobs. Rebuild after dependency or Dockerfile
changes. Restart for changes to `devserver.py`. Named volumes persist after `down`.

Signing builds zsign from the `zsign/upstream` submodule, so fetch it once with
`git submodule update --init` (or clone with `--recurse-submodules`).

For real signing, supply `ASC_KEY_ID` and `ASC_ISSUER_ID` in `.env` and put `AuthKey.p8`,
`distribution.p12`, `p12-password.txt` and `app-password.txt` in `secrets/`, readable by UID 1000.

```sh
docker compose -f compose.yaml -f compose.signing.yaml up --build
```

This uses a separate volume and the password from `app-password.txt`. It can change Apple resources.
Local HTTP is for development; OTA installation requires a reachable, trusted HTTPS deployment.

## Publishing and rollback

Use Conventional Commits, including the title when squash-merging. On `main`, the workflow runs
checks, publishes `edge` and `sha-<12 characters>` and lets Release Please maintain a release PR.
Review the generated changelog and version changes in `pyproject.toml`, the package and the
manifest. No manual version bump is needed. Merge the release PR to create the Git tag and GitHub
release. The same workflow passes that tag to Docker Metadata Action to publish the full version,
minor, major and `latest`. A manual stable tag matching the package version publishes **only** the
exact version, so maintenance backfills cannot replace moving aliases.

Keep **Allow GitHub Actions to create and approve pull requests** enabled under Settings → Actions
→ General. The workflow does not approve or merge PRs. It uses the built-in token, so do not rely
on its bot-created tags starting a second workflow. The initial manifest starts at `2.2.0` and
`bootstrap-sha` excludes already documented history from the first release.

For deployments use a separate directory with `compose.example.yaml` copied to `compose.yaml`.
Set `SIGNER_VERSION` in that directory's `.env` to an existing exact version, then run
`docker compose pull && docker compose up -d`. To roll back, repeat with the previous version
after checking data compatibility. Publishing an image does not restart a deployment.

## Native setup (optional)

```sh
git clone --recurse-submodules https://github.com/JaroxCraft/sideload-signer && cd sideload-signer
uv sync   # creates .venv from uv.lock, dev tools included
.venv/bin/pytest
```

Dependencies are locked in `uv.lock`. After changing them in `pyproject.toml`, run `uv lock` and
commit both files; CI fails when the lockfile is out of date.

The unit tests need neither zsign nor an Apple account: they build synthetic Mach-O files, profiles
and IPAs (`tests/builders.py`). For an end-to-end run you need a zsign build of `zsign/upstream` with the
patch from `zsign/` applied, a Distribution certificate and an App Store Connect API key:

```sh
export PUBLIC_URL=http://127.0.0.1:8000 COOKIE_SECURE=0 DATA_DIR=./data ZSIGN=/path/to/zsign \
       CERT_P12=... CERT_P12_PASSWORD_FILE=... ASC_KEY_ID=... ASC_ISSUER_ID=... ASC_KEY_FILE=... \
       APP_PASSWORD=dev-password LOG_LEVEL=DEBUG
.venv/bin/sideload-signer
```

## Checks

Feature branch pushes without an open pull request do not start CI. Opening, reopening or
updating a pull request runs one workflow and cancels outdated runs for that PR. Main and
release tags run the checks in the image publishing workflow before pushing to GHCR.

Every pull request runs:

```sh
ruff check src tests
ruff format --check src tests
mypy
pytest
bunx --bun prettier@3 --check "src/sideload_signer/web/static/*.{js,css}"
docker build .
```

## Conventions

- **Commits** follow [Conventional Commits](https://www.conventionalcommits.org) (`feat:`, `fix:`,
  `docs:`, `refactor:`, `test:`, `chore:`).
- **Code, comments, docs and UI text are in English.**
- Keep the defaults safe: a change must never make an IPA fail that signed before. Prefer repairing
  or removing a broken extension (with a warning) over failing the job.
- New options go into `SigningOptions` (with validation and a label in `summary()`), the review form
  in `job.html`/`job.js`, and `docs/advanced-options.md`.
- Log with `logging.getLogger(__name__)`; user-visible job messages go through `JobStore.write()`
  so they appear in the UI and the service log.
- Never log secrets. zsign output is filtered for the certificate password.

## Architecture

See [docs/architecture.md](docs/architecture.md) for the module layout and the job pipeline.
