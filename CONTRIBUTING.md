# Contributing

Thanks for helping! Bug reports with a job log (download it from the job page; it contains no secrets)
are just as welcome as pull requests.

## Setup

```sh
git clone https://github.com/JaroxCraft/sideload-signer && cd sideload-signer
python3 -m venv .venv && .venv/bin/pip install -e ".[dev]"
.venv/bin/pytest
```

The unit tests need neither zsign nor an Apple account: they build synthetic Mach-O files, profiles
and IPAs (`tests/builders.py`). For an end-to-end run you need a zsign build with the patch from
`zsign/` applied, a Distribution certificate and an App Store Connect API key:

```sh
export PUBLIC_URL=http://127.0.0.1:8000 COOKIE_SECURE=0 DATA_DIR=./data ZSIGN=/path/to/zsign \
       CERT_P12=... CERT_P12_PASSWORD_FILE=... ASC_KEY_ID=... ASC_ISSUER_ID=... ASC_KEY_FILE=... \
       APP_PASSWORD=dev-password LOG_LEVEL=DEBUG
.venv/bin/sideload-signer
```

## Checks

Every pull request runs:

```sh
ruff check src tests
ruff format --check src tests
mypy
pytest
npx prettier@3 --check "src/sideload_signer/web/static/*.{js,css}"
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
