"""Entry point: ``python -m sideload_signer`` or the ``sideload-signer`` console script."""

from __future__ import annotations

import logging
import os
import sys

import uvicorn
from fastapi import FastAPI

from .config import ConfigError, Settings
from .log import setup_logging


def create() -> FastAPI:
    """Build the site: a function a web server can also call itself (``uvicorn --factory ...:create``)."""
    from .services import Services
    from .web.app import create_app

    settings = Settings.from_env()
    setup_logging(settings.log_level, settings.log_format)
    services = Services.build(settings)
    services.runner.start()
    return create_app(services)


def main() -> None:
    """Build the site (stopping with a clear message if the settings are wrong), then start the web server."""
    try:
        app = create()
    except ConfigError as exc:
        setup_logging()
        logging.getLogger("sideload_signer").error("Configuration error: %s", exc)
        sys.exit(2)
    uvicorn.run(
        app,
        # 0.0.0.0 means "accept connections from any address", which is what a container needs.
        host=os.environ.get("HOST", "0.0.0.0"),  # noqa: S104 - runs inside a container
        port=int(os.environ.get("PORT", "8000")),
        # Trust the headers a reverse proxy adds (the real client address and https), from any proxy address.
        proxy_headers=True,
        forwarded_allow_ips="*",
        log_config=None,
        timeout_keep_alive=30,  # seconds to keep an idle connection open for the next request
    )


if __name__ == "__main__":
    main()
