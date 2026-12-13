"""The signing pipeline and the background worker that runs it.

Jobs are processed one at a time (signing is CPU- and disk-heavy, and the developer account is a
shared resource). The pipeline is written so that the default settings always produce an installable
app: problems with individual extensions remove that extension (with a warning) instead of failing
the whole job. Only problems with the app itself are fatal.

A job goes through these stages: upload → extract → inspect → (the user reviews the options) →
prepare → provision → sign → verify → publish.
"""

from __future__ import annotations

import logging
import queue
import shutil
import tempfile
import threading
import time
from collections import Counter
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

from .apple.provisioning import ProvisionedBundle, Provisioner, ProvisioningError
from .config import Settings
from .ipa.icon import extract_icon, peek_ipa
from .ipa.model import AppInfo, Bundle
from .ipa.reader import IpaError, extract_ipa, first_text, inspect_app
from .jobs import Job, JobState, JobStore, StageState
from .library import Build, Library
from .signing import fixes
from .signing.options import OptionsError, SigningOptions
from .signing.prepare import prepare
from .signing.tweaks import TweakError, prepare_tweaks
from .signing.verify import VerifyReport, verify_signed
from .signing.zsign import ARCHIVING_PREFIX, SIGN_FOLDER_PREFIX, SignRequest, SignResult, ZSign, ZSignError

log = logging.getLogger(__name__)

MAX_SIGN_ATTEMPTS = 3
# The "relative path" of the main app itself; its extensions have a path like "PlugIns/Share.appex".
MAIN_APP = ""
SECONDS_BETWEEN_PROGRESS_UPDATES = 0.5
# The progress bar stops here while zsign signs, and moves on once it starts compressing.
SIGNING_PROGRESS_LIMIT = 0.95
COMPRESSING_PROGRESS = 0.96
ZSIGN_LOG_LINES_SHOWN = 10


def pluralize(count: int, noun: str) -> str:
    """``1 profile``, ``2 profiles``."""
    return f"{count} {noun}{'' if count == 1 else 's'}"


def format_megabytes(size_in_bytes: float) -> str:
    return f"{size_in_bytes / 1e6:.0f} MB"


class JobCancelled(Exception):
    """The user cancelled the job while it was running."""


class JobFailed(Exception):
    """A fatal, user-facing error."""


# Errors whose message is written for the user, so it can be shown as the reason the job failed.
USER_FACING_ERRORS = (JobFailed, IpaError, OptionsError, TweakError, ProvisioningError)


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
    bundles_with_group = Counter(group for groups in groups_by_bundle.values() for group in set(groups))
    own_group = f"group.{main_bundle_id}"

    def preference(position_and_group: tuple[int, str]) -> tuple[int, int, int]:
        """The smallest tuple wins: compare the first number, then the second, then the third."""
        position, group = position_and_group
        is_own_group = group == own_group or group.startswith(own_group + ".")
        return (
            -bundles_with_group[group],  # 1st: the group listed by the most bundles (negative: more is better)
            0 if is_own_group else 1,  # 2nd: a group named after the app's own bundle id comes first
            position,  # 3rd: otherwise keep the order the app itself uses
        )

    return min(enumerate(main_groups), key=preference)[1]


@dataclass(slots=True)
class JobContext:
    """What the worker needs while it handles one job. Kept in memory only, never saved."""

    work: Path
    upload: Path
    options: SigningOptions = field(default_factory=SigningOptions)
    cancel_requested: threading.Event = field(default_factory=threading.Event)

    @property
    def attachments(self) -> Path:
        """Tweaks and icons the user added for this job."""
        return self.work / "attachments"

    @property
    def signed_ipa(self) -> Path:
        return self.work / "signed.ipa"

    @property
    def zsign_metadata(self) -> Path:
        """Where zsign writes facts about the signed app, such as its icon."""
        return self.work / "meta"


class Runner:
    """Owns the worker thread and runs pipeline phases for queued jobs."""

    def __init__(
        self,
        settings: Settings,
        store: JobStore,
        library: Library,
        provisioner: Provisioner | None,
        zsign: ZSign,
    ):
        self.settings = settings
        self.store = store
        self.library = library
        self.provisioner = provisioner
        self.zsign = zsign
        self._queue: queue.Queue[str] = queue.Queue()
        self._contexts: dict[str, JobContext] = {}
        self._thread = threading.Thread(target=self._work_forever, name="signer", daemon=True)
        self.busy_job: str | None = None

    def start(self) -> None:
        self._thread.start()

    # What the web pages call

    def work_dir(self, job_id: str) -> Path:
        return self.settings.work_dir / job_id

    def submit(self, job: Job, upload: Path, options: SigningOptions | None = None) -> None:
        """Queue a job. ``options=None`` means the defaults."""
        context = JobContext(work=self.work_dir(job.id), upload=upload)
        if options is not None:
            context.options = options
            job.options = options.to_dict()
        self._contexts[job.id] = context
        self._show_app_while_waiting(job, upload)
        self.store.add(job)
        self._queue.put(job.id)

    def _show_app_while_waiting(self, job: Job, upload: Path) -> None:
        """Name, version and icon straight from the ZIP, so the UI can show them while the job waits."""
        info, job.has_icon = peek_ipa(upload, self.store.icon_path(job.id))
        if info:
            job.app = {
                "name": first_text(info, "CFBundleDisplayName", "CFBundleName"),
                "bundle_id": first_text(info, "CFBundleIdentifier"),
                "version": first_text(info, "CFBundleShortVersionString"),
                "build": first_text(info, "CFBundleVersion"),
                "preliminary": True,
            }

    def continue_with(self, job: Job, options: SigningOptions) -> None:
        """Resume a job that waited for the user to review its options."""
        if job.state is not JobState.REVIEW:
            raise OptionsError("This job is not waiting for options.")
        context = self._context(job)
        context.options = options
        job.options = options.to_dict()
        job.review_requested = False
        job.state = JobState.QUEUED
        self.store.save(job, force=True)
        self._queue.put(job.id)

    def cancel(self, job: Job) -> None:
        """Stop a job: a running job stops at its next check, a waiting job stops right away."""
        context = self._contexts.get(job.id)
        if context:
            context.cancel_requested.set()
        if job.state in (JobState.QUEUED, JobState.REVIEW):
            self._finish(job, JobState.CANCELLED, "Cancelled.")

    def queue_position(self, job_id: str) -> int:
        """1 for the next job in line, 0 when the job is not waiting."""
        with self._queue.mutex:  # hold the queue's lock so nobody changes it while we copy the waiting jobs
            waiting = list(self._queue.queue)
        return waiting.index(job_id) + 1 if job_id in waiting else 0

    # The worker thread

    def _context(self, job: Job) -> JobContext:
        """The working files of a job, set up again if the service restarted meanwhile."""
        context = self._contexts.get(job.id)
        if context is None:  # e.g. a job left in review across a restart
            context = JobContext(work=self.work_dir(job.id), upload=self.work_dir(job.id) / "upload.ipa")
            self._contexts[job.id] = context
        return context

    def _work_forever(self) -> None:
        """Take jobs from the queue one after another, for as long as the service runs."""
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
        """Do the work of one job: read the app, wait for the user's settings if asked to, then sign it."""
        context = self._context(job)
        job.state = JobState.RUNNING
        self.store.save(job, force=True)
        try:
            # Thousands of small files are slow on Docker Desktop's shared folders, so unpack into a
            # temporary folder on the container's own disk instead of the job's working folder.
            with tempfile.TemporaryDirectory(prefix="sideload-") as scratch:
                app = self._inspect(job, context, Path(scratch) / "root")
                if job.review_requested:
                    self._wait_for_review(job)
                    return
                self._sign(job, context, app)
        except JobCancelled:
            self._finish(job, JobState.CANCELLED, "Cancelled.")
        except USER_FACING_ERRORS as exc:
            self._finish(job, JobState.FAILED, str(exc))

    def _wait_for_review(self, job: Job) -> None:
        job.state = JobState.REVIEW
        self.store.write(job, "info", "Waiting for your options.")
        self.store.save(job, force=True)

    def _finish(self, job: Job, state: JobState, message: str) -> None:
        """End a job with the given outcome, record why, and delete its working files."""
        job.state = state
        job.ended_at = time.time()
        if state is not JobState.DONE:
            job.error = message
            self._stop_running_stages(job, failed=state is JobState.FAILED)
        self.store.write(job, "error" if state is JobState.FAILED else "info", message)
        self.store.save(job, force=True)
        self._contexts.pop(job.id, None)
        shutil.rmtree(self.work_dir(job.id), ignore_errors=True)

    @staticmethod
    def _stop_running_stages(job: Job, failed: bool) -> None:
        for stage in job.stages:
            if stage.state is StageState.RUNNING:
                stage.state = StageState.FAILED if failed else StageState.SKIPPED
                stage.ended_at = time.time()

    def _add_fix(self, job: Job, fix: fixes.Fix) -> None:
        """Show the user how to fix something we cannot fix ourselves (each fix only once)."""
        if all(existing.get("key") != fix.key for existing in job.fixes):
            job.fixes.append(fix.to_dict())
            self.store.save(job, force=True)

    @staticmethod
    def _stop_if_cancelled(context: JobContext) -> None:
        if context.cancel_requested.is_set():
            raise JobCancelled

    # Reading the app: the extract and inspect stages

    def _inspect(self, job: Job, context: JobContext, root: Path) -> AppInfo:
        """Unpack the app into ``root`` and read what is inside."""
        self._extract_stage(job, context, root)
        return self._inspect_stage(job, root)

    def _extract_stage(self, job: Job, context: JobContext, root: Path) -> None:
        """Unpack the uploaded app into ``root``; when the user reviews first, only the files needed to show it."""
        store = self.store
        store.start_stage(job, "extract")
        if root.exists():
            shutil.rmtree(root)
        root.mkdir(parents=True)
        last_update = 0.0

        def show_progress(done: int, total: int) -> None:
            nonlocal last_update
            if time.monotonic() - last_update > SECONDS_BETWEEN_PROGRESS_UPDATES:
                last_update = time.monotonic()
                store.stage_progress(job, "extract", done / total, f"{done / 1e6:.0f} of {format_megabytes(total)}")
                self._stop_if_cancelled(context)

        started = time.monotonic()
        unpacked_bytes = extract_ipa(context.upload, root, show_progress, review_only=job.review_requested)
        self._stop_if_cancelled(context)
        store.finish_stage(job, "extract", f"{format_megabytes(unpacked_bytes)} in {time.monotonic() - started:.1f} s")

    def _inspect_stage(self, job: Job, root: Path) -> AppInfo:
        """Read what is inside the unpacked app and stop if it can never be signed."""
        store = self.store
        store.start_stage(job, "inspect")
        app = inspect_app(root)
        if app.main.encrypted:
            raise JobFailed("The app is still FairPlay-encrypted (downloaded from the App Store). Use a decrypted IPA.")
        job.app = app.to_dict()
        if not job.has_icon:
            job.has_icon = extract_icon(app.app_path, self.store.icon_path(job.id))
        self._log_app_summary(job, app)
        store.finish_stage(job, "inspect", _describe_nested_bundles(app.nested))
        return app

    def _log_app_summary(self, job: Job, app: AppInfo) -> None:
        """Write a short description of the app and its parts into the job log."""
        store = self.store
        store.write(
            job,
            "info",
            f"{app.name} {app.version} ({app.bundle_id}), minimum iOS "
            f"{app.minimum_os or '?'}, {pluralize(len(app.nested), 'nested bundle')}",
        )
        for bundle in app.nested:
            extension_point = f" [{bundle.extension_point}]" if bundle.extension_point else ""
            problems = f" – {', '.join(bundle.problems)}" if bundle.problems else ""
            store.write(job, "debug", f"  {bundle.relpath}: {bundle.bundle_id}{extension_point}{problems}")
        if app.injected_dylibs:
            library_names = ", ".join(Path(dylib).name for dylib in app.injected_dylibs)
            store.write(job, "info", f"Non-system libraries: {library_names}")
        if app.redirects_app_groups:
            store.write(job, "info", "This app redirects app groups (zxPluginsInject); shared groups will be aligned.")

    # Signing: up to MAX_SIGN_ATTEMPTS tries, each without the extensions that failed before

    def _sign(self, job: Job, context: JobContext, app: AppInfo) -> None:
        """Sign the app; when a part of it cannot be signed, try again without that part."""
        options = context.options
        left_out: set[str] = set()
        for attempt in range(1, MAX_SIGN_ATTEMPTS + 1):
            if attempt > 1:
                # Start over from the upload so no half-signed state leaks into the retry.
                self.store.write(job, "info", f"Retrying without: {', '.join(sorted(left_out))}")
                app = self._inspect(job, context, app.root)
            attempt_options = SigningOptions.from_dict(options.to_dict())
            attempt_options.remove_extensions = sorted(set(options.remove_extensions) | left_out)
            failed_extensions = self._sign_attempt(job, context, app, attempt_options)
            if not failed_extensions:
                return
            left_out |= failed_extensions
        raise JobFailed("Signing kept failing for some extensions; see the log.")

    def _sign_attempt(self, job: Job, context: JobContext, app: AppInfo, options: SigningOptions) -> set[str]:
        """Run prepare → provision → sign → verify → publish once.

        Returns the extensions to leave out on the next attempt; an empty set means the job is done.
        """
        job.fixes = []
        tweak_dylibs = self._prepare_stage(job, context, app, options)
        self._stop_if_cancelled(context)

        provisioned, shared_group, failed_extensions = self._provision_stage(job, context, app)
        if failed_extensions:
            return failed_extensions
        self._stop_if_cancelled(context)

        sign_result = self._sign_stage(job, context, app, options, provisioned, shared_group, tweak_dylibs)

        failed_extensions = self._verify_stage(job, context, app, provisioned)
        if failed_extensions:
            return failed_extensions

        self._publish_stage(job, context, app, options, provisioned, sign_result)
        return set()

    def _signing_identity(self) -> tuple[Provisioner, Path]:
        """Our Apple account and signing certificate; stops the job if they are not set up yet."""
        if self.provisioner is None or not self.settings.cert_p12:
            raise JobFailed("Configure signing in Settings first.")
        return self.provisioner, self.settings.cert_p12

    def _prepare_stage(self, job: Job, context: JobContext, app: AppInfo, options: SigningOptions) -> list[Path]:
        """Apply the options to the unpacked app. Returns the tweak libraries to inject."""
        store = self.store
        store.start_stage(job, "prepare")
        provisioner, _certificate = self._signing_identity()
        report = prepare(app, options, provisioner.team_id)
        job.changes = report.notes
        for note in report.notes:
            store.write(job, "info", note)
        for warning in report.warnings:
            store.warn(job, warning)
        tweak_dylibs = self._prepare_tweaks(job, context, app, options) if options.inject else []
        store.finish_stage(job, "prepare", f"{pluralize(len(app.bundles), 'bundle')} to sign")
        return tweak_dylibs

    def _prepare_tweaks(self, job: Job, context: JobContext, app: AppInfo, options: SigningOptions) -> list[Path]:
        """Unpack the tweak files the user added and list the libraries to add to the app."""
        store = self.store
        files = [context.attachments / name for name in options.inject]
        missing = [file.name for file in files if not file.is_file()]
        if missing:
            raise JobFailed(f"Tweak files not uploaded: {', '.join(missing)}")
        tweaks = prepare_tweaks(files, app.app_path, context.work / "tweaks")
        for item in tweaks.copied:
            store.write(job, "info", f"Added {item}")
        for warning in tweaks.warnings:
            store.warn(job, warning)
        store.write(job, "info", "Injecting " + ", ".join(dylib.name for dylib in tweaks.dylibs))
        return tweaks.dylibs

    def _provision_stage(
        self, job: Job, context: JobContext, app: AppInfo
    ) -> tuple[list[ProvisionedBundle], str, set[str]]:
        """Get an App ID and a provisioning profile from Apple for every bundle.

        Returns the provisioned bundles, the app group they should all list first, and the extensions
        that could not be provisioned (those are left out on the next attempt).
        """
        store = self.store
        store.start_stage(job, "provision")
        provisioner, _certificate = self._signing_identity()
        devices = provisioner.device_ids()
        store.write(job, "info", f"Devices: {', '.join(devices.values())}")
        provisioned: list[ProvisionedBundle] = []
        failed_extensions: set[str] = set()
        for index, bundle in enumerate(app.bundles):
            self._stop_if_cancelled(context)
            store.stage_progress(job, "provision", index / len(app.bundles), bundle.bundle_id)
            try:
                result = provisioner.provision(
                    bundle, app.bundle_id, app.name, set(devices), say=lambda message: store.write(job, "info", message)
                )
            except ProvisioningError as exc:
                if exc.fatal:
                    raise
                store.warn(job, f"{bundle.relpath} could not be provisioned and was removed: {exc}")
                failed_extensions.add(bundle.relpath)
                continue
            provisioned.append(result)
        job.provisioning = [bundle.to_dict() for bundle in provisioned]
        groups_by_bundle = {bundle.relpath: bundle.app_groups for bundle in provisioned}
        shared_group = choose_primary_app_group(groups_by_bundle.get(MAIN_APP, []), groups_by_bundle, app.bundle_id)
        self._flag_missing_app_groups(job, app, provisioned, shared_group)
        if failed_extensions:
            summary = f"{pluralize(len(failed_extensions), 'extension')} failed"
            store.finish_stage(job, "provision", summary, StageState.FAILED)
            return provisioned, shared_group, failed_extensions
        reused = sum(1 for bundle in provisioned if not bundle.created_profile)
        store.finish_stage(job, "provision", f"{pluralize(len(provisioned), 'profile')}, {reused} reused")
        return provisioned, shared_group, set()

    def _flag_missing_app_groups(
        self, job: Job, app: AppInfo, provisioned: list[ProvisionedBundle], shared_group: str
    ) -> None:
        """Bundles that want an app group but whose App ID has none yet need a manual fix by the user."""
        for result in provisioned:
            original = app.bundle(result.relpath)
            if original and original.app_groups and not result.app_groups:
                name = fixes.extension_name(result.relpath) if result.relpath else app.name
                self.store.warn(job, f'{name} has no app group yet. See "Give {name} an app group" for how to fix it.')
                fix = fixes.group_missing(app.name, result.relpath, result.app_id, result.apple_record_id, shared_group)
                self._add_fix(job, fix)

    def _sign_stage(
        self,
        job: Job,
        context: JobContext,
        app: AppInfo,
        options: SigningOptions,
        provisioned: list[ProvisionedBundle],
        shared_group: str,
        tweak_dylibs: list[Path],
    ) -> SignResult:
        """Run the signing tool on the prepared app."""
        store = self.store
        store.start_stage(job, "sign")
        if shared_group:
            store.write(job, "info", f"Shared app group: {shared_group}")
        context.signed_ipa.unlink(missing_ok=True)
        shutil.rmtree(context.zsign_metadata, ignore_errors=True)
        icon = context.attachments / options.icon if options.icon else None
        request = SignRequest(
            root=app.root,
            output=context.signed_ipa,
            p12=self._signing_identity()[1],
            password=self.settings.cert_password,
            profiles=[bundle.profile_path for bundle in provisioned],
            inject=tweak_dylibs,
            inject_into_extensions=options.inject_into_extensions,
            remove_dylibs=options.remove_dylibs,
            icon=icon if icon and icon.is_file() else None,
            primary_app_group=shared_group,
            zip_level=options.zip_level if options.zip_level is not None else self.settings.zip_level,
            metadata_dir=context.zsign_metadata,
        )
        try:
            result = self.zsign.sign(request, self._zsign_output_handler(job, app), cwd=context.work)
        except ZSignError as exc:
            for line in exc.output_tail[-ZSIGN_LOG_LINES_SHOWN:]:
                store.write(job, "debug", line)
            raise JobFailed(str(exc)) from exc
        size = context.signed_ipa.stat().st_size
        summary = f"{result.signed_bundles} items in {result.seconds:.0f} s, {format_megabytes(size)}"
        store.finish_stage(job, "sign", summary)
        return result

    def _zsign_output_handler(self, job: Job, app: AppInfo) -> Callable[[str], None]:
        """Turn zsign's output into progress updates and log lines."""
        store = self.store
        expected_folders = max(sum(1 for _ in app.app_path.rglob("*.framework")) + len(app.bundles), 1)
        signed_folders = 0

        def handle(line: str) -> None:
            nonlocal signed_folders
            if line.startswith(SIGN_FOLDER_PREFIX):
                signed_folders += 1
                progress = min(signed_folders / expected_folders, SIGNING_PROGRESS_LIMIT)
                store.stage_progress(job, "sign", progress, _folder_being_signed(line))
            elif line.startswith(ARCHIVING_PREFIX):
                store.stage_progress(job, "sign", COMPRESSING_PROGRESS, "Compressing IPA")
            elif "moved to front" in line:  # zsign tells us when it reorders something (e.g. the shared app group)
                store.write(job, "debug", line.lstrip("> "))
            elif _looks_like_a_problem(line):
                store.write(job, "warning", line.lstrip("> "))

        return handle

    def _verify_stage(
        self, job: Job, context: JobContext, app: AppInfo, provisioned: list[ProvisionedBundle]
    ) -> set[str]:
        """Check the signed IPA. Returns the extensions that failed; fails the job if the app itself failed."""
        store = self.store
        store.start_stage(job, "verify")
        verification = verify_signed(context.signed_ipa, app.redirects_app_groups)
        job.verify = verification.to_dict()
        for check in verification.bundles:
            label = check.relpath or "app"
            status = "ok" if check.ok else "FAILED: " + "; ".join(check.errors)
            push = f", push {check.aps_environment}" if not check.relpath else ""
            store.write(job, "info" if check.ok else "error", f"{label}: {check.app_id or '?'}{push} – {status}")
        for warning in verification.warnings:
            store.warn(job, warning)
        self._flag_unshared_app_groups(job, app, verification, provisioned)
        failed = {check.relpath for check in verification.failed_bundles}
        if MAIN_APP in failed:
            store.finish_stage(job, "verify", "the app itself failed", StageState.FAILED)
            raise JobFailed("The signed app failed verification; see the log.")
        if failed:
            store.finish_stage(job, "verify", f"{pluralize(len(failed), 'extension')} failed", StageState.FAILED)
            return failed
        store.finish_stage(job, "verify", f"{pluralize(len(verification.bundles), 'bundle')} ok")
        return set()

    def _flag_unshared_app_groups(
        self, job: Job, app: AppInfo, verification: VerifyReport, provisioned: list[ProvisionedBundle]
    ) -> None:
        """Extensions whose first app group differs from the app's cannot see its data; the user must fix that."""
        provisioned_by_relpath = {bundle.relpath: bundle for bundle in provisioned}
        for check in verification.bundles:
            if not check.main_app_group_if_different or check.relpath not in provisioned_by_relpath:
                continue
            bundle = provisioned_by_relpath[check.relpath]
            name = fixes.extension_name(check.relpath)
            store = self.store
            store.warn(job, f"{name} cannot see {app.name}'s data yet. See \"Let {name} see {app.name}'s data\".")
            fix = fixes.group_not_shared(
                app.name,
                check.relpath,
                bundle.app_id,
                bundle.apple_record_id,
                check.first_app_group,
                check.main_app_group_if_different,
            )
            self._add_fix(job, fix)

    def _publish_stage(
        self,
        job: Job,
        context: JobContext,
        app: AppInfo,
        options: SigningOptions,
        provisioned: list[ProvisionedBundle],
        sign_result: SignResult,
    ) -> None:
        """Move the signed IPA into the library, where it can be installed."""
        store = self.store
        store.start_stage(job, "publish")
        expires = min((bundle.profile_expires for bundle in provisioned), default=None)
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
            changes=job.changes,
            provisioning=job.provisioning,
            verify=job.verify,
            profile_expires=expires.isoformat() if expires else "",
            signing_seconds=round(sign_result.seconds, 1),
            fixes=list(job.fixes),
            signing_options=options.to_dict(),
        )
        self.library.add(build, context.signed_ipa, self._icon_for_library(job, context), source=context.upload)
        job.build_id = build.build_id
        store.finish_stage(job, "publish")
        self._finish(job, JobState.DONE, f"Done: {app.name} {app.version} is ready to install.")

    def _icon_for_library(self, job: Job, context: JobContext) -> Path | None:
        """The icon we read from the app, else the alphabetically first PNG icon zsign found, else none."""
        icon = self.store.icon_path(job.id)
        if job.has_icon and icon.is_file():
            return icon
        return min(context.zsign_metadata.glob("*.png"), default=None)


def _describe_nested_bundles(nested: list[Bundle]) -> str:
    """For example ``3 extensions, 1 watch app``, or ``no extensions``."""
    count_by_kind = Counter(str(bundle.kind) for bundle in nested)
    parts = [pluralize(count, kind.replace("_", " ")) for kind, count in count_by_kind.items()]
    return ", ".join(parts) or "no extensions"


def _folder_being_signed(line: str) -> str:
    """``>>> SignFolder: /path/Foo.appex, (…)`` → ``/path/Foo.appex``."""
    return line.split(":", 1)[-1].strip().split(",")[0]


def _looks_like_a_problem(line: str) -> bool:
    """True for zsign lines that report a warning, an error or a failure."""
    lowered = line.lower()
    return lowered.startswith((">>> warn", ">>> error")) or "failed" in lowered


def make_upload_callback(store: JobStore, job: Job) -> Callable[[int, float], None]:
    """A function the upload code calls with the bytes received so far and the seconds taken, to show progress."""

    def update(received: int, seconds: float) -> None:
        job.upload = {
            "bytes": received,
            "seconds": round(seconds, 2),
            "mb_per_s": round(received / 1e6 / seconds, 2) if seconds else None,
        }
        store.save(job)

    return update
