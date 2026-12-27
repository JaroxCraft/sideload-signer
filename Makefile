# Every command of this project. `make` lists them.
COMPOSE := docker compose -f compose.dev.yaml

.PHONY: help \
	dev stop logs setup-code dev-test image benchmark \
	install run watch build test lint format check \
	website-install website-dev website-build website-preview

# Printed by make itself: a process for every line is slow on Windows.
define HELP
App in Docker
  dev              Start the app and print its address
  stop             Stop it
  logs             Follow its output
  setup-code       Show the code for the first login
  dev-test         Run all tests inside the started app
  image            Build the production image
  benchmark        Measure how long signing takes, next to zsign
App with Rust and Bun
  install          Install the frontend tools
  run              Start the app with its data in ./data
  watch            Rebuild the browser files on every change
  build            Build the program for production
  test             Run all tests
  lint             Check formatting, types and common mistakes
  format           Format all sources
  check            Run lint and test
Website with Bun
  website-install  Install its tools
  website-dev      Start it with live reload
  website-build    Build it and check its links
  website-preview  Show the built website
endef

help:
	@$(info $(HELP)):

# App in Docker

dev:
	$(COMPOSE) up --build --wait
	@$(COMPOSE) port web 8000

stop:
	$(COMPOSE) down

logs:
	$(COMPOSE) logs -f

setup-code:
	$(COMPOSE) exec -u app web cat /data/private/setup-code

dev-test:
	$(COMPOSE) exec web cargo test --locked

image:
	docker build -t sideload-signer:local .

# zsign is only published for x86-64, and both programs have to run on the same kind of processor.
# The name makes a second run fail at once, because both would write to the same folder.
benchmark:
	docker build --platform linux/amd64 -t sideload-signer-benchmark -f benchmark/Dockerfile .
	docker run --rm --platform linux/amd64 --name sideload-signer-benchmark \
		-v sideload-signer-benchmark:/work sideload-signer-benchmark

# App with Rust and Bun

install:
	bun install --frozen-lockfile

# The browser files, which the program contains.
static/app.js: $(wildcard frontend/* frontend/style/*) package.json bun.lock
	bun frontend/build.ts

run: export DATA_DIR ?= ./data
run: static/app.js
	cargo run --locked

watch:
	bun frontend/build.ts --watch

build: static/app.js
	cargo build --release --locked

test: static/app.js
	cargo test --locked

lint: static/app.js
	bun x prettier --check frontend
	bun x tsc
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings

format:
	bun x prettier --write frontend
	cargo fmt

check: lint test

# Website

website-install:
	cd website && bun install --frozen-lockfile

website-dev:
	cd website && bun run dev

website-build:
	cd website && bun run build

website-preview:
	cd website && bun run preview
