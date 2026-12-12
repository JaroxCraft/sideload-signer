// Job page: live stages, upload/signing stats, tables, log viewer and the options form.
"use strict";

(() => {
  const root = document.getElementById("job");
  if (!root) return;
  const jobId = root.dataset.jobId;
  const $ = (id) => document.getElementById(id);
  const KIND = {
    app: "App",
    extension: "Extension",
    watch_app: "Watch app",
    app_clip: "App Clip",
  };
  const DONE_STATES = ["done", "failed", "cancelled"];

  let job = JSON.parse($("initial").textContent);
  let logCount = 0;
  let optionsBuilt = false;
  const attachments = { inject: [], icon: "" };

  // --- rendering ------------------------------------------------------------------------

  function render() {
    const app = job.app || {};
    $("job-title").textContent = app.name || job.filename;
    $("job-subtitle").textContent = app.bundle_id
      ? `${app.version || ""}${app.build && app.build !== app.version ? " (" + app.build + ")" : ""} · ${app.bundle_id} · ${job.filename}`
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
    state.className = "badge " + job.state;
    state.textContent =
      job.state === "review"
        ? "needs options"
        : job.state === "queued" && job.queue_position > 1
          ? `queued (#${job.queue_position})`
          : job.state;
    $("job-bar").style.width = (job.progress * 100).toFixed(1) + "%";

    const running = job.stages.find((s) => s.state === "running");
    $("job-stage-label").textContent = running
      ? `${running.label}${running.detail ? " – " + running.detail : ""}`
      : job.state === "review"
        ? "Waiting for your options"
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
    $("cancel").hidden = DONE_STATES.includes(job.state);
    $("delete-job").hidden = !DONE_STATES.includes(job.state);
    $("review").hidden = job.state !== "review";
    if (job.state === "review" && !optionsBuilt) buildOptions();
  }

  function renderStages() {
    const list = $("stages");
    list.replaceChildren(
      ...job.stages.map((s) => {
        let detail = s.detail || "";
        if (s.key === "upload" && job.upload?.bytes && s.state === "running") {
          detail = `${Format.bytes(job.upload.bytes)} · ${job.upload.mb_per_s ?? "?"} MB/s`;
        }
        if (s.state === "running" && s.progress != null)
          detail += ` (${Math.round(s.progress * 100)}%)`;
        const mark = { done: "✓", failed: "✕" }[s.state] || "";
        return el(
          "li",
          { class: "stage " + s.state },
          el("span", { class: "mark", text: mark }),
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
    const box = $("fixes");
    const resign =
      job.state === "done" && job.build?.has_source ? job.build.build_id : null;
    box.replaceChildren(
      ...(job.fixes || []).map((f) => renderFix(f, { resignBuild: resign })),
    );
  }

  function renderResult() {
    const box = $("result");
    const build = job.build;
    box.hidden = !(job.state === "done" && build);
    if (box.hidden) return;
    box.replaceChildren(
      build.icon_url
        ? el("img", { class: "icon", src: build.icon_url, alt: "" })
        : el("div", { class: "icon placeholder", text: build.name[0] }),
      el(
        "div",
        { class: "grow stack" },
        el(
          "div",
          {},
          el("strong", { text: `${build.name} ${build.version} is ready` }),
          el("div", {
            class: "muted small",
            text: `${Format.bytes(build.size)} · valid until ${Format.date(build.profile_expires)}`,
          }),
        ),
        el(
          "div",
          { class: "row gap wrap" },
          el("a", {
            class: "button primary ios-only",
            href: build.install_url,
            text: "Install",
          }),
          el("a", {
            class: "button",
            href: "/builds/" + build.build_id,
            text: "Details & QR code",
          }),
          el("a", {
            class: "button",
            href: `/api/builds/${build.build_id}/download`,
            text: "Download IPA",
          }),
          build.has_source
            ? el("button", {
                class: "button",
                "data-resign": build.build_id,
                "data-review": "1",
                text: "Sign again with options",
              })
            : null,
        ),
      ),
      el("img", {
        class: "qr desktop-only",
        src: `/i/${build.token}/qr.svg`,
        width: 120,
        height: 120,
        alt: "QR code",
      }),
    );
  }

  function renderWarnings() {
    const box = $("warnings");
    box.hidden = !job.warnings.length;
    box.replaceChildren(
      el("h2", { text: `Warnings (${job.warnings.length})` }),
      el(
        "ul",
        {},
        job.warnings.map((w) => el("li", {}, linkify(w))),
      ),
    );
    const err = $("error");
    err.hidden = !job.error || job.state === "done";
    err.replaceChildren(
      el("h2", {
        text: job.state === "cancelled" ? "Cancelled" : "Signing failed",
      }),
      el("p", { text: job.error }),
    );
  }

  function linkify(text) {
    const parts = text.split(/(https:\/\/\S+)/);
    return parts.map((p) =>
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
          ? `${Format.bytes(job.upload.bytes)} in ${Format.duration(job.upload.seconds)} (${job.upload.mb_per_s} MB/s)`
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
    $("bundles").tBodies[0].replaceChildren(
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
      .querySelector("tbody")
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
                ? el("span", { class: "badge done", text: " new" })
                : null,
            ),
            el(
              "td",
              {},
              p.profile,
              p.created_profile
                ? el("span", { class: "badge done", text: " new" })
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
      .querySelector("tbody")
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
                ? el("span", { class: "badge done", text: "ok" })
                : el("span", {
                    class: "badge failed",
                    text: c.errors.join("; "),
                  }),
            ),
          ),
        ),
      );
  }

  function appendLog(entries) {
    const box = $("log");
    const follow = $("log-follow").checked;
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
    $("log").classList.toggle("hide-debug", !e.target.checked),
  );
  $("log").classList.add("hide-debug");

  // --- options form ---------------------------------------------------------------------

  function buildOptions() {
    optionsBuilt = true;
    const form = $("options-form");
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
              b.relpath
                .split("/")
                .pop()
                .replace(/\.appex$/, ""),
              el("span", {
                class: "meta",
                text: (b.extension_point || "").replace(/^com\.apple\./, ""),
              }),
            ),
          )
        : [
            el("p", {
              class: "muted small",
              text: "This app has no extensions.",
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
              text: "Tweak libraries already in this app (untick to remove):",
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
                el("span", { class: "mono", text: d }),
              ),
            ),
          ]
        : []),
    );
    form.version.placeholder = job.app?.version || "unchanged";
    form.display_name.placeholder = job.app?.name || "unchanged";
    form.minimum_os.placeholder = job.app?.minimum_os || "unchanged";
    const team = root.dataset.team;
    $("app-id-preview").textContent =
      job.app?.bundle_id && team ? `(${job.app.bundle_id}.${team})` : "";
    const syncMode = () => {
      form.bundle_id.disabled = form.bundle_id_mode.value !== "custom";
    };
    form
      .querySelectorAll("[name=bundle_id_mode]")
      .forEach((r) => r.addEventListener("change", syncMode));
    $("remember-label").textContent =
      `Remember these options for future versions of ${job.app?.name || "this app"}`;
    applySaved(form, job.saved_options);
    syncMode();

    form.querySelectorAll("[data-attach]").forEach((input) =>
      input.addEventListener("change", async () => {
        for (const file of input.files) {
          const body = new FormData();
          body.append("file", file);
          try {
            const res = await Api.request(
              "POST",
              `/api/jobs/${jobId}/attachments`,
              body,
              false,
            );
            if (input.dataset.attach === "icon") attachments.icon = res.name;
            else if (!attachments.inject.includes(res.name))
              attachments.inject.push(res.name);
            showAttached();
          } catch (err) {
            showError(err.message);
          }
        }
      }),
    );
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      submit(collect(form));
    });
    $("use-defaults").addEventListener("click", () => submit({}));
  }

  function showAttached() {
    const items = [
      ...attachments.inject.map((n) => "Tweak: " + n),
      ...(attachments.icon ? ["Icon: " + attachments.icon] : []),
    ];
    $("attached").replaceChildren(...items.map((t) => el("li", { text: t })));
  }

  // Pre-fill the form with the options remembered for this app.
  function applySaved(form, saved) {
    if (!saved) return;
    $("saved-note").hidden = false;
    $("saved-note").textContent =
      "Pre-filled with the options you saved for this app.";
    for (const key of ["display_name", "minimum_os"])
      if (saved[key]) form[key].value = saved[key];
    const mode = saved.bundle_id
      ? "custom"
      : saved.bundle_id_mode || "original";
    form.querySelector(`[name=bundle_id_mode][value=${mode}]`).checked = true;
    if (saved.bundle_id) form.bundle_id.value = saved.bundle_id;
    for (const key of [
      "remove_watch_apps",
      "remove_app_clips",
      "inject_into_extensions",
      "enable_file_sharing",
      "remove_device_restrictions",
    ])
      if (key in saved) form[key].checked = !!saved[key];
    const removed = new Set(saved.remove_extensions || []);
    form.querySelectorAll("[data-ext]").forEach((c) => {
      c.checked = !saved.remove_all_extensions && !removed.has(c.dataset.ext);
    });
    const dropped = new Set(saved.remove_dylibs || []);
    form
      .querySelectorAll("[data-dylib]")
      .forEach((c) => (c.checked = !dropped.has(c.dataset.dylib)));
    if (saved.zip_level != null) form.zip_level.value = String(saved.zip_level);
  }

  function collect(form) {
    const value = (name) => form[name].value.trim();
    const mode = form.bundle_id_mode.value;
    const opts = {
      display_name: value("display_name"),
      bundle_id_mode: mode === "app_id" ? "app_id" : "original",
      bundle_id: mode === "custom" ? value("bundle_id") : "",
      remember: form.remember.checked,
      version: value("version"),
      minimum_os: value("minimum_os"),
      remove_extensions: [...form.querySelectorAll("[data-ext]")]
        .filter((c) => !c.checked)
        .map((c) => c.dataset.ext),
      remove_watch_apps: form.remove_watch_apps.checked,
      remove_app_clips: form.remove_app_clips.checked,
      inject: attachments.inject,
      inject_into_extensions: form.inject_into_extensions.checked,
      remove_dylibs: [...form.querySelectorAll("[data-dylib]")]
        .filter((c) => !c.checked)
        .map((c) => c.dataset.dylib),
      enable_file_sharing: form.enable_file_sharing.checked,
      remove_device_restrictions: form.remove_device_restrictions.checked,
      icon: attachments.icon,
    };
    if (form.zip_level.value !== "")
      opts.zip_level = Number(form.zip_level.value);
    return opts;
  }

  async function submit(options) {
    $("options-error").hidden = true;
    try {
      await Api.post(`/api/jobs/${jobId}/options`, options);
      $("review").hidden = true;
      poll();
    } catch (err) {
      showError(err.message);
    }
  }

  function showError(message) {
    const box = $("options-error");
    box.textContent = message;
    box.hidden = false;
  }

  // --- actions & polling ----------------------------------------------------------------

  $("cancel").addEventListener("click", async () => {
    if (confirm("Cancel this job?")) {
      await Api.post(`/api/jobs/${jobId}/cancel`);
      poll();
    }
  });
  $("delete-job").addEventListener("click", async () => {
    if (confirm("Delete this job and its log? Signed builds are kept.")) {
      await Api.del(`/api/jobs/${jobId}`);
      location.href = "/jobs";
    }
  });

  let timer = null;
  async function poll() {
    clearTimeout(timer);
    try {
      const data = await Api.get(`/api/jobs/${jobId}?since=${logCount}`);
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

  render();
  appendLog(job.log);
  logCount = job.log_total;
  // Re-fetch once so the queue position and build info are filled in.
  poll();
  setInterval(() => {
    if (!DONE_STATES.includes(job.state))
      $("job-elapsed").textContent = Format.duration(
        Date.now() / 1000 - job.created,
      );
  }, 1000);
})();
