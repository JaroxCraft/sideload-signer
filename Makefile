COMPOSE := docker compose -f compose.dev.yaml
DEV_URL = http://$(or $(shell $(COMPOSE) port web 8000),$(error Cannot find the development port. Run make dev first))
PY_SOURCES := src tests devserver.py

ifeq ($(OS),Windows_NT)
OPEN := cmd.exe /c start ""
else
OPEN = $(if $(filter Darwin,$(shell uname -s)),open,xdg-open)
endif

.PHONY: help install dev url open stop logs setup-code docker-build build test lint format typecheck check
.PHONY: submodules install-frontend lint-python typecheck-python check-frontend

help:
	@echo Docker development
	@echo   submodules    Initialize and update pinned Git submodules
	@echo   dev           Start the development stack and print its URL
	@echo   url           Print the running development URL
	@echo   open          Open the development URL in your browser
	@echo   setup-code    Show the initial login code
	@echo   logs          Follow development logs
	@echo   stop          Stop the development stack
	@echo   docker-build  Build the local runtime image
	@echo Native development with uv and Bun
	@echo   install       Install locked dependencies
	@echo   build         Build browser assets
	@echo   test          Build assets and run pytest
	@echo   lint          Check Python and frontend formatting and lint Python
	@echo   format        Format Python and frontend sources
	@echo   typecheck     Run mypy and TypeScript
	@echo   check         Run all native checks and tests

submodules:
	git submodule update --init --recursive

dev: submodules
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

docker-build: submodules
	docker build --target runtime -t sideload-signer:local .

install: install-frontend
	uv sync --locked

install-frontend:
	bun install --frozen-lockfile

build:
	bun run build

test: build
	uv run --locked pytest

lint-python:
	uv run --locked ruff check $(PY_SOURCES)
	uv run --locked ruff format --check $(PY_SOURCES)

lint: lint-python
	bun run prettier --check frontend

format:
	uv run --locked ruff format $(PY_SOURCES)
	bun run prettier --write frontend

typecheck-python:
	uv run --locked mypy

typecheck: typecheck-python
	bun run tsc

check-frontend:
	bun run check

check: lint-python typecheck-python check-frontend test
