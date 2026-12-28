# Contributing

Thanks for helping! Bug reports with a job log (download it from the job page; it names your devices, so check it first)
are just as welcome as pull requests.

Every command is in the [Makefile](Makefile). `make` lists them, with those of the website apart from the rest.

## Docker development

Install Git, GNU Make and either Docker Engine with Compose v2 or Docker Desktop using Linux
containers. Docker provides Rust and Bun. From the repository root, run the following
command to build the stack and wait for it to be ready. The first start compiles every dependency.

```sh
make dev
```

`make dev` prints the address of the web service. Open it and choose a password. If `./data-dev/`
already holds credentials or apps but no password, the page asks for a code, which `make setup-code`
prints. Set `DEV_PORT`
in `.env` to change the host port. Keep development on localhost. Use `make logs` to
follow output and `make stop` to shut down the stack.

To run the tests inside Docker without installing local tools, use `make dev-test` after `make dev`.
The [checks](#checks) run on the host.

Before you add credentials you can inspect IPAs. Finish or cancel pending jobs before saving
credentials in **Settings**. Signing can change Apple resources. OTA installation requires a reachable,
trusted HTTPS deployment.

Source files are mounted read-only. Saving CSS updates the page in place. Saving a script reloads it.
Saving Rust compiles the program and starts it again, which can discard unsaved form values and interrupt
jobs. Run `make stop` followed by `make dev` after changes to frontend dependencies or the Dockerfile.
Development data persists in `./data-dev/`.

## Publishing and rollback

Use Conventional Commits, including the title when squash-merging. On `main`, the workflow runs
checks, publishes `edge` and `sha-<12 characters>` and lets Release Please maintain a release PR.
Review the generated changelog and version changes in `Cargo.toml`, `Cargo.lock` and the
manifest. No manual version bump is needed. Merge the release PR to create the Git tag and GitHub
release. The same workflow passes that tag to Docker Metadata Action to publish the full version,
minor, major and `latest`. A manual stable tag matching the package version publishes **only** the
exact version, so maintenance backfills cannot replace moving aliases.

Every published tag holds an x86-64 and an ARM64 image. `image.yml` builds each on a machine of its own
kind and publishes them together.

Keep **Allow GitHub Actions to create and approve pull requests** enabled under Settings → Actions
→ General. The workflow does not approve or merge PRs. It uses the built-in token, so do not rely
on its bot-created tags starting a second workflow.

For deployments use a separate directory with a copy of `compose.yaml`.
Set `SIGNER_VERSION` in that directory's `.env` to an existing exact version, then run
`docker compose pull && docker compose up -d`. To roll back, repeat with the previous version
after checking data compatibility. Publishing an image does not restart a deployment.

## Native setup (optional)

Install GNU Make, [Rust](https://rustup.rs) and Bun.

```sh
make install  # install the frontend tools
make test     # build browser assets and run all tests
```

The tests need no Apple account. They build small programs, IPAs and certificates on the spot and talk to
a stand-in for Apple's server (`tests/suite/support.rs`). To run the service itself, use
`make run` and open http://127.0.0.1:8000.

## Frontend

Edit the TypeScript and CSS in `frontend/`; the HTML is in `src/web/pages/`.
The commands that need them write the browser files to `static/`, together with the Onest typeface
and the [Lucide](https://lucide.dev) icons listed in `frontend/build.ts`.
They are not committed: the Docker image builds them, and release builds of the program contain them.
Debug builds read them from disk. `make watch` rebuilds them on every change.

## Website and documentation

The landing page and the documentation live in `website/`, an Astro project with its own dependencies.
The pages are Markdown files in `website/src/content/docs/`. The `slug` at the top of a page is its address, so a new
one needs `slug: docs/<name>`.

```sh
make website-install  # once
make website-dev      # live reload
make website-build    # build the site and check internal links
```

The steps of the setup in the app link to the headings in `setup.md`. When you rename one, rename the
other. Changes in `website/` alone do not cause a release.

The pictures of the app in `website/src/assets/app/` are SVG drawn from the running app. To renew one, open the
page in a browser, run `draw()` from `website/scripts/capture.js` once in a light and once in a dark scheme, and join
both with `merge()`.

Cloudflare builds and hosts the website, as set up in `website/wrangler.jsonc`. A push to `main` publishes it on
[sideload.jarox.dev](https://sideload.jarox.dev). Other branches of this repository get a preview.

## Checks

Feature branch pushes without an open pull request do not start CI. Opening, reopening or
updating a pull request runs the checks and cancels outdated runs for that PR. Main and
release tags run the checks in the image publishing workflow before pushing to GHCR.

With GNU Make, Rust and Bun installed, run the same checks as CI from the repo root:

```sh
make install website-install
make check          # formatting, clippy, types and all tests
make website-build  # the website and its links
```

`make lint` and `make test` run the parts of `make check`. A second job builds and starts the runtime image on x86-64 and ARM64. To build
that image locally, run `make image`. The development stack has a workflow of its own
(`development.yml`), which runs only when a file it depends on changes.

Once both jobs pass, the image is published as `ghcr.io/jaroxcraft/sideload-signer:pr-<number>` for
testing. Pull requests from forks are checked but not published, as GitHub gives them no write access.

## Benchmark

`make benchmark` signs four open-source apps with this code and with zsign, and prints the medians. It takes about
an hour. The results are in `website/src/content/docs/benchmark.md` and `website/src/pages/index.astro`;
change both together, and never mix numbers from different runs or computers in one chart.

## Conventions

* **Commits** follow [Conventional Commits](https://www.conventionalcommits.org) (`feat:`, `fix:`,
  `docs:`, `refactor:`, `test:`, `chore:`).
* **Code, comments, docs and UI text are in English.**
* Keep the defaults safe: a change must never make an IPA fail that signed before. Prefer repairing
  or removing a broken extension (with a warning) over failing the job.
* New options go into `SigningOptions` (with validation and a label in `summary()`), the form in
  `src/web/pages/review.rs`, `options()` in `frontend/review.ts` and
  `website/src/content/docs/signing-options.md`.
* The API documentation comes from the code: `#[utoipa::path]` and the comment on a handler, `ToSchema` and
  the comments on the fields of its answer. Register handlers with `routes!`; a test compares the result
  with real answers. [Scalar](https://scalar.com) shows it at `/api`.
* Anything read from an IPA, tweak or certificate needs a bound in `src/limits.rs` and a test in
  `tests/suite/hostile.rs`.
* Messages for the user go through `JobHandle::info()` and `warn()`, so they appear in the page and
  the service log. Never log secrets.

## Architecture

See [Architecture](website/src/content/docs/architecture.md) for the module layout and the job pipeline.
