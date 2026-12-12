"""The signing pipeline and the background worker that runs it.

Jobs are processed one at a time (signing is CPU- and disk-heavy, and the developer account is a
shared resource). The pipeline is written so that the default settings always produce an installable
app: problems with individual extensions remove that extension (with a warning) instead of failing
the whole job. Only problems with the app itself are fatal.
"""

from __future__ import annotations

import logging
import queue
import shutil
import threading
import time
from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

from .apple.provisioning import ProvisionedBundle, Provisioner, ProvisioningError
from .config import Settings
from .ipa.icon import extract_icon, peek_ipa
from .ipa.model import AppInfo
from .ipa.reader import IpaError, extract_ipa, inspect_app
from .jobs import Job, JobState, JobStore, StageState
from .library import Build, Library, Preferences
from .signing import fixes
from .signing.options import OptionsError, SigningOptions
from .signing.prepare import prepare
from .signing.tweaks import TweakError, prepare_tweaks
from .signing.verify import verify_signed
from .signing.zsign import SignRequest, ZSign, ZSignError

log = logging.getLogger(__name__)
MAX_SIGN_ATTEMPTS = 3


class JobCancelled(Exception):
    pass


class JobFailed(Exception):
    """A fatal, user-facing error."""


def choose_primary_app_group(
    main_groups: list[str], groups_by_bundle: dict[str, list[str]], main_bundle_id: str
) -> str:
    """Pick the app group that every bundle should list first.

    Tweaks such as zxPluginsInject redirect all app-group access into the *first* entitled group of
    each process, so app and extensions only share data when that group is the same everywhere.
    Prefer the group most bundles have, then ``group.<bundle id>.*``, then the app's own order.
    """
    if not main_groups:
        return ""
    counts = Counter(g for groups in groups_by_bundle.values() for g in set(groups))
    prefix = f"group.{main_bundle_id}."

    def rank(item: tuple[int, str]) -> tuple[int, int, int]:
        index, group = item
        own = group == prefix[:-1] or group.startswith(prefix)
        return (-counts[group], 0 if own else 1, index)

    return min(enumerate(main_groups), key=rank)[1]


@dataclass(slots=True)
class JobContext:
    """Runtime state of one job (not persisted)."""

    work: Path
    upload: Path
    app: AppInfo | None = None
    options: SigningOptions = field(default_factory=SigningOptions)
    use_saved_options: bool = True  # apply the options remembered for this app, if any
    cancel: threading.Event = field(default_factory=threading.Event)

    @property
    def root(self) -> Path:
        return self.work / "root"

    @property
    def attachments(self) -> Path:
        return self.work / "attachments"


class Runner:
    """Owns the worker thread and runs pipeline phases for queued jobs."""

    def __init__(
        self,
        settings: Settings,
        store: JobStore,
        library: Library,
        provisioner: Provisioner,
        zsign: ZSign,
        preferences: Preferences,
    ):
        self.settings = settings
        self.store = store
        self.library = library
        self.preferences = preferences
        self.provisioner = provisioner
        self.zsign = zsign
        self._queue: queue.Queue[str] = queue.Queue()
        self._contexts: dict[str, JobContext] = {}
        self._thread = threading.Thread(target=self._loop, name="signer", daemon=True)
        self.busy_job: str | None = None

    def start(self) -> None:
        self._thread.start()

    # --- public API ------------------------------------------------------------------------

    def work_dir(self, job_id: str) -> Path:
        return self.settings.work_dir / job_id

    def submit(self, job: Job, upload: Path, options: SigningOptions | None = None) -> None:
        """Queue a job. ``options=None`` means: the app's saved options, or the defaults."""
        ctx = JobContext(work=self.work_dir(job.id), upload=upload)
        if options is not None:
            ctx.options = options
            ctx.use_saved_options = False
            job.options = options.to_dict()
        self._contexts[job.id] = ctx
        self._peek(job, upload)
        self.store.add(job)
        self._queue.put(job.id)

    def _peek(self, job: Job, upload: Path) -> None:
        """Name, version and icon straight from the ZIP, so the UI can show them while the job waits."""
        info, job.has_icon = peek_ipa(upload, self.store.icon_path(job.id))
        if info:
            job.app = {
                "name": str(info.get("CFBundleDisplayName") or info.get("CFBundleName") or ""),
                "bundle_id": str(info.get("CFBundleIdentifier") or ""),
                "version": str(info.get("CFBundleShortVersionString") or ""),
                "build": str(info.get("CFBundleVersion") or ""),
                "preliminary": True,
            }

    def continue_with(self, job: Job, options: SigningOptions, remember: bool = False) -> None:
        if job.state is not JobState.REVIEW:
            raise OptionsError("This job is not waiting for options.")
        ctx = self._context(job)
        ctx.options = options
        ctx.use_saved_options = False
        job.options = options.to_dict()
        app_id = str(job.app.get("bundle_id", ""))
        if remember and app_id:
            self.preferences.set(app_id, options.remembered())
            job.saved_options = options.remembered()
            self.store.write(job, "info", f"Saved these options for future versions of {job.app.get('name', app_id)}.")
        job.review_requested = False
        job.state = JobState.QUEUED
        self.store.save(job, force=True)
        self._queue.put(job.id)

    def cancel(self, job: Job) -> None:
        ctx = self._contexts.get(job.id)
        if ctx:
            ctx.cancel.set()
        if job.state in (JobState.QUEUED, JobState.REVIEW):
            self._finish(job, JobState.CANCELLED, "Cancelled.")

    def queue_position(self, job_id: str) -> int:
        with self._queue.mutex:
            pending = list(self._queue.queue)
        return pending.index(job_id) + 1 if job_id in pending else 0

    # --- worker ----------------------------------------------------------------------------

    def _context(self, job: Job) -> JobContext:
        ctx = self._contexts.get(job.id)
        if ctx is None:  # e.g. a job left in review across a restart
            ctx = JobContext(work=self.work_dir(job.id), upload=self.work_dir(job.id) / "upload.ipa")
            self._contexts[job.id] = ctx
        return ctx

    def _loop(self) -> None:
        while True:
            job_id = self._queue.get()
            job = self.store.get(job_id)
            if job is None or job.state.finished:
                continue
            self.busy_job = job_id
            try:
                self._run(job)
            except Exception:  # never let the worker die
                log.exception("Unexpected error in job %s", job_id, extra={"job_id": job_id})
                self._finish(job, JobState.FAILED, "Unexpected internal error; see the service log.")
            finally:
                self.busy_job = None

    def _run(self, job: Job) -> None:
        ctx = self._context(job)
        job.state = JobState.RUNNING
        self.store.save(job, force=True)
        try:
            if ctx.app is None:
                self._inspect(job, ctx)
                if job.review_requested:
                    job.state = JobState.REVIEW
                    self.store.write(job, "info", "Waiting for your options.")
                    self.store.save(job, force=True)
                    return
            self._sign(job, ctx)
        except JobCancelled:
            self._finish(job, JobState.CANCELLED, "Cancelled.")
        except (JobFailed, IpaError, OptionsError, TweakError) as exc:
            self._finish(job, JobState.FAILED, str(exc))
        except ProvisioningError as exc:
            self._finish(job, JobState.FAILED, str(exc))

    def _finish(self, job: Job, state: JobState, message: str) -> None:
        job.state = state
        job.finished = time.time()
        if state is not JobState.DONE:
            job.error = message
            for stage in job.stages:
                if stage.state is StageState.RUNNING:
                    stage.state = StageState.FAILED if state is JobState.FAILED else StageState.SKIPPED
                    stage.finished = time.time()
        self.store.write(job, "error" if state is JobState.FAILED else "info", message)
        self.store.save(job, force=True)
        self._contexts.pop(job.id, None)
        shutil.rmtree(self.work_dir(job.id), ignore_errors=True)

    def _add_fix(self, job: Job, fix: fixes.Fix) -> None:
        if all(existing.get("key") != fix.key for existing in job.fixes):
            job.fixes.append(fix.to_dict())
            self.store.save(job, force=True)

    def _check_cancel(self, ctx: JobContext) -> None:
        if ctx.cancel.is_set():
            raise JobCancelled

    # --- phases ----------------------------------------------------------------------------

    def _inspect(self, job: Job, ctx: JobContext) -> None:
        store = self.store
        store.start_stage(job, "extract")
        if ctx.root.exists():
            shutil.rmtree(ctx.root)
        ctx.root.mkdir(parents=True)
        last = [0.0]

        def progress(done: int, total: int) -> None:
            if time.monotonic() - last[0] > 0.5:
                last[0] = time.monotonic()
                store.stage_progress(job, "extract", done / total, f"{done / 1e6:.0f} of {total / 1e6:.0f} MB")
                self._check_cancel(ctx)

        started = time.monotonic()
        extract_ipa(ctx.upload, ctx.root, progress)
        unpacked = sum(p.stat().st_size for p in ctx.root.rglob("*") if p.is_file())
        store.finish_stage(job, "extract", f"{unpacked / 1e6:.0f} MB in {time.monotonic() - started:.1f} s")

        store.start_stage(job, "inspect")
        app = inspect_app(ctx.root)
        main = app.main
        if main.encrypted:
            raise JobFailed("The app is still FairPlay-encrypted (downloaded from the App Store). Use a decrypted IPA.")
        ctx.app = app
        job.app = app.to_dict()
        job.has_icon = extract_icon(app.app_path, self.store.icon_path(job.id))
        job.saved_options = self.preferences.get(app.bundle_id)
        if job.saved_options and ctx.use_saved_options and not job.review_requested:
            try:
                ctx.options = SigningOptions.from_dict(job.saved_options)
            except OptionsError as exc:
                store.warn(job, f"Your saved options for this app are invalid and were ignored ({exc}).")
            else:
                job.options = ctx.options.to_dict()
                summary = "; ".join(ctx.options.summary()) or "defaults"
                store.write(job, "info", f"Using the options you saved for {app.name}: {summary}")
        kinds = Counter(str(b.kind) for b in app.nested)
        store.write(
            job,
            "info",
            f"{app.name} {app.version} ({app.bundle_id}), minimum iOS "
            f"{app.minimum_os or '?'}, {len(app.nested)} nested bundle(s)",
        )
        for bundle in app.nested:
            extra = f" [{bundle.extension_point}]" if bundle.extension_point else ""
            problems = f" – {', '.join(bundle.problems)}" if bundle.problems else ""
            store.write(job, "debug", f"  {bundle.relpath}: {bundle.bundle_id}{extra}{problems}")
        if app.injected_dylibs:
            store.write(job, "info", "Non-system libraries: " + ", ".join(Path(d).name for d in app.injected_dylibs))
        if app.redirects_app_groups:
            store.write(job, "info", "This app redirects app groups (zxPluginsInject); shared groups will be aligned.")
        summary = ", ".join(f"{n} {k.replace('_', ' ')}{'s' if n != 1 else ''}" for k, n in kinds.items())
        summary = summary or "no extensions"
        store.finish_stage(job, "inspect", summary)

    def _sign(self, job: Job, ctx: JobContext) -> None:
        if ctx.app is None:
            raise JobFailed("The app was not inspected yet.")
        store, app, options = self.store, ctx.app, ctx.options
        excluded: set[str] = set()
        for attempt in range(1, MAX_SIGN_ATTEMPTS + 1):
            if attempt > 1:
                # Start over from the upload so no half-signed state leaks into the retry.
                store.write(job, "info", f"Retrying without: {', '.join(sorted(excluded))}")
                self._inspect(job, ctx)
                app = ctx.app
                if app is None:
                    raise JobFailed("The app could not be inspected again.")
            attempt_options = SigningOptions.from_dict(options.to_dict())
            attempt_options.remove_extensions = sorted(set(options.remove_extensions) | excluded)
            failed = self._sign_attempt(job, ctx, app, attempt_options)
            if not failed:
                return
            excluded |= failed
        raise JobFailed("Signing kept failing for some extensions; see the log.")

    def _sign_attempt(self, job: Job, ctx: JobContext, app: AppInfo, options: SigningOptions) -> set[str]:
        """Run prepare → provision → sign → verify. Returns extensions to drop on retry (empty = done)."""
        store = self.store
        job.fixes = []

        # Prepare --------------------------------------------------------------------------
        store.start_stage(job, "prepare")
        report = prepare(app, options, self.provisioner.team_id)
        job.changes = report.notes
        for note in report.notes:
            store.write(job, "info", note)
        for warning in report.warnings:
            store.warn(job, warning)
        tweaks_dylibs: list[Path] = []
        if options.inject:
            files = [ctx.attachments / name for name in options.inject]
            missing = [f.name for f in files if not f.is_file()]
            if missing:
                raise JobFailed(f"Tweak file(s) not uploaded: {', '.join(missing)}")
            tweaks = prepare_tweaks(files, app.app_path, ctx.work / "tweaks")
            tweaks_dylibs = tweaks.dylibs
            for item in tweaks.copied:
                store.write(job, "info", f"Added {item}")
            for warning in tweaks.warnings:
                store.warn(job, warning)
            store.write(job, "info", "Injecting " + ", ".join(d.name for d in tweaks_dylibs))
        store.finish_stage(job, "prepare", f"{len(app.bundles)} bundle(s) to sign")
        self._check_cancel(ctx)

        # Provision ------------------------------------------------------------------------
        store.start_stage(job, "provision")
        devices = self.provisioner.device_ids()
        store.write(job, "info", f"Devices: {', '.join(devices.values())}")
        provisioned: list[ProvisionedBundle] = []
        dropped: set[str] = set()
        for index, bundle in enumerate(app.bundles):
            self._check_cancel(ctx)
            store.stage_progress(job, "provision", index / len(app.bundles), bundle.bundle_id)
            try:
                result = self.provisioner.provision(
                    bundle, app.bundle_id, app.name, set(devices), say=lambda msg: store.write(job, "info", msg)
                )
            except ProvisioningError as exc:
                if exc.fatal:
                    raise
                store.warn(job, f"{bundle.relpath} could not be provisioned and was removed: {exc}")
                dropped.add(bundle.relpath)
                continue
            provisioned.append(result)
        job.provisioning = [p.to_dict() for p in provisioned]
        groups = {p.relpath: p.app_groups for p in provisioned}
        primary = choose_primary_app_group(groups.get("", []), groups, app.bundle_id)
        by_relpath = {b.relpath: b for b in app.bundles}
        for result in provisioned:
            if by_relpath[result.relpath].app_groups and not result.app_groups:
                name = fixes.extension_name(result.relpath) if result.relpath else app.name
                store.warn(job, f'{name} has no app group yet. See "Give {name} an app group" for how to fix it.')
                self._add_fix(
                    job,
                    fixes.group_missing(
                        app.name, result.relpath, result.app_id_identifier, result.app_id_resource, primary
                    ),
                )
        if dropped:
            store.finish_stage(job, "provision", f"{len(dropped)} extension(s) failed", StageState.FAILED)
            return dropped
        reused = sum(1 for p in provisioned if not p.created_profile)
        store.finish_stage(job, "provision", f"{len(provisioned)} profile(s), {reused} reused")
        self._check_cancel(ctx)

        # Sign -----------------------------------------------------------------------------
        store.start_stage(job, "sign")
        if primary:
            store.write(job, "info", f"Shared app group: {primary}")
        frameworks = sum(1 for _ in app.app_path.rglob("*.framework")) + len(app.bundles)
        output = ctx.work / "signed.ipa"
        output.unlink(missing_ok=True)
        meta_dir = ctx.work / "meta"
        shutil.rmtree(meta_dir, ignore_errors=True)
        icon = ctx.attachments / options.icon if options.icon else None
        signed = [0]

        def on_line(line: str) -> None:
            if line.startswith(">>> SignFolder"):
                signed[0] += 1
                store.stage_progress(
                    job, "sign", min(signed[0] / max(frameworks, 1), 0.95), line.split(":", 1)[-1].strip().split(",")[0]
                )
            elif line.startswith(">>> Archiving"):
                store.stage_progress(job, "sign", 0.96, "Compressing IPA")
            elif "moved to front" in line:
                store.write(job, "debug", line.lstrip("> "))
            elif line.lower().startswith((">>> warn", ">>> error")) or "failed" in line.lower():
                store.write(job, "warning", line.lstrip("> "))

        request = SignRequest(
            root=ctx.root,
            output=output,
            p12=self.settings.cert_p12,
            password=self.settings.cert_password,
            profiles=[p.profile_path for p in provisioned],
            inject=tweaks_dylibs,
            inject_into_extensions=options.inject_into_extensions,
            remove_dylibs=options.remove_dylibs,
            icon=icon if icon and icon.is_file() else None,
            primary_app_group=primary,
            zip_level=options.zip_level if options.zip_level is not None else self.settings.zip_level,
            metadata_dir=meta_dir,
        )
        try:
            sign_result = self.zsign.sign(request, on_line, cwd=ctx.work)
        except ZSignError as exc:
            for line in exc.output_tail[-10:]:
                store.write(job, "debug", line)
            raise JobFailed(str(exc)) from exc
        size_mb = output.stat().st_size / 1e6
        store.finish_stage(
            job, "sign", f"{sign_result.signed_bundles} items in {sign_result.seconds:.0f} s, {size_mb:.0f} MB"
        )

        # Verify ---------------------------------------------------------------------------
        store.start_stage(job, "verify")
        verify = verify_signed(output, app.redirects_app_groups)
        job.verify = verify.to_dict()
        for check in verify.bundles:
            label = check.relpath or "app"
            status = "ok" if check.ok else "FAILED: " + "; ".join(check.errors)
            push = f", push {check.aps_environment}" if not check.relpath else ""
            store.write(job, "info" if check.ok else "error", f"{label}: {check.app_id or '?'}{push} – {status}")
        for warning in verify.warnings:
            store.warn(job, warning)
        provisioned_by_relpath = {p.relpath: p for p in provisioned}
        for check in verify.bundles:
            if check.app_group_differs_from and check.relpath in provisioned_by_relpath:
                p = provisioned_by_relpath[check.relpath]
                name = fixes.extension_name(check.relpath)
                store.warn(job, f"{name} cannot see {app.name}'s data yet. See \"Let {name} see {app.name}'s data\".")
                self._add_fix(
                    job,
                    fixes.group_not_shared(
                        app.name,
                        check.relpath,
                        p.app_id_identifier,
                        p.app_id_resource,
                        check.first_app_group,
                        check.app_group_differs_from,
                    ),
                )
        failed = {c.relpath for c in verify.failed_bundles}
        if "" in failed:
            store.finish_stage(job, "verify", "the app itself failed", StageState.FAILED)
            raise JobFailed("The signed app failed verification; see the log.")
        if failed:
            store.finish_stage(job, "verify", f"{len(failed)} extension(s) failed", StageState.FAILED)
            return failed
        store.finish_stage(job, "verify", f"{len(verify.bundles)} bundle(s) ok")

        # Publish --------------------------------------------------------------------------
        store.start_stage(job, "publish")
        expires = min((p.profile_expires for p in provisioned), default=None)
        build = Build(
            build_id=Library.new_build_id(),
            bundle_id=app.bundle_id,
            name=app.name,
            version=app.version,
            build=app.build,
            job_id=job.id,
            source=job.filename,
            original_bundle_id=str(job.app.get("bundle_id", app.bundle_id)),
            minimum_os=app.minimum_os,
            options=options.summary(),
            warnings=list(job.warnings),
            changes=report.notes,
            provisioning=job.provisioning,
            verify=job.verify,
            profile_expires=expires.isoformat() if expires else "",
            signing_seconds=round(sign_result.seconds, 1),
            fixes=list(job.fixes),
            signing_options=options.to_dict(),
        )
        icon_file: Path | None = self.store.icon_path(job.id)
        if not job.has_icon or icon_file is None or not icon_file.is_file():
            icon_file = next((p for p in sorted(meta_dir.glob("*.png"))), None) if meta_dir.is_dir() else None
        self.library.add(build, output, icon_file, source=ctx.upload)
        job.build_id = build.build_id
        store.finish_stage(job, "publish", "ready to install")
        self._finish(job, JobState.DONE, f"Done: {app.name} {app.version} is ready to install.")
        return set()


def make_upload_callback(store: JobStore, job: Job) -> Callable[[int, float], None]:
    """Progress hook used while the upload streams in (bytes received, seconds elapsed)."""

    def update(received: int, seconds: float) -> None:
        job.upload = {
            "bytes": received,
            "seconds": round(seconds, 2),
            "mb_per_s": round(received / 1e6 / seconds, 2) if seconds else None,
        }
        store.save(job)

    return update
