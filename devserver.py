"""Local-only ASGI factory. Not included in the production wheel or runtime image."""

import os
import time

from sideload_signer.config import Settings
from sideload_signer.services import Services
from sideload_signer.web.app import HERE, create_app


def create():
    url = f"http://127.0.0.1:{os.getenv('DEV_PORT', '8790')}"
    services = Services.build(Settings.from_env(default_url=url))
    app = create_app(services, development=True)
    started = time.time_ns()

    @app.get("/__dev/revision")
    def revision():
        # Polling works across Docker Desktop bind mounts without filesystem events.
        files = sorted(
            (p.name, p.stat().st_mtime_ns)
            for folder in ("static", "templates")
            for p in (HERE / folder).iterdir()
            if p.is_file()
        )
        return str(hash((started, tuple(files))))

    services.runner.start()
    return app
