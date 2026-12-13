# Contributing

Thanks for helping! Bug reports with a job log (download it from the job page; it contains no secrets)
are just as welcome as pull requests.

## Docker development

Install Git, GNU Make and either Docker Engine with Compose v2 or Docker Desktop using Linux
containers. Docker provides Python and Bun. From the repository root, run the following
command to initialize the pinned zsign submodule, build the stack and wait for it to be ready.

```sh
make dev
```

`make dev` prints the URL Docker published for the web service. Use `make url` to print it
again or `make open` to launch your default browser. To start the stack and open the
browser in one step, run `make dev open`. On Linux, opening the browser requires `xdg-open`.

For your first login, retrieve the one-time setup code from the running container.

```sh
make setup-code
```

Open the printed URL and enter the setup code to create your login. Set `DEV_PORT`
in `.env` to change the host port. Keep development on localhost. Use `make logs` to
follow output and `make stop` to shut down the stack.

To run checks inside Docker without installing local tools, use Compose directly after
`make dev`. The [Make targets for checks](#checks) run on the host.

```sh
docker compose -f compose.dev.yaml run --rm web python -m pytest -p no:cacheprovider
docker compose -f compose.dev.yaml run --rm web ruff check --no-cache src tests devserver.py
docker compose -f compose.dev.yaml run --rm web mypy --cache-dir=/tmp/mypy
```

The development image includes zsign. Before you add credentials, **Apps** lets you inspect
IPAs. Finish or cancel pending jobs before saving credentials in **Settings**. Signing can
change Apple resources. OTA installation requires a reachable, trusted HTTPS deployment.

Source files are mounted read-only. Saving templates, JS or CSS refreshes the browser.
Saving Python under `src` restarts the worker and refreshes the browser. This can discard
unsaved form values and interrupt jobs. Run `make stop` followed by `make dev` after changes
to dependencies, the Dockerfile or `devserver.py`. Development data persists in `./data-dev/`.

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

For deployments use a separate directory with a copy of `compose.yaml`.
Set `SIGNER_VERSION` in that directory's `.env` to an existing exact version, then run
`docker compose pull && docker compose up -d`. To roll back, repeat with the previous version
after checking data compatibility. Publishing an image does not restart a deployment.

## Native setup (optional)

Install GNU Make, uv and Bun. From an existing checkout, skip the clone step.

```sh
git clone https://github.com/JaroxCraft/sideload-signer && cd sideload-signer
make install  # install locked Python and frontend dependencies
make test     # build browser assets and run pytest
```

Dependencies are locked in `uv.lock`. After changing them in `pyproject.toml`, run `uv lock` and
commit both files; CI fails when the lockfile is out of date.

The unit tests need neither zsign nor an Apple account: they build synthetic Mach-O files, profiles
and IPAs (`tests/builders.py`). For a native end-to-end run, fetch the pinned zsign source
with `make submodules`. You need a zsign build of `zsign/upstream` with the
patch from `zsign/` applied, a Distribution certificate and an App Store Connect API key:

```sh
DATA_DIR=./data ZSIGN=/path/to/zsign .venv/bin/sideload-signer
```

Open http://127.0.0.1:8000 and complete setup in Settings.

## Frontend

Edit the TypeScript and CSS in `frontend/`. Run `make build` to check types and write the
browser assets to `src/sideload_signer/web/static/`, together with Inter from
`@fontsource-variable/inter` for browsers without Apple's system font. Those files are built, not
committed: the Docker image builds them in a Bun stage and ships only the output, and the
development Compose file runs `bun run dev`, which rebuilds them on every change in `frontend/`.
CSS updates in place and Turbo replaces the page for template edits. Script changes and
Python restarts defer a full page reload while the tab holds an IPA for upload.
For native development, run `make install` once, then `make build` before starting the app.
Use `bun run dev` to watch for changes. Python packages built from a checkout include the
generated assets. Run `make format` to format both frontend and Python sources.

## Checks

Feature branch pushes without an open pull request do not start CI. Opening, reopening or
updating a pull request runs one workflow and cancels outdated runs for that PR. Main and
release tags run the checks in the image publishing workflow before pushing to GHCR.

With GNU Make, uv and Bun installed, run the same native checks as CI from the repo root:

```sh
make install  # install locked dependencies
make check    # lint, check formatting and types, build assets and run pytest
```

For individual checks, use `make lint` for linting and formatting checks, `make typecheck`
for mypy and TypeScript, or `make test` to rebuild assets and run pytest. Run `make help`
to see the common targets.

Pull requests split the native checks into Python and frontend jobs. The separate
Docker job tests setup and live reload, then builds the runtime image. To build the
image locally, run `make docker-build`. Like `make dev`, it runs `make submodules` automatically.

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
