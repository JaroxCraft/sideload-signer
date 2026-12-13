// Job page: settings review, live progress, result, guided fixes and the technical details.
"use strict";

document.addEventListener("turbo:load", () => {
  const root = document.getElementById("job");
  if (!root) return;
  const { jobId, team } = root.dataset;
  // Short for "find the page element with this id".
  const byId = <T extends HTMLElement = HTMLElement>(id: string) =>
    document.getElementById(id) as T;
  const FINISHED_STATES = ["done", "failed", "cancelled"];
  const SECONDS_BETWEEN_UPDATES = 1;
  const SECONDS_BETWEEN_UPDATES_IN_REVIEW = 5;
  // Switches that are on unless the user turns them off, and switches that are off by default.
  const SWITCHES_ON_BY_DEFAULT = [
    "remove_watch_apps",
    "remove_app_clips",
  ] as const;
  const SWITCHES_OFF_BY_DEFAULT = [
    "inject_into_extensions",
    "enable_file_sharing",
    "remove_device_restrictions",
  ] as const;
  // The tick or cross in front of a finished step.
  const STAGE_MARK: Record<string, string> = {
    done: "i i-check",
    failed: "i i-x",
  };

  // Plain-language job states, handed over by the page (STATE_LABELS in web/app.py).
  const STATE_LABEL: Record<string, string> = JSON.parse(
    root.dataset.stateLabels!,
  );
  const KIND_LABEL: Record<string, string> = {
    app: "App",
    extension: "Extension",
    watch_app: "Watch app",
    app_clip: "App Clip",
  };
  // What an extension does, in words anyone understands (keyed by extension point).
  const EXTENSION_PURPOSE: Record<string, string> = {
    "com.apple.usernotifications.service": "Pictures and text in notifications",
    "com.apple.usernotifications.content-extension":
      "Bigger notification preview when you press and hold",
    "com.apple.widgetkit-extension": "Widgets on the Home and Lock Screen",
    "com.apple.widget-extension": "Widget in the Today view",
    "com.apple.share-services": "Sharing from other apps",
    "com.apple.ui-services": "Action in the share menu",
    "com.apple.broadcast-services-upload": "Screen broadcasting",
    "com.apple.Safari.web-extension": "Safari extension",
    "com.apple.Safari.content-blocker": "Safari content blocker",
    "com.apple.intents-service": "Siri and Shortcuts",
    "com.apple.intents-ui-service": "Siri and Shortcuts",
    "com.apple.message-payload-provider": "App in Messages",
    "com.apple.securecapture": "Camera on the Lock Screen",
    "com.apple.PassKit.issuer-provisioning": "Apple Wallet",
    "com.apple.PassKit.issuer-provisioning.authorization": "Apple Wallet",
    "com.apple.fileprovider-nonui": "Files app",
    "com.apple.keyboard-service": "Keyboard",
    "com.apple.photo-editing": "Photo editing",
    "com.apple.callkit.call-directory": "Caller ID",
    "com.apple.background-asset-downloader-extension":
      "Downloads in the background",
  };

  let job: Job = JSON.parse(byId("initial").textContent!);
  let logCount = 0;
  let optionsBuilt = false;
  const attachments = { inject: [] as string[], icon: "" };

  const appName = () => job.app?.name || "the app";
  const isFinished = () => FINISHED_STATES.includes(job.state);
  const isWaitingForReview = () => job.state === "review";
  // "Widget.appex" from "PlugIns/Widget.appex"
  const fileName = (path: string) => path.split("/").pop()!;
  const extensionFileName = (bundle: AppBundle) =>
    fileName(bundle.relpath).replace(/\.appex$/, ""); // drop the ".appex" ending

  // Showing the job

  // Draw the whole page from the latest news about the job.
  function render() {
    showTitleAndIcon();
    showStateBadge();
    showTheRightCard();
    showProgress();
    renderStages();
    renderDetailsIfChanged();
    showButtons();
  }

  function showTitleAndIcon() {
    const app = job.app;
    byId("job-title").textContent = app.name || job.filename;
    byId("job-subtitle").textContent = app.version
      ? `Version ${app.version}${app.build && app.build !== app.version ? " (" + app.build + ")" : ""}`
      : job.filename;
    const iconUrl = job.has_icon
      ? `/api/jobs/${jobId}/icon.png`
      : job.build?.icon_url;
    if (iconUrl && !byId("job-icon").matches("img")) {
      // el(tag, attributes, ...children) builds a page element (see common.ts).
      byId("job-icon").replaceWith(
        el("img", { class: "icon", id: "job-icon", src: iconUrl, alt: "" }),
      );
    }
  }

  // The state badge ("Working", "Ready to install", ...)
  function showStateBadge() {
    const state = byId("job-state");
    state.className = "state " + job.state;
    state.textContent =
      job.state === "queued" && job.queue_position > 1
        ? `Waiting (${job.queue_position - 1} ahead)`
        : STATE_LABEL[job.state] || job.state;
  }

  // Which card is visible: reading the app, the settings review, or the progress.
  function showTheRightCard() {
    // Before the settings are shown we are still reading the app.
    const reading =
      job.review_requested && !isFinished() && !isWaitingForReview();
    byId("reading").hidden = !reading;
    byId("review").hidden = !isWaitingForReview();
    byId("progress-card").hidden = isWaitingForReview() || reading;
    if (isWaitingForReview() && !optionsBuilt) buildOptions();
  }

  // Progress bar, current step and time taken
  function showProgress() {
    byId("job-bar").style.setProperty("--p", String(job.progress)); // how full the bar is (0 to 1)
    byId("job-bar").parentElement!.hidden = isFinished();
    byId("job-stage-label").textContent = currentStageText();
    const end = job.finished || Date.now() / 1000;
    byId("job-elapsed").textContent = Format.duration(end - job.created);
  }

  // "Cancel" while the job runs, "Delete" once it is finished.
  function showButtons() {
    byId("cancel").hidden = isFinished() || isWaitingForReview();
    byId("delete-job").hidden = !isFinished();
  }

  // The result and the technical details rarely change while the page checks for news
  // every second, so they are only drawn again when the parts of the job they show change.
  let lastDrawnDetails = "";
  function renderDetailsIfChanged() {
    const details = JSON.stringify([
      job.state,
      job.error,
      job.build,
      job.changes,
      job.warnings,
      job.fixes,
      job.app,
      job.upload,
      job.provisioning,
      job.verify,
    ]);
    if (details === lastDrawnDetails) return;
    lastDrawnDetails = details;
    renderResult();
    renderWarnings();
    renderFixes();
    renderApp();
    renderProvisioning();
    renderVerification();
  }

  function currentStageText() {
    const running = job.stages.find((stage) => stage.state === "running");
    if (running)
      return `${running.label}${running.detail ? " – " + running.detail : ""}`;
    return job.state === "done" ? "Finished" : " ";
  }

  function renderStages() {
    byId("stages").replaceChildren(
      ...job.stages.map((stage) => {
        let detail = stage.detail || "";
        const isRunning = stage.state === "running";
        if (stage.key === "upload" && job.upload?.bytes && isRunning) {
          detail = `${Format.bytes(job.upload.bytes)} · ${job.upload.mb_per_s ?? "?"} MB/s`;
        }
        if (isRunning && stage.progress != null)
          detail += ` (${Math.round(stage.progress * 100)}%)`;
        const mark = STAGE_MARK[stage.state];
        return el(
          "li",
          { class: "stage " + stage.state },
          el("span", { class: "mark" }, mark ? icon(mark) : null),
          el(
            "span",
            {},
            el("span", { class: "name", text: stage.label }),
            el("span", { class: "detail", text: detail }),
          ),
          el("span", {
            class: "time",
            text:
              stage.seconds != null && stage.state !== "pending"
                ? Format.duration(stage.seconds)
                : "",
          }),
        );
      }),
    );
  }

  function renderFixes() {
    const resign =
      job.state === "done" && job.build?.has_source ? job.build.build_id : null;
    // Rebuild only when the fixes change, so a pending "Sign again" stays disabled.
    const key = JSON.stringify([job.fixes, resign]);
    if (byId("fixes").dataset.key === key) return;
    byId("fixes").dataset.key = key;
    byId("fixes").replaceChildren(
      ...(job.fixes || []).map((fix) =>
        renderFix(fix, { resignBuild: resign }),
      ),
    );
  }

  // The signed app as a receipt: icon, install action, QR code and the stamp (see _macros.html).
  function renderResult() {
    const box = byId("result");
    const build = job.build;
    box.hidden = !(job.state === "done" && build);
    // The receipt repeats icon, name and state, so it replaces the page head once it is there.
    byId("job-head").hidden = !box.hidden;
    // A signed build does not change. Keeping its receipt keeps a pending "Sign again" disabled.
    if (box.hidden || !build || box.dataset.build === build.build_id) return;
    box.dataset.build = build.build_id;
    box.replaceChildren(receiptMain(build), receiptStamp(build));
  }

  // Icon, name, install button and the QR code for installing from a computer screen.
  type Build = NonNullable<Job["build"]>;

  function receiptMain(build: Build) {
    const iconNode = build.icon_url
      ? el("img", { class: "icon big", src: build.icon_url, alt: "" })
      : el("div", {
          class: "icon big placeholder",
          text: build.name.slice(0, 1),
        });
    return el(
      "div",
      { class: "receipt-main" },
      iconNode,
      el(
        "div",
        { class: "receipt-text" },
        el("h2", { class: "receipt-title", text: `${build.name} is ready` }),
        el("p", {
          class: "num",
          text: `Version ${build.version} · ${Format.bytes(build.size)}`,
        }),
        el("p", {
          class: "ios-only-block text-2",
          text: "Tap Install, then go to your Home Screen and watch the app download",
        }),
        el("p", {
          class: "desktop-only text-2",
          text: "Scan the code with your iPhone's camera and tap Install there",
        }),
        el(
          "div",
          { class: "actions" },
          el("a", {
            class: "button primary big ios-only",
            href: build.install_url,
            text: "Install",
          }),
          el("a", {
            class: "button",
            href: "/builds/" + build.build_id,
            text: "More about this app",
          }),
          build.has_source
            ? el("button", {
                class: "button",
                "data-resign": build.build_id,
                "data-review": "1",
                text: "Sign again with other settings",
              })
            : null,
        ),
      ),
      el(
        "figure",
        { class: "qr-frame desktop-only" },
        el("img", {
          src: `/i/${build.token}/qr.svg`,
          width: 136,
          height: 136,
          alt: "QR code for the install page",
        }),
        el("figcaption", { text: "Scan with iPhone" }),
      ),
    );
  }

  // How long the app works, when it was signed, and by which team.
  function receiptStamp(build: Build) {
    return el(
      "div",
      { class: "stamp" },
      validity(build.profile_expires),
      el("span", { text: `Signed ${Format.date(build.created * 1000)}` }),
      team ? el("span", { text: `Team ${team}` }) : null,
    );
  }

  function renderWarnings() {
    const box = byId("warnings");
    box.hidden = !job.warnings.length;
    box.replaceChildren(
      el("h2", {}, icon("i lg i-alert"), "Good to know"),
      el(
        "ul",
        {},
        job.warnings.map((warning) => el("li", {}, linkify(warning))),
      ),
    );
    const errorBox = byId("error");
    errorBox.hidden = !job.error || job.state === "done";
    const cancelled = job.state === "cancelled";
    // replaceChildren() would print a null child as the text "null", so build a plain list.
    const parts = [
      el(
        "h2",
        {},
        icon("i lg i-x"),
        cancelled ? "Cancelled" : "This didn't work",
      ),
      el("p", {
        text: cancelled ? "Nothing was signed." : job.error || "",
      }),
    ];
    if (job.state === "failed")
      parts.push(
        el("p", {
          class: "muted small",
          text: "Try again by uploading the app once more. The technical details below show what happened.",
        }),
      );
    errorBox.replaceChildren(...parts);
  }

  function linkify(text: string) {
    // Split at every web address (https:// followed by non-space characters), keeping the addresses.
    return text.split(/(https:\/\/\S+)/).map((part) =>
      part.startsWith("https://")
        ? el("a", {
            href: part,
            target: "_blank",
            rel: "noopener",
            text: "open in developer portal",
          })
        : part,
    );
  }

  function renderApp() {
    const app = job.app;
    // Before inspection finishes, job.app only holds name/version from a quick look at the IPA.
    byId("app-info").hidden = !app?.bundles;
    if (!app?.bundles) return;
    const facts: [string, string][] = [
      ["Name", app.name!],
      ["Bundle ID", app.bundle_id!],
      [
        "Version",
        app.version +
          (app.build && app.build !== app.version
            ? ` (build ${app.build})`
            : ""),
      ],
      ["Minimum iOS", app.minimum_os || "–"],
      ["Upload", describeUpload()],
      [
        "Non-system libraries",
        (app.injected_dylibs || []).map(fileName).join(", ") || "none",
      ],
      [
        "App group redirect",
        app.redirects_app_groups ? "yes (zxPluginsInject or similar)" : "no",
      ],
    ];
    if (job.changes?.length) facts.push(["Changes", job.changes.join("; ")]);
    byId("app-facts").replaceChildren(
      ...facts.flatMap(([label, value]) => [
        el("dt", { text: label }),
        el("dd", { text: value }),
      ]),
    );
    byId<HTMLTableElement>("bundles").tBodies[0].replaceChildren(
      ...app.bundles.map((bundle) =>
        el(
          "tr",
          {},
          el(
            "td",
            {},
            bundle.relpath || "App",
            bundle.problems?.length
              ? el("div", {
                  class: "error-text small",
                  text: bundle.problems.join("; "),
                })
              : null,
          ),
          el(
            "td",
            {},
            KIND_LABEL[bundle.kind] || bundle.kind,
            bundle.extension_point
              ? el("div", {
                  class: "muted small",
                  text: bundle.extension_point,
                })
              : null,
          ),
          el("td", { class: "mono", text: bundle.bundle_id }),
          el("td", {
            class: "mono small",
            text: (bundle.app_groups || []).join(", ") || "–",
          }),
        ),
      ),
    );
  }

  function describeUpload() {
    const upload = job.upload;
    if (!upload?.bytes) return "–";
    if (upload.reused)
      return `reused the stored IPA (${Format.bytes(upload.bytes)})`;
    return `${Format.bytes(upload.bytes)} in ${Format.duration(upload.seconds)} (${upload.mb_per_s} MB/s)`;
  }

  function renderProvisioning() {
    const rows = job.provisioning || [];
    byId("provisioning").hidden = !rows.length;
    byId("provisioning")
      .querySelector("tbody")!
      .replaceChildren(
        ...rows.map((bundle) =>
          el(
            "tr",
            {},
            el("td", { text: bundle.relpath || "App" }),
            el(
              "td",
              { class: "mono" },
              bundle.app_id,
              bundle.created_app_id
                ? el("span", { class: "tag", text: "new" })
                : null,
            ),
            el(
              "td",
              {},
              bundle.profile,
              bundle.created_profile
                ? el("span", { class: "tag", text: "new" })
                : el("span", { class: "muted small", text: " reused" }),
            ),
            el("td", { text: Format.date(bundle.profile_expires) }),
            el("td", {
              class: "mono small",
              text: (bundle.app_groups || []).join(", ") || "–",
            }),
          ),
        ),
      );
  }

  function renderVerification() {
    const rows = job.verify?.bundles || [];
    byId("verification").hidden = !rows.length;
    byId("verification")
      .querySelector("tbody")!
      .replaceChildren(
        ...rows.map((check) =>
          el(
            "tr",
            {},
            el("td", { text: check.relpath || "App" }),
            el("td", { class: "mono small", text: check.app_id || "–" }),
            el("td", {
              text: check.relpath ? "–" : check.aps_environment || "none",
            }),
            el("td", {
              class: "mono small",
              text: check.first_app_group || "–",
            }),
            el(
              "td",
              {},
              check.ok
                ? el("span", { class: "state ok", text: "ok" })
                : el("span", {
                    class: "state bad",
                    text: check.errors.join("; "),
                  }),
            ),
          ),
        ),
      );
  }

  function appendLog(entries: Job["log"]) {
    const box = byId("log");
    const follow = byId<HTMLInputElement>("log-follow").checked;
    for (const entry of entries) {
      // entry.t is the moment the line was written.
      box.append(
        el(
          "div",
          { class: "line " + entry.level },
          el("span", { class: "t", text: Format.time(entry.t) }),
          el("span", { text: entry.message }),
        ),
      );
    }
    if (follow && entries.length) box.scrollTop = box.scrollHeight;
  }
  byId("log-debug").addEventListener("change", (event) =>
    byId("log").classList.toggle(
      "hide-debug",
      !(event.target as HTMLInputElement).checked,
    ),
  );
  byId("log").classList.add("hide-debug");

  // The settings form shown before signing

  function extensionLabel(bundle: AppBundle) {
    const file = extensionFileName(bundle);
    // Widget extensions also host Live Activities and Control Center buttons; the name tells.
    // /LiveActivit/i: the name contains "LiveActivit" in any capitalisation; /Control/i: contains "Control".
    if (/LiveActivit/i.test(file)) return "Live Activities on the Lock Screen";
    if (/Control/i.test(file) && /widgetkit/.test(bundle.extension_point))
      return "Button in Control Center";
    return EXTENSION_PURPOSE[bundle.extension_point] || file;
  }

  function buildOptions() {
    optionsBuilt = true;
    const form = byId<HTMLFormElement>("options-form");
    fillInAppDetails(form);
    showExtensionSwitches();
    showTweakSwitches();
    // "Sign again with other settings" starts from the settings of that build.
    if (job.source_build) applyOptions(form, job.options);
    connectAttachmentInputs(form);
    connectFormButtons(form);
  }

  // The app's name in the texts, and its current values as hints in the empty fields.
  function fillInAppDetails(form: HTMLFormElement) {
    const name = appName();
    form.display_name.value = job.app?.name || "";
    form.querySelectorAll<HTMLElement>("[data-app-text]").forEach((node) => {
      node.textContent = node.dataset.appText!.replaceAll("{app}", name);
    });
    form.version.placeholder = job.app?.version || "unchanged";
    form.minimum_os.placeholder = job.app?.minimum_os || "unchanged";
    form.bundle_id.placeholder = job.app?.bundle_id || "unchanged";
  }

  // One switch per extension, all on: untick one to leave it out of the signed app.
  function showExtensionSwitches() {
    const extensions = (job.app?.bundles || []).filter(
      (bundle) => bundle.kind === "extension",
    );
    byId("extensions").replaceChildren(
      ...(extensions.length
        ? extensions.map((bundle) =>
            el(
              "label",
              { class: "switch" },
              el("input", {
                type: "checkbox",
                "data-ext": bundle.relpath,
                checked: true,
              }),
              el("span", { class: "toggle" }),
              el(
                "span",
                { class: "switch-text" },
                extensionLabel(bundle),
                el("span", { class: "meta", text: extensionFileName(bundle) }),
              ),
            ),
          )
        : [
            el("p", {
              class: "muted small",
              text: "This app has no extra parts.",
            }),
          ]),
    );
  }

  // One switch per tweak library the app already contains: untick one to remove it.
  function showTweakSwitches() {
    const dylibs = (job.app?.injected_dylibs || []).filter((dylib) =>
      dylib.endsWith(".dylib"),
    );
    byId("dylibs").replaceChildren(
      ...(dylibs.length
        ? [
            el("p", {
              class: "muted small",
              text: "Tweaks that are already in this app (untick to remove them):",
            }),
            ...dylibs.map((dylib) =>
              el(
                "label",
                { class: "switch" },
                el("input", {
                  type: "checkbox",
                  "data-dylib": dylib,
                  checked: true,
                }),
                el("span", { class: "toggle" }),
                el("span", { class: "mono", text: fileName(dylib) }),
              ),
            ),
          ]
        : []),
    );
  }

  // Tweak and icon files the user adds are uploaded right away.
  function connectAttachmentInputs(form: HTMLFormElement) {
    form.querySelectorAll<HTMLInputElement>("[data-attach]").forEach((input) =>
      input.addEventListener("change", async () => {
        for (const file of input.files ?? []) {
          const upload = new FormData();
          upload.append("file", file);
          try {
            const saved = await Api.post<{ name: string }>(
              `/api/jobs/${jobId}/attachments`,
              upload,
            );
            if (input.dataset.attach === "icon") attachments.icon = saved.name;
            else if (!attachments.inject.includes(saved.name))
              attachments.inject.push(saved.name);
            showAttached();
          } catch (error) {
            showError(errorText(error));
          }
        }
      }),
    );
  }

  function connectFormButtons(form: HTMLFormElement) {
    const name = appName();
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      submit(collect(form));
    });
    byId("reset-defaults").addEventListener("click", () => resetForm(form));
    enableSign();
    byId("review-cancel").addEventListener("click", async () => {
      if (!confirm(`Cancel? ${name} will not be signed.`)) return;
      await Api.post(`/api/jobs/${jobId}/cancel`);
      Turbo.visit("/");
    });
  }

  // The page shows "Sign app" turned off until the form works; inspection-only mode keeps it off.
  function enableSign() {
    const button = byId<HTMLButtonElement>("sign-button");
    button.disabled = "inspectionOnly" in button.dataset;
  }

  function resetForm(form: HTMLFormElement) {
    form.display_name.value = job.app?.name || "";
    form.querySelector<HTMLInputElement>(
      "[name=bundle_id_mode][value=original]",
    )!.checked = true;
    for (const name of ["version", "minimum_os", "bundle_id"])
      form[name].value = "";
    for (const name of SWITCHES_ON_BY_DEFAULT) form[name].checked = true;
    for (const name of SWITCHES_OFF_BY_DEFAULT) form[name].checked = false;
    form
      .querySelectorAll<HTMLInputElement>("[data-ext], [data-dylib]")
      .forEach((checkbox) => (checkbox.checked = true));
    form.zip_level.value = "";
    attachments.inject = [];
    attachments.icon = "";
    showAttached();
    byId("preset-note").hidden = true;
  }

  function showAttached() {
    const items = [
      ...attachments.inject.map((name) => "Tweak: " + name),
      ...(attachments.icon ? ["Icon: " + attachments.icon] : []),
    ];
    byId("attached").replaceChildren(
      ...items.map((item) => el("li", { text: item })),
    );
  }

  // Pre-fill the form with the settings of the build that is signed again.
  // Tick the same boxes and fill in the same fields as the earlier signing did.
  function applyOptions(form: HTMLFormElement, saved: Partial<Options>) {
    if (!saved || !Object.keys(saved).length) return;
    byId("preset-note").hidden = false;
    byId("preset-note").textContent =
      "These are the settings this app was signed with before.";
    if (saved.display_name) form.display_name.value = saved.display_name;
    if (saved.minimum_os) form.minimum_os.value = saved.minimum_os;
    if (saved.bundle_id) form.bundle_id.value = saved.bundle_id;
    form.querySelector<HTMLInputElement>(
      `[name=bundle_id_mode][value=${saved.bundle_id_mode === "app_id" ? "app_id" : "original"}]`,
    )!.checked = true;
    for (const key of [...SWITCHES_ON_BY_DEFAULT, ...SWITCHES_OFF_BY_DEFAULT])
      if (key in saved) form[key].checked = !!saved[key];
    const removed = new Set(saved.remove_extensions || []);
    form
      .querySelectorAll<HTMLInputElement>("[data-ext]")
      .forEach((checkbox) => {
        checkbox.checked =
          !saved.remove_all_extensions && !removed.has(checkbox.dataset.ext!);
      });
    const dropped = new Set(saved.remove_dylibs || []);
    form
      .querySelectorAll<HTMLInputElement>("[data-dylib]")
      .forEach(
        (checkbox) =>
          (checkbox.checked = !dropped.has(checkbox.dataset.dylib!)),
      );
    if (saved.zip_level != null) form.zip_level.value = String(saved.zip_level);
    // Open the advanced section when one of these settings lives there.
    const usesAdvancedSettings =
      saved.bundle_id ||
      saved.minimum_os ||
      removed.size ||
      dropped.size ||
      saved.enable_file_sharing ||
      saved.remove_device_restrictions;
    if (usesAdvancedSettings) byId<HTMLDetailsElement>("advanced").open = true;
  }

  function collect(form: HTMLFormElement) {
    // typedText(name): what the user typed in that field. unchecked(selector): the switches turned off.
    const typedText = (name: string): string => form[name].value.trim();
    const customBundleId = typedText("bundle_id");
    const displayName = typedText("display_name");
    const unchecked = (selector: string) =>
      [...form.querySelectorAll<HTMLInputElement>(selector)].filter(
        (box) => !box.checked,
      );
    const options: Options = {
      display_name:
        displayName && displayName !== job.app?.name ? displayName : "",
      // An own bundle ID always means "original" mode with that ID.
      bundle_id_mode: customBundleId ? "original" : form.bundle_id_mode.value,
      bundle_id: customBundleId,
      version: typedText("version"),
      minimum_os: typedText("minimum_os"),
      remove_extensions: unchecked("[data-ext]").map((box) => box.dataset.ext!),
      remove_watch_apps: form.remove_watch_apps.checked,
      remove_app_clips: form.remove_app_clips.checked,
      inject: attachments.inject,
      inject_into_extensions: form.inject_into_extensions.checked,
      remove_dylibs: unchecked("[data-dylib]").map((box) => box.dataset.dylib!),
      enable_file_sharing: form.enable_file_sharing.checked,
      remove_device_restrictions: form.remove_device_restrictions.checked,
      icon: attachments.icon,
    };
    if (form.zip_level.value !== "")
      options.zip_level = Number(form.zip_level.value);
    return options;
  }

  async function submit(options: Options) {
    byId("options-error").hidden = true;
    byId<HTMLButtonElement>("sign-button").disabled = true;
    try {
      await Api.post(`/api/jobs/${jobId}/options`, options);
      byId("review").hidden = true;
      // Scroll back up, without the animation for people who asked their device for less motion.
      const reduceMotion = matchMedia(
        "(prefers-reduced-motion: reduce)",
      ).matches;
      window.scrollTo({
        top: 0,
        behavior: reduceMotion ? "instant" : "smooth",
      });
      poll();
    } catch (error) {
      showError(errorText(error));
    } finally {
      enableSign();
    }
  }

  function errorText(error: unknown) {
    return error instanceof Error ? error.message : String(error);
  }

  function showError(message: string) {
    const box = byId("options-error");
    box.textContent = message;
    box.hidden = false;
  }

  // Buttons, and asking the server for news

  byId("cancel").addEventListener("click", async () => {
    if (confirm("Stop signing this app?")) {
      await Api.post(`/api/jobs/${jobId}/cancel`);
      poll();
    }
  });
  byId("delete-job").addEventListener("click", async () => {
    if (confirm("Delete this job and its log? Signed apps are kept.")) {
      await Api.del(`/api/jobs/${jobId}`);
      Turbo.visit("/jobs");
    }
  });

  // Ask the server for news about this job; again every second, or more slowly while waiting for the user.
  let nextCheckTimer: number | undefined;
  async function poll() {
    clearTimeout(nextCheckTimer);
    try {
      const data = await Api.get<Job>(`/api/jobs/${jobId}?since=${logCount}`);
      if (!root?.isConnected) return;
      appendLog(data.log);
      logCount = data.log_total;
      job = data;
      render();
    } catch (error) {
      console.warn(error);
    }
    if (!root?.isConnected) return;
    if (isWaitingForReview())
      nextCheckTimer = window.setTimeout(
        poll,
        SECONDS_BETWEEN_UPDATES_IN_REVIEW * 1000,
      );
    else if (!isFinished())
      nextCheckTimer = window.setTimeout(poll, SECONDS_BETWEEN_UPDATES * 1000);
  }

  // The technical details start open on wide screens, where there is room for them beside the rest.
  byId<HTMLDetailsElement>("tech").open = matchMedia(
    "(min-width: 1220px)",
  ).matches;
  render();
  appendLog(job.log);
  logCount = job.log_total;
  poll();
  // Keep the elapsed time ticking between updates.
  const elapsedTimer = setInterval(() => {
    if (!isFinished())
      byId("job-elapsed").textContent = Format.duration(
        Date.now() / 1000 - job.created,
      );
  }, 1000);
  document.addEventListener(
    "turbo:before-render",
    () => {
      clearTimeout(nextCheckTimer);
      clearInterval(elapsedTimer);
    },
    { once: true },
  );
});
