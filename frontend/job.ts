// The page of one job: live progress, and the form with its settings. The server renders the parts;
// this fetches them again whenever the job changes.
import { visit } from "@hotwired/turbo";
import { message, post, send } from "./api";

interface News {
  revision: number;
  state: string;
  title: string;
  parts: Record<string, string>;
  log: { t: number; level: string; message: string }[];
  log_total: number;
  finished: boolean;
}

const wait = (milliseconds: number) =>
  new Promise((resolve) => setTimeout(resolve, milliseconds));

/** Follow the job of the open page until it is finished or the page is left. */
export async function followJob(ready: (part: ParentNode) => void) {
  const job = document.getElementById("job");
  if (!job) return;
  const leave = new AbortController();
  document.addEventListener("turbo:before-render", () => leave.abort(), {
    once: true,
  });
  const lines = document.getElementById("log")!;
  const shown = new Map<string, string>();
  let state = job.dataset.state;
  let revision = 0; // the first answer comes at once and brings the log
  let log = 0;
  let failures = 0;
  while (!leave.signal.aborted) {
    try {
      const url = `/api/jobs/${job.dataset.id}/live?revision=${revision}&log=${log}`;
      const news = await send<News>("GET", url, undefined, leave.signal);
      failures = 0;
      for (const [id, html] of Object.entries(news.parts)) {
        // While the settings are being filled in, they are the user's.
        const filling =
          id === "job-main" && state === "review" && news.state === "review";
        const first =
          revision === 0 && news.revision === Number(job.dataset.revision);
        const same = shown.get(id) === html || first || filling;
        shown.set(id, html);
        if (same) continue;
        const part = document.getElementById(id)!;
        part.innerHTML = html;
        ready(part);
      }
      append(lines, news.log);
      if (news.state !== state) {
        state = news.state;
        document.title = `${news.title} · Sideload Signer`;
        document.dispatchEvent(new Event("list-changed"));
        if (news.state === "done" || news.state === "review")
          scrollTo({ top: 0 });
      } else if (state === "running")
        document.title = `${news.title} · Sideload Signer`;
      ({ revision } = news);
      log = news.log_total;
      if (news.finished) return;
    } catch (error) {
      if (leave.signal.aborted) return;
      if (message(error).includes("404")) return;
      await wait(Math.min(1000 * 2 ** failures++, 15000));
    }
  }
}

function append(box: HTMLElement, entries: News["log"]) {
  const atEnd = box.scrollHeight - box.scrollTop - box.clientHeight < 40;
  for (const { t, level, message } of entries) {
    const line = document.createElement("p");
    line.className = level;
    const time = document.createElement("time");
    time.textContent = new Date(t * 1000).toLocaleTimeString("en-GB");
    line.append(time, message);
    box.append(line);
  }
  if (atEnd && entries.length) box.scrollTop = box.scrollHeight;
}

/** The form as signing options (see src/signing/options.rs). */
function options(form: HTMLFormElement) {
  const data = new FormData(form);
  const text = (name: string) => String(data.get(name) ?? "").trim();
  const boxes = (kind: string, on: boolean) =>
    [...form.querySelectorAll<HTMLInputElement>(`[data-kind=${kind}]`)]
      .filter((box) => box.checked === on)
      .map((box) => box.value);
  // Switches the app has no use for are not in the form and keep their default.
  const flags = Object.fromEntries(
    [
      ...form.querySelectorAll<HTMLInputElement>("input[type=checkbox][name]"),
    ].map((box) => [box.name, box.checked]),
  );
  const name = text("display_name");
  const level = text("zip_level");
  return {
    ...flags,
    display_name: name === form.dataset.name ? "" : name,
    // With a bundle ID of its own, an app cannot also use the App ID form.
    bundle_id_mode: text("bundle_id") ? "original" : text("bundle_id_mode"),
    bundle_id: text("bundle_id"),
    version: text("version"),
    minimum_os: text("minimum_os"),
    remove_extensions: boxes("extension", false),
    remove_dylibs: boxes("library", false),
    inject: boxes("tweak", true),
    icon: boxes("icon", true).at(-1) ?? "",
    zip_level: level === "" ? null : Number(level),
  };
}

export async function submitOptions(form: HTMLFormElement) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  problem.textContent = "";
  button.disabled = true;
  try {
    // The page is following the job and shows the progress on its own.
    await post(`/api/jobs/${form.dataset.id}/options`, options(form));
  } catch (error) {
    problem.textContent = message(error);
    button.disabled = false;
  }
}

/** Tweaks and icons are uploaded as soon as they are chosen. */
export async function attach(input: HTMLInputElement) {
  const form = input.form!;
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const icon = input.id === "icon";
  const list = document.getElementById(icon ? "attached-icon" : "attached")!;
  const sign = form.querySelector<HTMLButtonElement>("button.primary")!;
  const usable = !sign.disabled;
  problem.textContent = "";
  input.disabled = sign.disabled = true;
  try {
    for (const file of input.files ?? []) {
      const body = new FormData();
      body.append("file", file);
      const { name } = await post<{ name: string }>(
        `/api/jobs/${form.dataset.id}/attachments`,
        body,
      );
      if (icon) list.replaceChildren();
      const known = [...list.querySelectorAll("input")].find(
        (box) => box.value === name,
      );
      if (known) known.checked = true;
      else list.append(checkbox(icon ? "icon" : "tweak", name));
    }
  } catch (error) {
    problem.textContent = message(error);
  } finally {
    input.value = "";
    input.disabled = false;
    sign.disabled = !usable;
  }
}

function checkbox(kind: string, name: string) {
  const label = document.createElement("label");
  label.className = "check";
  const box = document.createElement("input");
  box.type = "checkbox";
  box.dataset.kind = kind;
  box.value = name;
  box.checked = true;
  const text = document.createElement("span");
  text.textContent = name;
  label.append(box, text);
  return label;
}

export async function saveSettings(
  form: HTMLFormElement,
  confirmed: () => Promise<boolean>,
) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  const data = new FormData(form);
  const removes =
    data.has("remove_CERT_P12") || data.has("remove_ASC_KEY_FILE");
  if (removes && !(await confirmed())) return;
  button.disabled = true;
  problem.textContent = "";
  try {
    await post("/api/settings", data);
    visit("/settings?saved=1", { action: "replace" });
  } catch (error) {
    problem.textContent = message(error);
    button.disabled = false;
  }
}
