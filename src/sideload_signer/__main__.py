"""Entry point: ``python -m sideload_signer`` or the ``sideload-signer`` console script."""

from __future__ import annotations

import logging
import os
import sys

import uvicorn

from .config import ConfigError, Settings
from .log import setup_logging


def create() -> object:
    """ASGI factory (``uvicorn --factory sideload_signer.__main__:create``)."""
    from .services import Services
    from .web.app import create_app

    settings = Settings.from_env()
    setup_logging(settings.log_level, settings.log_format)
    services = Services.build(settings)
    services.runner.start()
    return create_app(services)


def main() -> None:
    try:
        settings = Settings.from_env()
    except ConfigError as exc:
        setup_logging()
        logging.getLogger("sideload_signer").error("Configuration error: %s", exc)
        sys.exit(2)
    setup_logging(settings.log_level, settings.log_format)
    uvicorn.run(
        "sideload_signer.__main__:create",
        factory=True,
        host=os.environ.get("HOST", "0.0.0.0"),  # noqa: S104 - runs inside a container
        port=int(os.environ.get("PORT", "8000")),
        proxy_headers=True,
        forwarded_allow_ips="*",
        log_config=None,
        timeout_keep_alive=30,
    )


if __name__ == "__main__":
    main()
