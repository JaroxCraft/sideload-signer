// Uploading an IPA in pieces (tus 1.0). The transfer belongs to the tab: pages change around it. After
// a reload it goes on once the same file is chosen.
import { OWN_PAGE, message, post } from "./api";
import { stay, visit } from "./navigate";
import { isFillingIn } from "./setup";

const KEY = "ipa-upload";
const TUS = { ...OWN_PAGE, "Tus-Resumable": "1.0.0" };
/** Small enough for the request limits of common proxies. */
const PIECE = 8 * 1024 * 1024;
/** Seconds to wait before each further try. */
const PAUSES = [1, 2, 4, 8, 15];

interface Transfer {
  name: string;
  size: number;
  modified: number;
  /** Address of the upload, once the server knows it. */
  path?: string;
  /** Everything arrived; only the hand-over is missing. */
  complete?: boolean;
  /** The page to go on with. */
  next?: string;
}

/** An answer that trying again will not change. */
class Refused extends Error {}

let transfer: Transfer | null = restore();
let file: File | undefined;
/** Stops the running request. Only there while something is being sent. */
let running: AbortController | undefined;
let sent = 0;
let speed = 0;
let note = "";

function restore(): Transfer | null {
  try {
    const saved = JSON.parse(sessionStorage.getItem(KEY) || "null");
    return /^\/api\/uploads\/[\w-]+$/.test(saved?.path) ? saved : null;
  } catch {
    return null; // without storage, uploads still work until the page is reloaded
  }
}

function save() {
  try {
    if (transfer?.path && !transfer.next) sessionStorage.setItem(KEY, JSON.stringify(transfer));
    else sessionStorage.removeItem(KEY);
  } catch {
    // See restore().
  }
}

// Talking to the server

/** One request. Only XMLHttpRequest reports how much of a body was sent. */
function request(method: string, url: string, headers = {}, body?: Blob) {
  const { signal } = running!;
  return new Promise<XMLHttpRequest>((resolve, reject) => {
    const call = new XMLHttpRequest();
    const start = sent;
    call.open(method, url);
    for (const [name, value] of Object.entries({ ...TUS, ...headers })) call.setRequestHeader(name, String(value));
    call.upload.onprogress = (event) => progress(start + event.loaded);
    call.onerror = () => reject(new Error("The connection was lost."));
    call.onabort = () => reject(signal.reason);
    call.onload = () => {
      if (call.status < 300) return resolve(call);
      const temporary = call.status >= 500 || [408, 409, 423].includes(call.status);
      reject(new (temporary ? Error : Refused)(reason(call)));
    };
    signal.addEventListener("abort", () => call.abort(), { once: true });
    call.send(body);
  });
}

function reason(call: XMLHttpRequest) {
  if ([404, 410].includes(call.status)) return "This upload has expired. Cancel and start again.";
  try {
    return JSON.parse(call.responseText).detail as string;
  } catch {
    return `The server said: ${call.status}`;
  }
}

async function openUpload({ name, size }: Transfer) {
  const url = "/api/uploads?filename=" + encodeURIComponent(name);
  const answer = await request("POST", url, { "Upload-Length": size });
  return new URL(answer.getResponseHeader("Location")!, location.origin).pathname;
}

const offset = (answer: XMLHttpRequest) => Number(answer.getResponseHeader("Upload-Offset"));

/** Send what is missing. After a problem, ask how much arrived and go on from there. */
async function sendFile(current: Transfer, source: File) {
  for (let failures = 0; ;) {
    try {
      if (current.path) sent = offset(await request("HEAD", current.path));
      else current.path = await openUpload(current);
      save();
      while (sent < current.size) {
        const headers = { "Upload-Offset": sent, "Content-Type": "application/offset+octet-stream" };
        sent = offset(await request("PATCH", current.path, headers, source.slice(sent, sent + PIECE)));
        failures = 0;
      }
      return;
    } catch (error) {
      if (running?.signal.aborted || error instanceof Refused || failures === PAUSES.length) throw error;
      note = "Connecting again";
      render();
      await new Promise((resolve) => setTimeout(resolve, PAUSES[failures++] * 1000));
      running?.signal.throwIfAborted();
    }
  }
}

/** Everything arrived: hand the file to the signer and go on with its settings. */
async function handOver(current: Transfer) {
  current.complete = true;
  sent = current.size;
  note = "Opening the app";
  save();
  render();
  const isHere = stay();
  const { job, url, created } = await post<{ job: string; url: string; created: boolean }>(current.path + "/finish");
  if (transfer !== current) {
    // Cancelled too late to stop it. A job that another program made from this upload stays.
    if (created) await post(`/api/jobs/${job}/cancel`);
    return;
  }
  current.next = url;
  note = "";
  save();
  // Someone who is filling in a form stays there and gets a button instead.
  const free = !document.querySelector("form#options, form.changed") && !isFillingIn();
  if (isHere() && free) void visit(current.next, "push");
}

/** Bring the transfer to its end from wherever it stands. */
async function run() {
  if (!transfer || running) return;
  const current = transfer;
  running = new AbortController();
  note = "";
  speed = 0;
  render();
  try {
    if (!current.complete) await sendFile(current, file!);
    await handOver(current);
  } catch (error) {
    if (transfer !== current) return; // cancelled
    note = running.signal.aborted ? "" : message(error);
    if (!current.path) {
      clear(); // refused before it began, so there is nothing to resume
      fail(message(error));
    }
  } finally {
    running = undefined;
    render();
  }
}

// What the buttons do

function choose(chosen: File) {
  fail("");
  if (running) return fail("One upload at a time. Wait for this one or cancel it.");
  if (!chosen.name.toLowerCase().endsWith(".ipa") || chosen.size < 2) return fail("Choose an .ipa file.");
  if (transfer?.next) clear();
  const { name, size, lastModified: modified } = chosen;
  const same = transfer?.name === name && transfer.size === size && transfer.modified === modified;
  if (transfer && !same) return fail(`Choose ${transfer.name} again, or cancel first.`);
  transfer ??= { name, size, modified };
  file = chosen;
  void run();
}

async function cancel() {
  const path = transfer?.next ? undefined : transfer?.path;
  clear();
  running?.abort();
  // The server may still be closing the interrupted request. What is left expires on its own.
  for (const wait of path ? [100, 500, 1500] : []) {
    await new Promise((resolve) => setTimeout(resolve, wait));
    const answer = await fetch(path!, { method: "DELETE", headers: TUS }).catch(() => null);
    if (answer && answer.status !== 423) return;
  }
}

function clear() {
  transfer = null;
  file = undefined;
  sent = 0;
  note = "";
  save();
  render();
}

// Showing it

const element = <T extends HTMLElement>(id: string) => document.getElementById(id) as T | null;

let measured = { at: 0, bytes: 0 };

function progress(bytes: number) {
  sent = bytes;
  note = "";
  const now = performance.now();
  const seconds = (now - measured.at) / 1000;
  if (seconds < 0.25) return;
  const current = Math.max(0, bytes - measured.bytes) / seconds;
  if (seconds < 5) speed = speed ? speed * 0.7 + current * 0.3 : current;
  measured = { at: now, bytes };
  render();
}

function megabytes(bytes: number) {
  return bytes < 1e9 ? (bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0) + " MB" : (bytes / 1e9).toFixed(1) + " GB";
}

function state({ size, next }: Transfer) {
  if (note) return note;
  if (next) return "Uploaded";
  if (!running) return "Paused";
  if (!speed || sent >= size) return "Uploading";
  const seconds = Math.max(1, Math.round((size - sent) / speed));
  const left = seconds < 60 ? `${seconds} s` : `${Math.round(seconds / 60)} min`;
  return `${megabytes(speed)}/s, ${left} left`;
}

function render() {
  const box = element("transfer");
  if (!box) return;
  box.hidden = !transfer;
  if (!transfer) return;
  const { size, next, complete, name } = transfer;
  element("transfer-name")!.textContent = name;
  element<HTMLProgressElement>("transfer-bar")!.value = sent / size;
  element("transfer-size")!.textContent = `${megabytes(sent)} of ${megabytes(size)}`;
  element("transfer-note")!.textContent = state(transfer);
  const pause = element("transfer-pause")!;
  pause.hidden = !!next || (!!running && !!complete);
  pause.textContent = running ? "Pause" : complete ? "Try again" : file ? "Resume" : "Choose the file again";
  element("transfer-cancel")!.textContent = next ? "Dismiss" : "Cancel";
  const open = element<HTMLAnchorElement>("transfer-open")!;
  open.hidden = !next;
  if (next) open.href = next;
}

function fail(problem: string) {
  const box = element("upload-error");
  if (box) box.textContent = problem;
  if (box) box.hidden = !problem;
}

export function bindUpload() {
  if (transfer?.next === location.pathname) clear();
  render();
  const input = element<HTMLInputElement>("file");
  if (!input) return;
  input.onchange = () => {
    if (input.files?.length) choose(input.files[0]);
    input.value = "";
  };
  for (const button of document.querySelectorAll<HTMLElement>("[data-choose]"))
    button.onclick = () => {
      if (running) fail("One upload at a time. Wait for this one or cancel it.");
      else input.click();
    };
  element("transfer-pause")!.onclick = () => {
    if (running) running.abort();
    else if (file || transfer?.complete) void run();
    else input.click();
  };
  element("transfer-cancel")!.onclick = () => void cancel();
}

// A file can be dropped anywhere on the page. Its ending says where it belongs: an IPA is uploaded,
// anything else goes into the field that asks for it. Browsers tell the name only once it is dropped, so
// until then all fields light up. A page without any shows the big sign for IPAs.
const fields = () => [...document.querySelectorAll<HTMLInputElement>(".page input[type=file]:not(:disabled)")];

function accepts(field: HTMLInputElement, dropped: File) {
  const name = dropped.name.toLowerCase();
  return field.accept.split(",").some((ending) => ending.startsWith(".") && name.endsWith(ending));
}

/** Put files into a field as if they were chosen there. */
function fill(field: HTMLInputElement, files: File[]) {
  const list = new DataTransfer();
  for (const dropped of files) list.items.add(dropped);
  field.files = list.files;
  // It may be folded away, like the one for replacing a certificate.
  const folded = field.closest("details");
  if (folded) folded.open = true;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  field.dispatchEvent(new Event("change", { bubbles: true }));
}

function receive(target: Element, files: File[]) {
  fail("");
  const ipa = files.find((dropped) => dropped.name.toLowerCase().endsWith(".ipa"));
  if (ipa) return choose(ipa);
  // The field it was dropped on comes first.
  const known = fields().sort((a, b) => Number(b === target) - Number(a === target));
  let rest = files;
  for (const field of known) {
    const matching = rest.filter((dropped) => accepts(field, dropped));
    const fitting = field.multiple ? matching : matching.slice(0, 1);
    if (!fitting.length) continue;
    fill(field, fitting);
    rest = rest.filter((dropped) => !fitting.includes(dropped));
  }
  if (!rest.length) return;
  const [left] = rest;
  if (!known.length) fail("Choose an .ipa file.");
  else if (known.some((field) => accepts(field, left)))
    fail(`There is no room for ${left.name}. Drop one file of its kind.`);
  else fail(`Nothing on this page takes ${left.name}.`);
}

let inside = 0;
function dragged(event: DragEvent, change: number) {
  if (!event.dataTransfer?.types.includes("Files") || !element("file")) return false;
  inside = change ? inside + change : 0;
  const { classList } = document.body;
  const own = fields().length > 0;
  classList.toggle("dropping", inside > 0 && !own);
  classList.toggle("dropping-into-fields", inside > 0 && own);
  return true;
}
addEventListener("dragenter", (event) => void dragged(event, 1));
addEventListener("dragleave", (event) => void dragged(event, -1));
addEventListener("dragover", (event) => {
  if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
});
addEventListener("drop", (event) => {
  if (!dragged(event, 0)) return;
  event.preventDefault();
  receive(event.target as Element, [...event.dataTransfer!.files]);
});
addEventListener("beforeunload", (event) => {
  if (running) event.preventDefault();
});

if (transfer?.complete) void run();
else if (transfer?.path)
  void fetch(transfer.path, { method: "HEAD", headers: TUS }).then((answer) => {
    if (running || !transfer) return; // resumed or cancelled in the meantime
    if ([404, 410].includes(answer.status)) clear();
    else sent = Number(answer.headers.get("Upload-Offset"));
    render();
  });
