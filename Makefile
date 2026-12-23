COMPOSE := docker compose -f compose.dev.yaml
DEV_URL = http://$(or $(shell $(COMPOSE) port web 8000),$(error Cannot find the development port. Run make dev first))

ifeq ($(OS),Windows_NT)
OPEN := cmd.exe /c start ""
else
OPEN = $(if $(filter Darwin,$(shell uname -s)),open,xdg-open)
endif

.PHONY: help install dev url open stop logs setup-code docker-build build test lint format check check-rust check-frontend website check-website

help:
	@echo Docker development
	@echo   dev           Start the development stack and print its URL
	@echo   url           Print the running development URL
	@echo   open          Open the development URL in your browser
	@echo   setup-code    Show the initial login code
	@echo   logs          Follow development logs
	@echo   stop          Stop the development stack
	@echo   docker-build  Build the local runtime image
	@echo Native development with Rust and Bun
	@echo   install       Install the frontend and website tools
	@echo   build         Build browser assets and the program
	@echo   test          Build assets and run all tests
	@echo   lint          Check formatting, types and common mistakes
	@echo   format        Format all sources
	@echo   check         Run all checks and tests
	@echo Website and documentation with Bun
	@echo   website       Preview the website with live reload
	@echo   check-website Build the website and check its links

dev:
	$(COMPOSE) up --build --wait
	@$(MAKE) --no-print-directory url

# Wait for startup even when running make -j dev open.
ifneq ($(filter dev,$(MAKECMDGOALS)),)
url open: dev
endif

url:
	@echo $(DEV_URL)

open:
	@$(OPEN) "$(DEV_URL)"

setup-code:
	$(COMPOSE) exec -u app web cat /data/private/setup-code

logs:
	$(COMPOSE) logs -f

stop:
	$(COMPOSE) down

docker-build:
	docker build --target runtime -t sideload-signer:local .

install:
	bun install --frozen-lockfile
	cd website && bun install --frozen-lockfile

static/app.js: $(wildcard frontend/*) bun.lock
	bun run build

build: static/app.js
	cargo build --release --locked

test: static/app.js
	cargo test --locked

check-rust: static/app.js
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings

check-frontend:
	bun run check

lint: check-rust check-frontend

format:
	cargo fmt
	bun run prettier --write frontend

website:
	cd website && bun run dev

check-website:
	cd website && bun run build

check: lint test check-website
