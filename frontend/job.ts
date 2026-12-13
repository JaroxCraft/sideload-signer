// Job page: settings review, live progress, result, guided fixes and the technical details.
"use strict";

(() => {
  const root = document.getElementById("job");
  if (!root) return;
  const { jobId, team } = root.dataset;
  const $ = <T extends HTMLElement = HTMLElement>(id: string) =>
    document.getElementById(id) as T;
  const DONE_STATES = ["done", "failed", "cancelled"];

  // Plain-language job states (same wording as STATE_LABELS in web/app.py).
  const STATE_LABEL = {
    queued: "Waiting",
    running: "Working",
    review: "Waiting for you",
    done: "Ready to install",
    failed: "Didn't work",
    cancelled: "Cancelled",
  };
  const KIND: Record<string, string> = {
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

  let job: Job = JSON.parse($("initial").textContent!);
  let logCount = 0;
  let optionsBuilt = false;
  const attachments = { inject: [] as string[], icon: "" };

  const appName = () => job.app?.name || "the app";

  // --- rendering ------------------------------------------------------------------------

  function render() {
    const app = job.app;
    $("job-title").textContent = app.name || job.filename;
    $("job-subtitle").textContent = app.version
      ? `Version ${app.version}${app.build && app.build !== app.version ? " (" + app.build + ")" : ""}`
      : job.filename;
    const iconUrl = job.has_icon
      ? `/api/jobs/${jobId}/icon.png`
      : job.build?.icon_url;
    if (iconUrl && !$("job-icon").matches("img")) {
      $("job-icon").replaceWith(
        el("img", { class: "icon", id: "job-icon", src: iconUrl, alt: "" }),
      );
    }
    const state = $("job-state");
    state.className = "state " + job.state;
    state.textContent =
      job.state === "queued" && job.queue_position > 1
        ? `Waiting (${job.queue_position - 1} ahead)`
        : STATE_LABEL[job.state] || job.state;

    // Before the settings are shown we are still reading the app.
    const reading =
      job.review_requested &&
      !DONE_STATES.includes(job.state) &&
      job.state !== "review";
    $("reading").hidden = !reading;
    $("review").hidden = job.state !== "review";
    $("progress-card").hidden = job.state === "review" || reading;
    if (job.state === "review" && !optionsBuilt) buildOptions();

    $("job-bar").style.setProperty("--p", String(job.progress));
    $("job-bar").parentElement!.hidden = DONE_STATES.includes(job.state);
    const running = job.stages.find((s) => s.state === "running");
    $("job-stage-label").textContent = running
      ? `${running.label}${running.detail ? " – " + running.detail : ""}`
      : job.state === "done"
        ? "Finished"
        : " ";
    const end = job.finished || Date.now() / 1000;
    $("job-elapsed").textContent = Format.duration(end - job.created);

    renderStages();
    renderResult();
    renderWarnings();
    renderFixes();
    renderApp();
    renderProvisioning();
    renderVerification();
    $("cancel").hidden =
      DONE_STATES.includes(job.state) || job.state === "review";
    $("delete-job").hidden = !DONE_STATES.includes(job.state);
  }

  function renderStages() {
    $("stages").replaceChildren(
      ...job.stages.map((s) => {
        let detail = s.detail || "";
        if (s.key === "upload" && job.upload?.bytes && s.state === "running") {
          detail = `${Format.bytes(job.upload.bytes)} · ${job.upload.mb_per_s ?? "?"} MB/s`;
        }
        if (s.state === "running" && s.progress != null)
          detail += ` (${Math.round(s.progress * 100)}%)`;
        const mark =
          s.state === "done"
            ? "i i-check"
            : s.state === "failed"
              ? "i i-x"
              : null;
        return el(
          "li",
          { class: "stage " + s.state },
          el("span", { class: "mark" }, mark ? icon(mark) : null),
          el(
            "span",
            {},
            el("span", { class: "name", text: s.label }),
            el("span", { class: "detail", text: detail }),
          ),
          el("span", {
            class: "time",
            text:
              s.seconds != null && s.state !== "pending"
                ? Format.duration(s.seconds)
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
    if ($("fixes").dataset.key === key) return;
    $("fixes").dataset.key = key;
    $("fixes").replaceChildren(
      ...(job.fixes || []).map((f) => renderFix(f, { resignBuild: resign })),
    );
  }

  // The signed app as a receipt: icon, install action, QR code and the stamp (see _macros.html).
  function renderResult() {
    const box = $("result");
    const build = job.build;
    box.hidden = !(job.state === "done" && build);
    // The receipt repeats icon, name and state, so it replaces the page head once it is there.
    $("job-head").hidden = !box.hidden;
    // A signed build does not change. Keeping its receipt keeps a pending "Sign again" disabled.
    if (box.hidden || !build || box.dataset.build === build.build_id) return;
    box.dataset.build = build.build_id;
    const iconNode = build.icon_url
      ? el("img", { class: "icon big", src: build.icon_url, alt: "" })
      : el("div", {
          class: "icon big placeholder",
          text: build.name.slice(0, 1),
        });
    box.replaceChildren(
      el(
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
      ),
      el(
        "div",
        { class: "stamp" },
        validity(build.profile_expires),
        el("span", { text: `Signed ${Format.date(build.created * 1000)}` }),
        team ? el("span", { text: `Team ${team}` }) : null,
      ),
    );
  }

  function renderWarnings() {
    const box = $("warnings");
    box.hidden = !job.warnings.length;
    box.replaceChildren(
      el("h2", {}, icon("i lg i-alert"), "Good to know"),
      el(
        "ul",
        {},
        job.warnings.map((w) => el("li", {}, linkify(w))),
      ),
    );
    const err = $("error");
    err.hidden = !job.error || job.state === "done";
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
    err.replaceChildren(...parts);
  }

  function linkify(text: string) {
    return text.split(/(https:\/\/\S+)/).map((p) =>
      p.startsWith("https://")
        ? el("a", {
            href: p,
            target: "_blank",
            rel: "noopener",
            text: "open in developer portal",
          })
        : p,
    );
  }

  function renderApp() {
    const app = job.app;
    // Before inspection finishes, job.app only holds name/version from a quick look at the IPA.
    $("app-info").hidden = !app?.bundles;
    if (!app?.bundles) return;
    const facts = [
      ["Name", app.name],
      ["Bundle ID", app.bundle_id],
      [
        "Version",
        app.version +
          (app.build && app.build !== app.version
            ? ` (build ${app.build})`
            : ""),
      ],
      ["Minimum iOS", app.minimum_os || "–"],
      [
        "Upload",
        job.upload?.bytes
          ? job.upload.reused
            ? `reused the stored IPA (${Format.bytes(job.upload.bytes)})`
            : `${Format.bytes(job.upload.bytes)} in ${Format.duration(job.upload.seconds)} (${job.upload.mb_per_s} MB/s)`
          : "–",
      ],
      [
        "Non-system libraries",
        (app.injected_dylibs || []).map((d) => d.split("/").pop()).join(", ") ||
          "none",
      ],
      [
        "App group redirect",
        app.redirects_app_groups ? "yes (zxPluginsInject or similar)" : "no",
      ],
    ];
    if (job.changes?.length) facts.push(["Changes", job.changes.join("; ")]);
    $("app-facts").replaceChildren(
      ...facts.flatMap(([k, v]) => [
        el("dt", { text: k }),
        el("dd", { text: v }),
      ]),
    );
    $<HTMLTableElement>("bundles").tBodies[0].replaceChildren(
      ...app.bundles.map((b) =>
        el(
          "tr",
          {},
          el(
            "td",
            {},
            b.relpath || "App",
            b.problems?.length
              ? el("div", {
                  class: "error-text small",
                  text: b.problems.join("; "),
                })
              : null,
          ),
          el(
            "td",
            {},
            KIND[b.kind] || b.kind,
            b.extension_point
              ? el("div", { class: "muted small", text: b.extension_point })
              : null,
          ),
          el("td", { class: "mono", text: b.bundle_id }),
          el("td", {
            class: "mono small",
            text: (b.app_groups || []).join(", ") || "–",
          }),
        ),
      ),
    );
  }

  function renderProvisioning() {
    const rows = job.provisioning || [];
    $("provisioning").hidden = !rows.length;
    $("provisioning")
      .querySelector("tbody")!
      .replaceChildren(
        ...rows.map((p) =>
          el(
            "tr",
            {},
            el("td", { text: p.relpath || "App" }),
            el(
              "td",
              { class: "mono" },
              p.app_id,
              p.created_app_id
                ? el("span", { class: "tag", text: "new" })
                : null,
            ),
            el(
              "td",
              {},
              p.profile,
              p.created_profile
                ? el("span", { class: "tag", text: "new" })
                : el("span", { class: "muted small", text: " reused" }),
            ),
            el("td", { text: Format.date(p.profile_expires) }),
            el("td", {
              class: "mono small",
              text: (p.app_groups || []).join(", ") || "–",
            }),
          ),
        ),
      );
  }

  function renderVerification() {
    const rows = job.verify?.bundles || [];
    $("verification").hidden = !rows.length;
    $("verification")
      .querySelector("tbody")!
      .replaceChildren(
        ...rows.map((c) =>
          el(
            "tr",
            {},
            el("td", { text: c.relpath || "App" }),
            el("td", { class: "mono small", text: c.app_id || "–" }),
            el("td", { text: c.relpath ? "–" : c.aps_environment || "none" }),
            el("td", { class: "mono small", text: c.first_app_group || "–" }),
            el(
              "td",
              {},
              c.ok
                ? el("span", { class: "state ok", text: "ok" })
                : el("span", {
                    class: "state bad",
                    text: c.errors.join("; "),
                  }),
            ),
          ),
        ),
      );
  }

  function appendLog(entries: Job["log"]) {
    const box = $("log");
    const follow = $<HTMLInputElement>("log-follow").checked;
    for (const e of entries) {
      box.append(
        el(
          "div",
          { class: "line " + e.level },
          el("span", { class: "t", text: Format.time(e.t) }),
          el("span", { text: e.message }),
        ),
      );
    }
    if (follow && entries.length) box.scrollTop = box.scrollHeight;
  }
  $("log-debug").addEventListener("change", (e) =>
    $("log").classList.toggle(
      "hide-debug",
      !(e.target as HTMLInputElement).checked,
    ),
  );
  $("log").classList.add("hide-debug");

  // --- settings form --------------------------------------------------------------------

  function extensionLabel(bundle: AppBundle) {
    const file = bundle.relpath
      .split("/")
      .pop()!
      .replace(/\.appex$/, "");
    // Widget extensions also host Live Activities and Control Center buttons; the name tells.
    if (/LiveActivit/i.test(file)) return "Live Activities on the Lock Screen";
    if (/Control/i.test(file) && /widgetkit/.test(bundle.extension_point))
      return "Button in Control Center";
    return EXTENSION_PURPOSE[bundle.extension_point] || file;
  }

  function buildOptions() {
    optionsBuilt = true;
    const form = $<HTMLFormElement>("options-form");
    const name = appName();

    form.display_name.value = job.app?.name || "";
    form.querySelectorAll<HTMLElement>("[data-app-text]").forEach((node) => {
      node.textContent = node.dataset.appText!.replaceAll("{app}", name);
    });
    form.version.placeholder = job.app?.version || "unchanged";
    form.minimum_os.placeholder = job.app?.minimum_os || "unchanged";
    form.bundle_id.placeholder = job.app?.bundle_id || "unchanged";

    const nested = (job.app?.bundles || []).filter(
      (b) => b.kind === "extension",
    );
    $("extensions").replaceChildren(
      ...(nested.length
        ? nested.map((b) =>
            el(
              "label",
              { class: "switch" },
              el("input", {
                type: "checkbox",
                "data-ext": b.relpath,
                checked: true,
              }),
              el("span", { class: "toggle" }),
              el(
                "span",
                { class: "switch-text" },
                extensionLabel(b),
                el("span", {
                  class: "meta",
                  text: b.relpath
                    .split("/")
                    .pop()!
                    .replace(/\.appex$/, ""),
                }),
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
    const dylibs = (job.app?.injected_dylibs || []).filter((d) =>
      d.endsWith(".dylib"),
    );
    $("dylibs").replaceChildren(
      ...(dylibs.length
        ? [
            el("p", {
              class: "muted small",
              text: "Tweaks that are already in this app (untick to remove them):",
            }),
            ...dylibs.map((d) =>
              el(
                "label",
                { class: "switch" },
                el("input", {
                  type: "checkbox",
                  "data-dylib": d,
                  checked: true,
                }),
                el("span", { class: "toggle" }),
                el("span", { class: "mono", text: d.split("/").pop() }),
              ),
            ),
          ]
        : []),
    );
    // "Sign again with other settings" starts from the settings of that build.
    if (job.source_build) applyOptions(form, job.options);

    form.querySelectorAll<HTMLInputElement>("[data-attach]").forEach((input) =>
      input.addEventListener("change", async () => {
        for (const file of input.files ?? []) {
          const body = new FormData();
          body.append("file", file);
          try {
            const res = await Api.request<{ name: string }>(
              "POST",
              `/api/jobs/${jobId}/attachments`,
              body,
            );
            if (input.dataset.attach === "icon") attachments.icon = res.name;
            else if (!attachments.inject.includes(res.name))
              attachments.inject.push(res.name);
            showAttached();
          } catch (err) {
            showError(err instanceof Error ? err.message : String(err));
          }
        }
      }),
    );
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      submit(collect(form));
    });
    $("reset-defaults").addEventListener("click", () => resetForm(form));
    enableSign();
    $("review-cancel").addEventListener("click", async () => {
      if (!confirm(`Cancel? ${name} will not be signed.`)) return;
      await Api.post(`/api/jobs/${jobId}/cancel`);
      location.href = "/";
    });
  }

  // The page renders Sign app disabled until the form works; inspection-only mode keeps it so.
  function enableSign() {
    const button = $<HTMLButtonElement>("sign-button");
    button.disabled = "inspectionOnly" in button.dataset;
  }

  function resetForm(form: HTMLFormElement) {
    form.display_name.value = job.app?.name || "";
    form.querySelector<HTMLInputElement>(
      "[name=bundle_id_mode][value=original]",
    )!.checked = true;
    for (const name of ["version", "minimum_os", "bundle_id"])
      form[name].value = "";
    for (const name of ["remove_watch_apps", "remove_app_clips"])
      form[name].checked = true;
    for (const name of [
      "inject_into_extensions",
      "enable_file_sharing",
      "remove_device_restrictions",
    ])
      form[name].checked = false;
    form
      .querySelectorAll<HTMLInputElement>("[data-ext], [data-dylib]")
      .forEach((c) => (c.checked = true));
    form.zip_level.value = "";
    attachments.inject = [];
    attachments.icon = "";
    showAttached();
    $("preset-note").hidden = true;
  }

  function showAttached() {
    const items = [
      ...attachments.inject.map((n) => "Tweak: " + n),
      ...(attachments.icon ? ["Icon: " + attachments.icon] : []),
    ];
    $("attached").replaceChildren(...items.map((t) => el("li", { text: t })));
  }

  // Pre-fill the form with the settings of the build that is signed again.
  function applyOptions(form: HTMLFormElement, saved: Partial<Options>) {
    if (!saved || !Object.keys(saved).length) return;
    $("preset-note").hidden = false;
    $("preset-note").textContent =
      "These are the settings this app was signed with before.";
    if (saved.display_name) form.display_name.value = saved.display_name;
    if (saved.minimum_os) form.minimum_os.value = saved.minimum_os;
    if (saved.bundle_id) form.bundle_id.value = saved.bundle_id;
    form.querySelector<HTMLInputElement>(
      `[name=bundle_id_mode][value=${saved.bundle_id_mode === "app_id" ? "app_id" : "original"}]`,
    )!.checked = true;
    for (const key of [
      "remove_watch_apps",
      "remove_app_clips",
      "inject_into_extensions",
      "enable_file_sharing",
      "remove_device_restrictions",
    ] as const)
      if (key in saved) form[key].checked = !!saved[key];
    const removed = new Set(saved.remove_extensions || []);
    form.querySelectorAll<HTMLInputElement>("[data-ext]").forEach((c) => {
      c.checked = !saved.remove_all_extensions && !removed.has(c.dataset.ext!);
    });
    const dropped = new Set(saved.remove_dylibs || []);
    form
      .querySelectorAll<HTMLInputElement>("[data-dylib]")
      .forEach((c) => (c.checked = !dropped.has(c.dataset.dylib!)));
    if (saved.zip_level != null) form.zip_level.value = String(saved.zip_level);
    // Open the advanced section when one of these settings lives there.
    const advanced =
      saved.bundle_id ||
      saved.minimum_os ||
      removed.size ||
      dropped.size ||
      saved.enable_file_sharing ||
      saved.remove_device_restrictions;
    if (advanced) $<HTMLDetailsElement>("advanced").open = true;
  }

  function collect(form: HTMLFormElement) {
    const value = (name: string): string => form[name].value.trim();
    const customId = value("bundle_id");
    const name = value("display_name");
    const opts: Options = {
      display_name: name && name !== job.app?.name ? name : "",
      // An own bundle ID always means "original" mode with that ID.
      bundle_id_mode: customId ? "original" : form.bundle_id_mode.value,
      bundle_id: customId,
      version: value("version"),
      minimum_os: value("minimum_os"),
      remove_extensions: [
        ...form.querySelectorAll<HTMLInputElement>("[data-ext]"),
      ]
        .filter((c) => !c.checked)
        .map((c) => c.dataset.ext!),
      remove_watch_apps: form.remove_watch_apps.checked,
      remove_app_clips: form.remove_app_clips.checked,
      inject: attachments.inject,
      inject_into_extensions: form.inject_into_extensions.checked,
      remove_dylibs: [
        ...form.querySelectorAll<HTMLInputElement>("[data-dylib]"),
      ]
        .filter((c) => !c.checked)
        .map((c) => c.dataset.dylib!),
      enable_file_sharing: form.enable_file_sharing.checked,
      remove_device_restrictions: form.remove_device_restrictions.checked,
      icon: attachments.icon,
    };
    if (form.zip_level.value !== "")
      opts.zip_level = Number(form.zip_level.value);
    return opts;
  }

  async function submit(options: Options) {
    $("options-error").hidden = true;
    $<HTMLButtonElement>("sign-button").disabled = true;
    try {
      await Api.post(`/api/jobs/${jobId}/options`, options);
      $("review").hidden = true;
      window.scrollTo({
        top: 0,
        behavior: matchMedia("(prefers-reduced-motion: reduce)").matches
          ? "instant"
          : "smooth",
      });
      poll();
    } catch (err) {
      showError(err instanceof Error ? err.message : String(err));
    } finally {
      enableSign();
    }
  }

  function showError(message: string) {
    const box = $("options-error");
    box.textContent = message;
    box.hidden = false;
  }

  // --- actions & polling ----------------------------------------------------------------

  $("cancel").addEventListener("click", async () => {
    if (confirm("Stop signing this app?")) {
      await Api.post(`/api/jobs/${jobId}/cancel`);
      poll();
    }
  });
  $("delete-job").addEventListener("click", async () => {
    if (confirm("Delete this job and its log? Signed apps are kept.")) {
      await Api.del(`/api/jobs/${jobId}`);
      location.href = "/jobs";
    }
  });

  let timer: number | undefined;
  async function poll() {
    clearTimeout(timer);
    try {
      const data = await Api.get<Job>(`/api/jobs/${jobId}?since=${logCount}`);
      appendLog(data.log);
      logCount = data.log_total;
      job = data;
      render();
    } catch (err) {
      console.warn(err);
    }
    if (!DONE_STATES.includes(job.state) && job.state !== "review")
      timer = setTimeout(poll, 1000);
    else if (job.state === "review") timer = setTimeout(poll, 5000);
  }

  $<HTMLDetailsElement>("tech").open = matchMedia(
    "(min-width: 1220px)",
  ).matches;
  render();
  appendLog(job.log);
  logCount = job.log_total;
  poll();
  setInterval(() => {
    if (!DONE_STATES.includes(job.state))
      $("job-elapsed").textContent = Format.duration(
        Date.now() / 1000 - job.created,
      );
  }, 1000);
})();
