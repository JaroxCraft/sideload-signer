COMPOSE := docker compose -f compose.dev.yaml
PY_SOURCES := src tests devserver.py

.PHONY: help install dev stop logs setup-code docker-build build test lint format typecheck check
.PHONY: submodules install-frontend lint-python typecheck-python check-frontend

help:
	@echo Docker development
	@echo   submodules    Initialize and update pinned Git submodules
	@echo   dev           Build and start the development stack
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
