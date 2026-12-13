// Shared helpers for every page.
"use strict";

// iOS does not know extensions like .ipa or .p8. A picker that only names those counts as accepting
// anything there, so Safari also offers photos and the camera. A file type iOS knows, which is not
// an image, makes it open Files directly. Other systems keep the plain extensions: Windows would
// show programs for application/octet-stream.
if (document.documentElement.classList.contains("ios")) {
  for (const input of document.querySelectorAll<HTMLInputElement>(
    "input[data-ios-accept]",
  ))
    input.accept += "," + input.dataset.iosAccept;
}

const Api = {
  async request<T = unknown>(
    method: string,
    url: string,
    body?: unknown,
  ): Promise<T> {
    const isJson = !(body instanceof FormData);
    const headers: Record<string, string> = {
      "X-Requested-With": "sideload-signer",
    };
    if (body !== undefined && isJson)
      headers["Content-Type"] = "application/json";
    const res = await fetch(url, {
      method,
      headers,
      body: isJson ? JSON.stringify(body) : body,
    });
    if (res.status === 401) {
      location.href = "/login?next=" + encodeURIComponent(location.pathname);
      throw new Error("Not logged in");
    }
    const data = res.headers.get("content-type")?.includes("json")
      ? await res.json()
      : await res.text();
    if (!res.ok) throw new Error(data?.detail || data || res.statusText);
    return data;
  },
  get: <T>(url: string) => Api.request<T>("GET", url),
  post: <T>(url: string, body?: unknown) => Api.request<T>("POST", url, body),
  del: (url: string) => Api.request("DELETE", url),
};

const Format = {
  bytes(n: number) {
    if (n == null) return "–";
    const units = ["B", "KB", "MB", "GB"];
    let i = 0;
    while (n >= 1000 && i < units.length - 1) {
      n /= 1000;
      i++;
    }
    return (i < 2 ? n.toFixed(0) : n.toFixed(1)) + " " + units[i];
  },
  duration(s: number) {
    if (s == null || !isFinite(s)) return "";
    if (s < 1) return "<1 s";
    if (s < 60) return Math.round(s) + " s";
    const m = Math.floor(s / 60),
      r = Math.round(s % 60);
    return r ? `${m} min ${r} s` : `${m} min`;
  },
  time(ts: number) {
    return new Date(ts * 1000).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  },
  date(iso: string | number) {
    return iso
      ? new Date(iso).toLocaleDateString("en-GB", {
          day: "numeric",
          month: "short",
          year: "numeric",
        })
      : "–";
  },
};

type Child = Node | string | null;
function el(
  tag: string,
  attrs: Record<string, string | number | boolean | undefined> = {},
  ...children: (Child | Child[])[]
) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") node.className = String(v);
    else if (k === "text") node.textContent = String(v);
    else node.setAttribute(k, v === true ? "" : String(v));
  }
  for (const c of children.flat())
    if (c != null)
      node.append(c instanceof Node ? c : document.createTextNode(c));
  return node;
}

// A line icon from app.css, e.g. icon("i i-check").
function icon(cls: string) {
  return el("span", { class: cls, "aria-hidden": "true" });
}

// The seal with "Valid until …" (amber within 30 days, red once expired), like _macros.html.
function validity(expires: string) {
  const days = expires
    ? (new Date(expires).getTime() - Date.now()) / 86400000
    : null;
  const cls =
    days == null ? "" : days < 0 ? " expired" : days < 30 ? " soon" : "";
  return el(
    "span",
    { class: "validity" + cls },
    icon("i i-seal"),
    `${days != null && days < 0 ? "Expired" : "Valid until"} ${Format.date(expires)}`,
  );
}

// Delete buttons on build pages.
document.addEventListener("click", async (event) => {
  const button =
    event.target instanceof Element &&
    event.target.closest<HTMLButtonElement>("[data-delete-build]");
  if (!button) return;
  if (!confirm("Delete this version? Apps already installed keep working."))
    return;
  await Api.del("/api/builds/" + button.dataset.deleteBuild);
  location.href = "/";
});

// Copy buttons: copy the text of the element named by data-copy.
document.addEventListener("click", async (event) => {
  const button =
    event.target instanceof Element &&
    event.target.closest<HTMLButtonElement>("[data-copy]");
  const source = button && document.getElementById(button.dataset.copy!);
  if (!button || !source) return;
  let copied: boolean;
  try {
    await navigator.clipboard.writeText(source.textContent!.trim());
    copied = true;
  } catch {
    // The Clipboard API needs HTTPS or localhost. Otherwise select the text and copy that.
    getSelection()?.selectAllChildren(source);
    copied = document.execCommand("copy");
  }
  const label = button.lastElementChild!;
  const icon = button.firstElementChild!;
  // If copying failed, the command stays selected for the user to copy.
  label.textContent = copied ? "Copied" : "Selected";
  if (copied) icon.classList.replace("i-copy", "i-check");
  button.classList.toggle("copied", copied);
  clearTimeout(Number(button.dataset.timer));
  button.dataset.timer = String(
    setTimeout(() => {
      label.textContent = "Copy";
      icon.classList.replace("i-check", "i-copy");
      button.classList.remove("copied");
    }, 2000),
  );
});

// Text with **bold** markers -> nodes (never HTML, so user data stays inert).
function richText(text: string) {
  return text
    .split(/(\*\*[^*]+\*\*)/)
    .filter(Boolean)
    .map((part) =>
      part.startsWith("**") && part.endsWith("**")
        ? el("strong", { text: part.slice(2, -2) })
        : document.createTextNode(part),
    );
}

// A guided fix (see signing/fixes.py) as a card with numbered steps.
interface Fix {
  title: string;
  problem: string;
  steps: string[];
  link?: string;
  link_label?: string;
  alternative?: string;
}
function renderFix(
  fix: Fix,
  { resignBuild }: { resignBuild?: string | null } = {},
) {
  const actions = el(
    "div",
    { class: "row gap wrap" },
    fix.link
      ? el("a", {
          class: "button primary",
          href: fix.link,
          target: "_blank",
          rel: "noopener",
          text: fix.link_label || "Open developer portal",
        })
      : null,
    resignBuild
      ? el("button", {
          class: "button",
          "data-resign": resignBuild,
          text: "Sign again",
        })
      : null,
  );
  return el(
    "article",
    { class: "card fix" },
    el("h2", {}, icon("i lg i-alert"), fix.title),
    el("p", { text: fix.problem }),
    el("h3", { text: "How to fix it" }),
    el(
      "ol",
      { class: "steps" },
      fix.steps.map((step) => el("li", {}, richText(step))),
    ),
    actions,
    fix.alternative
      ? el("p", { class: "muted small alt" }, richText(fix.alternative))
      : null,
  );
}

// "Sign again" buttons (build page, job result, fixes).
document.addEventListener("click", async (event) => {
  const button =
    event.target instanceof Element &&
    event.target.closest<HTMLButtonElement>("[data-resign]");
  if (!button) return;
  button.disabled = true;
  try {
    const review = button.dataset.review === "1" ? 1 : 0;
    const data = await Api.post<{ url: string }>(
      `/api/builds/${button.dataset.resign}/resign?review=${review}`,
    );
    location.href = data.url;
  } catch (err) {
    button.disabled = false;
    alert(err instanceof Error ? err.message : String(err));
  }
});

const fixesBox = document.getElementById("build-fixes");
if (fixesBox) {
  const fixes: Fix[] = JSON.parse(
    document.getElementById("fixes-data")!.textContent!,
  );
  fixesBox.replaceChildren(
    ...fixes.map((fix) =>
      renderFix(fix, { resignBuild: fixesBox.dataset.build }),
    ),
  );
}
