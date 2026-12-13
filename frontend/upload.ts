// The transfer belongs to the tab. Turbo replaces the page, including the controls,
// while the File and the running tus request stay here.
import { config, visit } from "@hotwired/turbo";
import { Upload, DetailedError } from "tus-js-client";

config.forms.mode = "off"; // Login, logout and the existing JSON forms handle their own submissions.
const headers = { "X-Requested-With": "sideload-signer" };
const key = "ipa-upload";
interface Transfer {
  name: string;
  size: number;
  modified: number;
  path?: string;
  finishing?: boolean;
  review?: string;
}

function restore(): Transfer | null {
  try {
    const saved = JSON.parse(sessionStorage.getItem(key) || "null");
    if (
      saved &&
      (!saved.review ||
        saved.review === saved.path?.replace("/api/uploads/", "/jobs/")) &&
      /^\/api\/uploads\/\d{8}-\d{6}-[a-f0-9]{6}$/.test(saved.path)
    )
      return saved;
  } catch {
    /* Storage may be unavailable. Uploads still work in this document. */
  }
  return null;
}
let transfer = restore();
let file: File | undefined;
let upload: Upload | undefined;
let loaded = 0;
let speed = 0;
let message = "";
let busy = false;

function save() {
  try {
    if (transfer?.path) sessionStorage.setItem(key, JSON.stringify(transfer));
    else sessionStorage.removeItem(key);
  } catch {
    /* Private browsing can disable storage. */
  }
}

function render() {
  document.documentElement.toggleAttribute("data-uploading", !!file || busy);
  const panel = document.getElementById("upload-progress");
  if (!panel) return;
  panel.hidden = !transfer;
  if (!transfer) return;
  const { name, size, review, finishing } = transfer;
  const percent = loaded / size;
  const pause = document.getElementById("upload-pause") as HTMLButtonElement;
  const cancel = document.getElementById("upload-cancel") as HTMLButtonElement;
  const link = document.getElementById("upload-review") as HTMLAnchorElement;
  pause.hidden = !!review || busy;
  pause.textContent = upload
    ? "Pause"
    : finishing
      ? "Retry"
      : file
        ? "Resume"
        : "Choose same IPA";
  cancel.disabled = busy;
  cancel.textContent = review || finishing ? "Dismiss" : "Cancel";
  link.hidden = !review;
  if (review) link.href = review;
  document.getElementById("upload-name")!.textContent = name;
  document
    .getElementById("upload-bar")!
    .style.setProperty("--p", String(percent));
  document.getElementById("upload-bytes")!.textContent =
    `${Format.bytes(loaded)} of ${Format.bytes(size)} (${Math.floor(percent * 100)}%)`;
  document.getElementById("upload-speed")!.textContent =
    upload && speed ? Format.bytes(speed) + "/s" : "";
  document.getElementById("upload-eta")!.textContent =
    message ||
    (review
      ? "Uploaded"
      : upload
        ? speed && loaded < size
          ? Format.duration((size - loaded) / speed) + " left"
          : "Uploading…"
        : "Paused");
}

function clearTransfer() {
  file = upload = undefined;
  transfer = null;
  loaded = speed = 0;
  busy = false;
  message = "";
  save();
  render();
}

async function finish() {
  if (!transfer?.path || busy) return;
  busy = true;
  upload = undefined;
  file = undefined;
  transfer.finishing = true;
  loaded = transfer.size;
  message = "Preparing review…";
  save();
  render();
  try {
    const result = await Api.post<{ url: string }>(transfer.path + "/finish");
    transfer.review = result.url;
    message = "";
    save();
    if (location.pathname === "/") visit(result.url);
  } catch (error) {
    message = (error as Error).message;
  } finally {
    busy = false;
    render();
  }
}

function start(selected: File) {
  if (upload || busy) return;
  if (!selected.name.toLowerCase().endsWith(".ipa") || selected.size < 2) {
    if (transfer) {
      message = "Choose the original IPA to resume.";
      render();
      return;
    }
    const error = document.getElementById("upload-error");
    if (error) {
      error.textContent = "Please choose a non-empty .ipa file.";
      error.hidden = false;
    }
    return;
  }
  if (
    transfer &&
    (selected.name !== transfer.name ||
      selected.size !== transfer.size ||
      selected.lastModified !== transfer.modified)
  ) {
    message = "Select the original IPA, or cancel to start over.";
    render();
    return;
  }
  const error = document.getElementById("upload-error");
  if (error) error.hidden = true;
  transfer ??= {
    name: selected.name,
    size: selected.size,
    modified: selected.lastModified,
  };
  file = selected;
  message = "";
  speed = 0;
  let lastTime = performance.now();
  let lastBytes: number | undefined;
  const current = new Upload(selected, {
    endpoint: transfer.path
      ? null
      : "/api/uploads?filename=" + encodeURIComponent(selected.name),
    uploadUrl: transfer.path,
    headers,
    storeFingerprintForResuming: false,
    // Bound request sizes for reverse proxies and checkpoint progress regularly.
    chunkSize: 8 * 1024 * 1024,
    retryDelays: [0, 1000, 2000, 4000, 8000, 15000],
    onUploadUrlAvailable() {
      if (current !== upload || !transfer) return;
      // Once created, retry this resource even if a proxy returns a temporary
      // error for HEAD. The client otherwise falls back to a fresh POST.
      current.options.endpoint = null;
      transfer.path = new URL(current.url!, location.origin).pathname;
      save();
    },
    onProgress(sent) {
      if (current !== upload) return;
      message = "";
      loaded = sent;
      const now = performance.now();
      lastBytes ??= sent;
      const seconds = (now - lastTime) / 1000;
      if (seconds >= 0.25) {
        const sample = Math.max(0, sent - lastBytes) / seconds;
        speed = speed ? speed * 0.7 + sample * 0.3 : sample;
        lastBytes = sent;
        lastTime = now;
      }
      render();
    },
    onShouldRetry(error) {
      const status = error.originalResponse?.getStatus() || 0;
      if (
        current !== upload ||
        (status >= 400 && status < 500 && ![409, 423].includes(status))
      )
        return false;
      message = "Reconnecting…";
      render();
      return true;
    },
    onError(error) {
      if (current !== upload) return;
      upload = undefined;
      const response = error instanceof DetailedError && error.originalResponse;
      message = "Upload interrupted. Resume to retry.";
      if (response) {
        if ([404, 410].includes(response.getStatus()))
          message = "Upload expired. Cancel and start again.";
        try {
          message = JSON.parse(response.getBody()).detail || message;
        } catch {
          /* HEAD has no body */
        }
      }
      render();
    },
    onSuccess() {
      if (current === upload) void finish();
    },
  });
  upload = current;
  render();
  current.start();
}

async function pauseOrCancel(cancel: boolean) {
  if (!transfer || busy) return;
  busy = true;
  const current = upload;
  upload = undefined;
  render();
  try {
    await current?.abort();
    if (cancel) {
      if (transfer.path && !transfer.review && !transfer.finishing) {
        // The abort can reach the server just after DELETE.
        for (const delay of [0, 150, 500, 1000]) {
          if (delay) await new Promise((resolve) => setTimeout(resolve, delay));
          const response = await fetch(transfer.path, {
            method: "DELETE",
            headers: { ...headers, "Tus-Resumable": "1.0.0" },
          });
          if (response.ok || [404, 410].includes(response.status)) break;
          if (response.status !== 423 || delay === 1000) throw new Error();
        }
      }
      clearTransfer();
    } else message = "Paused";
  } catch {
    message = "Could not stop the upload. Try again.";
  } finally {
    busy = false;
    render();
  }
}

const signedAt = new Intl.DateTimeFormat("en-GB", {
  day: "numeric",
  month: "short",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});
function bindPage() {
  if (transfer?.review === location.pathname) clearTransfer();
  if (!document.getElementById("upload-progress")) {
    void upload?.abort();
    clearTransfer();
    return;
  }
  // On Apps the panel takes the place of the drop target.
  document
    .getElementById("upload")
    ?.prepend(document.getElementById("upload-progress")!);
  render();
  const resume = document.querySelector<HTMLInputElement>("#upload-resume")!;
  resume.onchange = () => {
    if (resume.files?.length) start(resume.files[0]);
    resume.value = "";
  };
  document.getElementById("upload-pause")!.onclick = () => {
    if (upload) void pauseOrCancel(false);
    else if (transfer?.finishing) void finish();
    else if (file) start(file);
    else resume.click();
  };
  document.getElementById("upload-cancel")!.onclick = () =>
    void pauseOrCancel(true);

  document.querySelectorAll<HTMLElement>("[data-signed]").forEach((stamp) => {
    stamp.textContent = signedAt.format(Number(stamp.dataset.signed) * 1000);
  });
  const zone = document.getElementById("dropzone");
  const input = document.querySelector<HTMLInputElement>("#file");
  if (!zone || !input) return;
  zone.onclick = (event) => {
    if (event.target !== input) input.click();
  };
  zone.ondragover = (event) => {
    event.preventDefault();
    zone.classList.add("drag");
  };
  zone.ondragleave = (event) => {
    if (!zone.contains(event.relatedTarget as Node | null))
      zone.classList.remove("drag");
  };
  zone.ondrop = (event) => {
    event.preventDefault();
    zone.classList.remove("drag");
    if (event.dataTransfer?.files.length) start(event.dataTransfer.files[0]);
  };
  input.onchange = () => {
    if (input.files?.length) start(input.files[0]);
    input.value = "";
  };
}
document.addEventListener("turbo:load", bindPage);

async function recover() {
  const saved = transfer;
  if (!saved?.path || !document.getElementById("upload-progress")) return;
  if (saved.review) loaded = saved.size;
  else if (saved.finishing) return finish();
  else {
    try {
      const response = await fetch(saved.path, {
        method: "HEAD",
        headers: { ...headers, "Tus-Resumable": "1.0.0" },
      });
      if (saved !== transfer || upload) return;
      if ([404, 410].includes(response.status)) return clearTransfer();
      if (response.ok) loaded = Number(response.headers.get("Upload-Offset"));
      if (loaded === saved.size) return finish();
    } catch {
      /* The next resume will query the offset again. */
    }
  }
  render();
}
void recover();
