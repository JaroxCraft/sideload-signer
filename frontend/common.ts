// Shared helpers for every page:
// Api talks to the server, Format turns numbers and dates into text, el() makes a page element,
// icon() makes an icon, and renderFix() shows a guided fix.
"use strict";

const MS_PER_DAY = 86400000;
const EXPIRES_SOON_DAYS = 30;
const SECONDS_TO_SHOW_COPIED = 2;

// Talking to the server. Files (FormData) are sent as they are, everything else as JSON.
const Api = {
  async request<T = unknown>(
    method: string,
    url: string,
    body?: unknown,
  ): Promise<T> {
    const sendsFiles = body instanceof FormData;
    // The server only accepts changes from pages that send this header (other sites cannot).
    const headers: Record<string, string> = {
      "X-Requested-With": "sideload-signer",
    };
    if (body !== undefined && !sendsFiles)
      headers["Content-Type"] = "application/json";
    const response = await fetch(url, {
      method,
      headers,
      body: sendsFiles ? body : JSON.stringify(body),
    });
    // 401 means "not logged in": go to the login page and come back here afterwards.
    if (response.status === 401) {
      location.href = "/login?next=" + encodeURIComponent(location.pathname);
      throw new Error("Not logged in");
    }
    const data = response.headers.get("content-type")?.includes("json")
      ? await response.json()
      : await response.text();
    if (!response.ok)
      throw new Error(data?.detail || data || response.statusText);
    return data;
  },
  get: <T>(url: string) => Api.request<T>("GET", url),
  post: <T>(url: string, body?: unknown) => Api.request<T>("POST", url, body),
  del: (url: string) => Api.request("DELETE", url),
};

// Numbers, durations and dates as people read them.
const Format = {
  bytes(count: number) {
    if (count == null) return "–";
    const units = ["B", "KB", "MB", "GB"];
    let size = count;
    let unit = 0;
    while (size >= 1000 && unit < units.length - 1) {
      size /= 1000;
      unit++;
    }
    const decimals = unit < 2 ? 0 : 1; // "532 KB", but "1.4 MB"
    return size.toFixed(decimals) + " " + units[unit];
  },
  duration(seconds: number) {
    if (seconds == null || !isFinite(seconds)) return "";
    if (seconds < 1) return "<1 s";
    if (seconds < 60) return Math.round(seconds) + " s";
    const minutes = Math.floor(seconds / 60);
    const remainingSeconds = Math.round(seconds % 60);
    return remainingSeconds
      ? `${minutes} min ${remainingSeconds} s`
      : `${minutes} min`;
  },
  time(timestamp: number) {
    return new Date(timestamp * 1000).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  },
  date(moment: string | number) {
    return moment
      ? new Date(moment).toLocaleDateString("en-GB", {
          day: "numeric",
          month: "short",
          year: "numeric",
        })
      : "–";
  },
};

type Child = Node | string | null;
// "el" is used by every page script, so keep its name.
// Make a page element: tag name, attributes, then children. el("p", { class: "muted", text: "Hello" }, ...children).
// Text children are added as text, never as HTML.
function el(
  tag: string,
  attributes: Record<string, string | number | boolean | undefined> = {},
  ...children: (Child | Child[])[]
) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value == null || value === false) continue;
    if (name === "class") node.className = String(value);
    else if (name === "text") node.textContent = String(value);
    else node.setAttribute(name, value === true ? "" : String(value));
  }
  for (const child of children.flat())
    if (child != null)
      node.append(
        child instanceof Node ? child : document.createTextNode(child),
      );
  return node;
}

// A line icon from app.css, e.g. icon("i i-check"). Other scripts use this name, so keep it.
function icon(classes: string) {
  return el("span", { class: classes, "aria-hidden": "true" });
}

// The seal with "Valid until …" (amber within 30 days, red once expired), like _macros.html.
function validity(expires: string) {
  const daysLeft = expires
    ? (new Date(expires).getTime() - Date.now()) / MS_PER_DAY
    : null;
  const expired = daysLeft != null && daysLeft < 0;
  return el(
    "span",
    { class: "validity" + validityClass(daysLeft) },
    icon("i i-seal"),
    `${expired ? "Expired" : "Valid until"} ${Format.date(expires)}`,
  );
}

function validityClass(daysLeft: number | null) {
  if (daysLeft == null) return "";
  if (daysLeft < 0) return " expired";
  if (daysLeft < EXPIRES_SOON_DAYS) return " soon";
  return "";
}

// The button that was clicked (or that holds what was clicked), if it matches ``selector``.
function clickedButton(event: Event, selector: string) {
  return event.target instanceof Element
    ? event.target.closest<HTMLButtonElement>(selector)
    : null;
}

// Delete buttons on build pages.
document.addEventListener("click", async (event) => {
  const button = clickedButton(event, "[data-delete-build]");
  if (!button) return;
  if (!confirm("Delete this version? Apps already installed keep working."))
    return;
  await Api.del("/api/builds/" + button.dataset.deleteBuild);
  Turbo.visit("/");
});

// Copy buttons: copy the text of the element named by data-copy.
document.addEventListener("click", async (event) => {
  const button = clickedButton(event, "[data-copy]");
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
  const buttonIcon = button.firstElementChild!;
  // If copying failed, the command stays selected for the user to copy.
  label.textContent = copied ? "Copied" : "Selected";
  if (copied) buttonIcon.classList.replace("i-copy", "i-check");
  button.classList.toggle("copied", copied);
  // A quick second click restarts the wait before the button reads "Copy" again.
  clearTimeout(Number(button.dataset.timer));
  button.dataset.timer = String(
    setTimeout(() => {
      label.textContent = "Copy";
      buttonIcon.classList.replace("i-check", "i-copy");
      button.classList.remove("copied");
    }, SECONDS_TO_SHOW_COPIED * 1000),
  );
});

// Text with **bold** markers -> nodes (never HTML, so user data stays inert).
function richText(text: string) {
  return (
    text
      // Split at every **bold** piece, keeping the pieces themselves in the result.
      .split(/(\*\*[^*]+\*\*)/)
      .filter(Boolean)
      .map((part) =>
        part.startsWith("**") && part.endsWith("**")
          ? el("strong", { text: part.slice(2, -2) })
          : document.createTextNode(part),
      )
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
  const button = clickedButton(event, "[data-resign]");
  if (!button) return;
  button.disabled = true;
  try {
    const review = button.dataset.review === "1" ? 1 : 0;
    const data = await Api.post<{ url: string }>(
      `/api/builds/${button.dataset.resign}/resign?review=${review}`,
    );
    Turbo.visit(data.url);
  } catch (error) {
    button.disabled = false;
    alert(error instanceof Error ? error.message : String(error));
  }
});

document.addEventListener("turbo:load", () => {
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

  // The guided fixes on a build page; the page hands them over as JSON.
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
});
