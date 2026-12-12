"""Local-only ASGI factory. Not included in the production wheel or runtime image."""

import os
import shutil
import time
from pathlib import Path
from types import SimpleNamespace

from sideload_signer import __version__
from sideload_signer.config import Settings
from sideload_signer.jobs import JobStore
from sideload_signer.library import Library
from sideload_signer.pipeline import JobFailed, Runner
from sideload_signer.services import Services
from sideload_signer.web.app import HERE, create_app


class PreviewRunner(Runner):
    """Run the actual inspector, never provision or sign, even with review=0."""

    def _sign(self, job, ctx):
        raise JobFailed("Signing is disabled in preview mode.")


def preview_services():
    data = Path(os.environ["DATA_DIR"])
    settings = Settings(
        public_url=os.environ["PUBLIC_URL"],
        data_dir=data,
        cookie_secure=False,
        app_password="local-preview",  # noqa: S106 - public preview, never used in signing mode
        cert_p12=Path("/dev/null"),
        cert_password="",
        asc_key_id="",
        asc_issuer_id="",
        asc_key_file=Path("/dev/null"),
    )
    settings.ensure_dirs()
    store = JobStore(settings.jobs_dir)
    library = Library(settings.builds_dir)
    runner = PreviewRunner(settings, store, library, None, None)

    def status(refresh=False):
        disk = shutil.disk_usage(data)
        return {
            "version": __version__,
            "checked": time.time(),
            "zsign": "Disabled",
            "storage": {"library_bytes": library.disk_usage(), "free_bytes": disk.free, "total_bytes": disk.total},
        }

    return SimpleNamespace(settings=settings, runner=runner, store=store, library=library, status=status)


def create():
    preview = os.getenv("DEV_SIGNING") != "1"
    services = preview_services() if preview else Services.build(Settings.from_env())
    app = create_app(services, preview=preview, development=True)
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
