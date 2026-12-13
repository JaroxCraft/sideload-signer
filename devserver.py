"""Local-only ASGI factory. Not included in the production wheel or runtime image."""

import hashlib
import os
import time

from sideload_signer.config import Settings
from sideload_signer.services import Services
from sideload_signer.web.app import HERE, create_app


def create():
    """The app as the development server runs it. Without signing set up, apps can still be uploaded and read."""
    url = f"http://127.0.0.1:{os.getenv('DEV_PORT', '8790')}"
    services = Services.build(Settings.from_env(default_url=url))
    app = create_app(services, development=True)
    started = time.time_ns()

    @app.get("/__dev/revision")
    def revision():
        """Changes whenever a page file changes, so the browser knows to reload."""
        # Polling works across Docker Desktop bind mounts (folders shared from the computer into the
        # container) without filesystem events. The "hash" is just a fingerprint that changes with the files.
        files = _page_files_and_change_times()

        def revision_for(extension):
            changes = [(name, stamp) for name, stamp in files if name.endswith(extension)]
            return hashlib.sha256(str(changes).encode()).hexdigest()

        return {
            "css": revision_for(".css"),
            "scripts": f"{started}-{revision_for('.js')}",
            "templates": revision_for(".html"),
        }

    services.runner.start()
    return app


def _page_files_and_change_times():
    """Every page file with the time it last changed, to notice edits."""
    return sorted(
        (path.name, path.stat().st_mtime_ns)
        for folder in ("static", "templates")
        for path in (HERE / folder).iterdir()
        if path.is_file()
    )
