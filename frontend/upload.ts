// Uploading an IPA. The transfer belongs to the tab: Turbo replaces the page around it, while the
// file and the running request stay here. After a reload it continues once the same file is chosen.
import { visit } from "@hotwired/turbo";
import { DetailedError, Upload } from "tus-js-client";
import { OWN_PAGE, message as text, post } from "./api";

const KEY = "ipa-upload";
const TUS = { ...OWN_PAGE, "Tus-Resumable": "1.0.0" };
/** Small enough for the request limits of common proxies. */
const CHUNK = 8 * 1024 * 1024;

interface Transfer {
  name: string;
  size: number;
  modified: number;
  path?: string;
  finishing?: boolean;
  /** The page to go on with, once the server has the file. */
  done?: string;
}

let transfer = restore();
let file: File | undefined;
let upload: Upload | undefined;
let sent = 0;
let speed = 0;
let note = "";
let busy = false;

export const uploading = () => !!file || busy;

function restore(): Transfer | null {
  try {
    const saved = JSON.parse(sessionStorage.getItem(KEY) || "null");
    if (/^\/api\/uploads\/\d{8}-\d{6}-[a-f0-9]{6}$/.test(saved?.path))
      return { ...saved, done: undefined };
  } catch {
    // Without storage, uploads still work until the page is reloaded.
  }
  return null;
}

function save() {
  try {
    if (transfer?.path && !transfer.done)
      sessionStorage.setItem(KEY, JSON.stringify(transfer));
    else sessionStorage.removeItem(KEY);
  } catch {
    // See restore().
  }
}

const element = <T extends HTMLElement>(id: string) =>
  document.getElementById(id) as T | null;

function megabytes(bytes: number) {
  return bytes < 1e9
    ? (bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0) + " MB"
    : (bytes / 1e9).toFixed(1) + " GB";
}

function timeLeft() {
  const seconds = (transfer!.size - sent) / speed;
  return seconds < 60
    ? `${Math.max(1, Math.round(seconds))} s left`
    : `${Math.round(seconds / 60)} min left`;
}

function render() {
  const box = element("transfer");
  if (!box) return;
  box.hidden = !transfer;
  const choose = element<HTMLButtonElement>("choose");
  if (choose) choose.hidden = !!transfer;
  if (!transfer) return;
  const { size, done, finishing, name } = transfer;
  element("transfer-name")!.textContent = name;
  element<HTMLProgressElement>("transfer-bar")!.value = sent / size;
  element("transfer-size")!.textContent =
    `${megabytes(sent)} of ${megabytes(size)}`;
  element("transfer-note")!.textContent =
    note ||
    (done
      ? "Uploaded"
      : !upload
        ? "Paused"
        : speed && sent < size
          ? `${megabytes(speed)}/s, ${timeLeft()}`
          : "Uploading");
  const pause = element<HTMLButtonElement>("transfer-pause")!;
  pause.hidden = !!done || busy;
  pause.textContent = upload
    ? "Pause"
    : finishing
      ? "Try again"
      : file
        ? "Resume"
        : "Choose the file again";
  const cancel = element<HTMLButtonElement>("transfer-cancel")!;
  cancel.disabled = busy;
  cancel.textContent = done ? "Dismiss" : "Cancel";
  const open = element<HTMLAnchorElement>("transfer-open")!;
  open.hidden = !done;
  if (done) open.href = done;
}

function fail(problem: string) {
  const box = element("upload-error");
  if (box) box.textContent = problem;
  if (box) box.hidden = !problem;
}

function clear() {
  file = upload = undefined;
  transfer = null;
  sent = speed = 0;
  busy = false;
  note = "";
  save();
  render();
}

/** Everything arrived: hand the file to the signer and go on with its settings. */
async function finish() {
  if (!transfer?.path || busy) return;
  busy = true;
  file = upload = undefined;
  transfer.finishing = true;
  sent = transfer.size;
  note = "Opening the app";
  save();
  render();
  const from = location.pathname;
  try {
    const { url } = await post<{ url: string }>(transfer.path + "/finish");
    transfer.done = url;
    note = "";
    save();
    // Someone who went elsewhere meanwhile stays there and gets a button instead.
    if (
      location.pathname === from &&
      !document.querySelector("form#options, form#settings")
    )
      visit(url);
  } catch (error) {
    note = text(error);
  } finally {
    busy = false;
    render();
  }
}

function start(chosen: File) {
  if (upload || busy) return;
  fail("");
  if (!chosen.name.toLowerCase().endsWith(".ipa") || chosen.size < 2)
    return fail("Choose an .ipa file.");
  if (transfer?.done || (transfer && !transfer.path)) clear();
  if (
    transfer &&
    (chosen.name !== transfer.name ||
      chosen.size !== transfer.size ||
      chosen.lastModified !== transfer.modified)
  ) {
    note = `Choose ${transfer.name} again, or cancel first.`;
    return render();
  }
  transfer ??= {
    name: chosen.name,
    size: chosen.size,
    modified: chosen.lastModified,
  };
  file = chosen;
  note = "";
  speed = 0;
  let measured = performance.now();
  let before: number | undefined;
  const current = new Upload(chosen, {
    endpoint: transfer.path
      ? null
      : "/api/uploads?filename=" + encodeURIComponent(chosen.name),
    uploadUrl: transfer.path,
    headers: OWN_PAGE,
    storeFingerprintForResuming: false,
    chunkSize: CHUNK,
    retryDelays: [0, 1000, 2000, 4000, 8000, 15000],
    onUploadUrlAvailable() {
      if (current !== upload || !transfer) return;
      // From now on retry this upload. The client would otherwise start a new one when a proxy
      // answers with a temporary error.
      current.options.endpoint = null;
      transfer.path = new URL(current.url!, location.origin).pathname;
      save();
    },
    onProgress(bytes) {
      if (current !== upload) return;
      note = "";
      sent = bytes;
      before ??= bytes;
      const now = performance.now();
      const seconds = (now - measured) / 1000;
      if (seconds >= 0.25) {
        const sample = Math.max(0, bytes - before) / seconds;
        speed = speed ? speed * 0.7 + sample * 0.3 : sample;
        before = bytes;
        measured = now;
        render();
      }
    },
    onShouldRetry(error) {
      const status = error.originalResponse?.getStatus() || 0;
      const final =
        status >= 400 && status < 500 && ![408, 409, 423].includes(status);
      if (current !== upload || final) return false;
      note = "Connecting again";
      render();
      return true;
    },
    onError(error) {
      if (current !== upload) return;
      upload = undefined;
      const response = error instanceof DetailedError && error.originalResponse;
      note = "The connection was lost.";
      if (response) {
        if ([404, 410].includes(response.getStatus()))
          note = "This upload has expired. Cancel and start again.";
        try {
          note = JSON.parse(response.getBody()).detail || note;
        } catch {
          // Not every answer has a body.
        }
      }
      // Refused before it began: there is nothing to resume.
      if (transfer && !transfer.path) {
        const problem = note;
        clear();
        return fail(problem);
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

async function stop(cancel: boolean) {
  if (!transfer || busy) return;
  busy = true;
  const current = upload;
  upload = undefined;
  note = "";
  render();
  try {
    await current?.abort();
    if (cancel) {
      if (transfer.path && !transfer.done) await remove(transfer.path);
      return clear();
    }
  } catch {
    note = "That did not work. Try again.";
  } finally {
    busy = false;
    render();
  }
}

/** The server may still be closing the interrupted request, so ask a few times. */
async function remove(path: string) {
  for (const wait of [0, 150, 500, 1000]) {
    await new Promise((resolve) => setTimeout(resolve, wait));
    const response = await fetch(path, { method: "DELETE", headers: TUS });
    if (response.ok || [404, 410].includes(response.status)) return;
    if (response.status !== 423) break;
  }
  throw new Error();
}

/** After a reload: ask how much arrived. */
async function recover() {
  const saved = transfer;
  if (!saved?.path || !element("transfer")) return;
  if (saved.finishing) return finish();
  try {
    const response = await fetch(saved.path, { method: "HEAD", headers: TUS });
    if (saved !== transfer || upload) return;
    if ([404, 410].includes(response.status)) return clear();
    if (response.ok) sent = Number(response.headers.get("Upload-Offset"));
    if (sent === saved.size) return finish();
  } catch {
    // Resuming asks again.
  }
  render();
}

export function bindUpload() {
  if (transfer?.done === location.pathname) clear();
  render();
  const input = element<HTMLInputElement>("file");
  if (!input) return;
  input.onchange = () => {
    if (input.files?.length) start(input.files[0]);
    input.value = "";
  };
  element("choose")!.onclick = () => input.click();
  element("transfer-pause")!.onclick = () => {
    if (upload) void stop(false);
    else if (transfer?.finishing) void finish();
    else if (file) start(file);
    else input.click();
  };
  element("transfer-cancel")!.onclick = () => void stop(true);
}

// A file can be dropped anywhere on the page.
let inside = 0;
const holdsFile = (event: DragEvent) =>
  !!event.dataTransfer?.types.includes("Files") && !!element("file");
const mark = () => document.body.classList.toggle("dropping", inside > 0);

addEventListener("dragenter", (event) => {
  if (holdsFile(event)) inside++;
  mark();
});
addEventListener("dragleave", (event) => {
  if (holdsFile(event)) inside--;
  mark();
});
addEventListener("dragover", (event) => {
  if (holdsFile(event)) event.preventDefault();
});
addEventListener("drop", (event) => {
  inside = 0;
  mark();
  // Tweaks can be dropped on their own field.
  if (
    !holdsFile(event) ||
    (event.target as Element).matches?.("input[type=file]")
  )
    return;
  event.preventDefault();
  if (event.dataTransfer!.files.length) start(event.dataTransfer!.files[0]);
});
addEventListener("beforeunload", (event) => {
  if (upload) event.preventDefault();
});

void recover();
