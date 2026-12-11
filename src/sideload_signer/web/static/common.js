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
      ? new Date(iso).toLocaleDateString([], {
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

// Delete buttons on build pages.
document.addEventListener("click", async (event) => {
  const button = event.target.closest("[data-delete-build]");
  if (!button) return;
  if (!confirm("Delete this signed build? Installed copies keep working."))
    return;
  await Api.del("/api/builds/" + button.dataset.deleteBuild);
  location.href = "/";
});
