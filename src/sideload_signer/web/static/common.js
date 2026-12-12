// Shared helpers for every page.
"use strict";

// iPhones and iPads (iPadOS reports itself as a Mac with touch).
const isIOS =
  /iPhone|iPad|iPod/.test(navigator.userAgent) ||
  (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
if (isIOS) document.documentElement.classList.add("ios");

const Api = {
  async request(method, url, body, isJson = true) {
    const headers = { "X-Requested-With": "sideload-signer" };
    if (body !== undefined && isJson)
      headers["Content-Type"] = "application/json";
    const res = await fetch(url, {
      method,
      headers,
      body: isJson && body !== undefined ? JSON.stringify(body) : body,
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
  get: (url) => Api.request("GET", url),
  post: (url, body) => Api.request("POST", url, body),
  del: (url) => Api.request("DELETE", url),
};

const Format = {
  bytes(n) {
    if (n == null) return "–";
    const units = ["B", "KB", "MB", "GB"];
    let i = 0;
    while (n >= 1000 && i < units.length - 1) {
      n /= 1000;
      i++;
    }
    return (i < 2 ? n.toFixed(0) : n.toFixed(1)) + " " + units[i];
  },
  duration(s) {
    if (s == null || !isFinite(s)) return "";
    if (s < 1) return "<1 s";
    if (s < 60) return Math.round(s) + " s";
    const m = Math.floor(s / 60),
      r = Math.round(s % 60);
    return r ? `${m} min ${r} s` : `${m} min`;
  },
  time(ts) {
    return new Date(ts * 1000).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  },
  date(iso) {
    return iso
      ? new Date(iso).toLocaleDateString("en-GB", {
          day: "numeric",
          month: "short",
          year: "numeric",
        })
      : "–";
  },
};

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") node.className = v;
    else if (k === "text") node.textContent = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat())
    if (c != null)
      node.append(c instanceof Node ? c : document.createTextNode(c));
  return node;
}

// A line icon from app.css, e.g. icon("i i-check").
function icon(cls) {
  return el("span", { class: cls, "aria-hidden": "true" });
}

// The seal with "Valid until …" (amber within 30 days, red once expired), like _macros.html.
function validity(expires) {
  const days = expires ? (new Date(expires) - Date.now()) / 86400000 : null;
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
  const button = event.target.closest("[data-delete-build]");
  if (!button) return;
  if (!confirm("Delete this version? Apps already installed keep working."))
    return;
  await Api.del("/api/builds/" + button.dataset.deleteBuild);
  location.href = "/";
});

// Text with **bold** markers -> nodes (never HTML, so user data stays inert).
function richText(text) {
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
function renderFix(fix, { resignBuild } = {}) {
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
  const button = event.target.closest("[data-resign]");
  if (!button) return;
  button.disabled = true;
  try {
    const review = button.dataset.review === "1" ? 1 : 0;
    const data = await Api.post(
      `/api/builds/${button.dataset.resign}/resign?review=${review}`,
    );
    location.href = data.url;
  } catch (err) {
    button.disabled = false;
    alert(err.message);
  }
});
