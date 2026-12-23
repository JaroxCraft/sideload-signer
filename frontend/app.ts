// What every page needs. Buttons say in their attributes what they do:
//   data-post / data-delete  call this address
//   data-confirm             ask first (with data-explain, data-yes, data-no)
//   data-go                  then open this page, unless the answer names one
//   data-copy                copy the text of the element with this id
import * as Turbo from "@hotwired/turbo";
import { message, send } from "./api";
import { ask, tell } from "./dialog";
import { attach, followJob, saveSettings, submitOptions } from "./job";
import { bindUpload } from "./upload";

Turbo.config.forms.mode = "off"; // forms are handled below; login and logout are plain
const BUSY_REFRESH = 2000;

/** Switch on controls that need this script, and complete what the server could not know. */
function ready(part: ParentNode) {
  for (const control of part.querySelectorAll<
    HTMLButtonElement | HTMLInputElement
  >("[data-ready]"))
    control.disabled = false;
  // iOS does not know .ipa or .p8 and would offer photos. Naming a type it knows opens Files.
  if (document.documentElement.classList.contains("on-ios"))
    for (const input of part.querySelectorAll<HTMLInputElement>(
      "[data-ios-accept]",
    )) {
      input.accept += "," + input.dataset.iosAccept;
      delete input.dataset.iosAccept;
    }
  for (const box of part.querySelectorAll<HTMLElement>("[data-load]"))
    void load(box);
  tick();
}

/** Fetch a part of the page that takes the server a while. */
async function load(box: HTMLElement) {
  try {
    const html = await send<string>("GET", box.dataset.load!);
    if (!box.isConnected) return;
    if (box.matches("a")) box.outerHTML = html;
    else box.innerHTML = html;
  } catch (error) {
    if (box.isConnected) box.textContent = message(error);
  }
}

/** Times that count up. */
function tick() {
  for (const node of document.querySelectorAll<HTMLElement>("[data-since]")) {
    const seconds = Math.max(0, Date.now() / 1000 - Number(node.dataset.since));
    node.textContent =
      seconds < 60
        ? `${Math.floor(seconds)} s`
        : `${Math.floor(seconds / 60)} min ${Math.floor(seconds % 60)} s`;
  }
}
setInterval(tick, 1000);

/** Keep the list current while something is being signed. */
async function refreshList() {
  const list = document.getElementById("list");
  if (!list || document.hidden) return;
  try {
    const at = encodeURIComponent(location.pathname);
    const html = await send<string>("GET", `${list.dataset.refresh}?at=${at}`);
    if (list.isConnected && list.innerHTML !== html) list.innerHTML = html;
  } catch {
    // The next round tries again.
  }
}
setInterval(() => {
  if (document.querySelector("[data-busy]")) void refreshList();
}, BUSY_REFRESH);
document.addEventListener("list-changed", () => void refreshList());

async function copy(button: HTMLElement) {
  const source = document.getElementById(button.dataset.copy!)!;
  let copied = true;
  try {
    await navigator.clipboard.writeText(source.textContent!.trim());
  } catch {
    // Needs HTTPS or localhost. Otherwise the text is selected, ready to be copied by hand.
    getSelection()?.selectAllChildren(source);
    copied = false;
  }
  button.textContent = copied ? "Copied" : "Selected";
  setTimeout(() => (button.textContent = "Copy"), 2000);
}

async function act(button: HTMLButtonElement) {
  const { confirm, explain, yes, no, go } = button.dataset;
  if (confirm && !(await ask(confirm, explain, yes, no))) return;
  button.disabled = true;
  try {
    const answer = button.dataset.delete
      ? await send<{ url?: string }>("DELETE", button.dataset.delete)
      : await send<{ url?: string }>("POST", button.dataset.post!);
    const target = answer.url ?? go;
    if (target) Turbo.visit(target);
  } catch (error) {
    button.disabled = false;
    void tell("That didn't work", message(error));
  }
}

document.addEventListener("click", (event) => {
  const button = (event.target as Element).closest<HTMLButtonElement>(
    "[data-copy], [data-post], [data-delete]",
  );
  if (button) void (button.dataset.copy ? copy(button) : act(button));
});
document.addEventListener("submit", (event) => {
  const form = event.target as HTMLFormElement;
  if (form.id !== "options" && form.id !== "settings") return;
  event.preventDefault();
  if (form.id === "options") void submitOptions(form);
  else
    void saveSettings(form, () =>
      ask(
        "Remove the credentials?",
        "Nothing can be signed without them.",
        "Remove",
      ),
    );
});
document.addEventListener("change", (event) => {
  const input = event.target as HTMLInputElement;
  if (input.matches("[data-attach]")) void attach(input);
  if (input.id === "log-debug")
    document.getElementById("log")!.classList.toggle("all", input.checked);
});

// The list keeps its place while the page beside it changes.
let position = 0;
document.addEventListener("turbo:before-render", () => {
  position = document.getElementById("list")?.scrollTop ?? position;
});
document.addEventListener("turbo:render", () => {
  document.getElementById("list")?.scrollTo(0, position);
});
document.addEventListener("turbo:load", () => {
  ready(document);
  bindUpload();
  void followJob(ready);
});
