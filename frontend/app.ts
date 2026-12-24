// What every page needs. Buttons say in their attributes what they do:
//   data-post / data-delete  call this address
//   data-confirm             ask first (with data-explain, data-yes, data-no)
//   data-go                  then open this page, unless the answer names one
//   data-copy                copy the text of the element with this id
//   data-token               make a new API token and show it
//   data-choose              choose an IPA to upload (see upload.ts)
import { message, send } from "./api";
import { ask, showToken, tell } from "./dialog";
import { followJob } from "./job";
import { morphInside } from "./morph";
import { isOn, stay, visit } from "./navigate";
import { attach, backToStandard, submitOptions, updateOverview } from "./review";
import { discard, removeCredential, saveSettings, updateSaveBar, useStandard } from "./settings";
import {
  checkAddress,
  isFillingIn,
  nameAddressButton,
  readKeyId,
  showChosen,
  submitStep,
  warnIfInsecure,
} from "./setup";
import { bindUpload } from "./upload";

const BUSY_REFRESH = 2000;

/** Switch on controls that need this script, and complete what the server could not know. */
function ready(part: ParentNode) {
  for (const control of part.querySelectorAll<HTMLButtonElement | HTMLInputElement>("[data-ready]"))
    control.disabled = false;
  // iOS does not know .ipa or .p8 and would offer photos. Naming a type it knows opens Files.
  if (document.documentElement.classList.contains("on-ios"))
    for (const input of part.querySelectorAll<HTMLInputElement>("[data-ios-accept]")) {
      input.accept += "," + input.dataset.iosAccept;
      delete input.dataset.iosAccept;
    }
  for (const box of part.querySelectorAll<HTMLElement>("[data-load]")) void load(box);
  bindUpload();
  updateOverview();
  tick();
}

/** Fetch a part of the page that takes the server a while. */
async function load(box: HTMLElement) {
  try {
    const html = await send<string>("GET", box.dataset.load!);
    if (!box.isConnected) return;
    if (box.matches("a")) return void (box.outerHTML = html);
    box.innerHTML = html;
    if (box.querySelector("[data-outdated]")) renew();
    else ready(box);
  } catch (error) {
    if (box.isConnected) box.textContent = message(error);
  }
}

/** Show the setup again once a part of it says that the page is outdated, but not while someone fills it in. */
function renew() {
  const mark = document.querySelector<HTMLElement>("[data-outdated]");
  if (!mark || !isOn("/") || isFillingIn()) return;
  delete mark.dataset.outdated; // once is enough
  void visit("/", "replace");
}
setInterval(renew, 1000);

/** Times that count up. */
function tick() {
  for (const node of document.querySelectorAll<HTMLElement>("[data-since]")) {
    const seconds = Math.max(0, Date.now() / 1000 - Number(node.dataset.since));
    node.textContent =
      seconds < 60 ? `${Math.floor(seconds)} s` : `${Math.floor(seconds / 60)} min ${Math.floor(seconds % 60)} s`;
  }
}
setInterval(tick, 1000);

/** Answers can overtake each other. Only one that was asked for later than what is shown counts. */
let asked = 0;
let answered = 0;

/** Keep the unfinished apps in the sidebar current. */
async function refreshRunning() {
  const list = document.getElementById("running");
  if (!list || document.hidden) return;
  const turn = ++asked;
  try {
    const html = await send<string>("GET", list.dataset.refresh!);
    if (!list.isConnected || turn <= answered) return;
    answered = turn;
    const before = list.querySelectorAll("li").length;
    morphInside(list, html);
    // One is finished: the start page has news. They can wait for someone who is typing.
    if (list.querySelectorAll("li").length < before && isOn("/")) {
      document.querySelector<HTMLElement>(".page")!.dataset.outdated = "";
      renew();
    }
  } catch {
    // The next round tries again.
  }
}
setInterval(() => {
  if (document.querySelector("[data-busy]")) void refreshRunning();
}, BUSY_REFRESH);
document.addEventListener("jobs-changed", () => void refreshRunning());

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
  const { confirm, explain, yes, no, go, post, delete: remove } = button.dataset;
  if (confirm && !(await ask(confirm, explain, yes, no))) return;
  button.disabled = true;
  const isHere = stay();
  try {
    if ("token" in button.dataset) {
      const { token } = await send<{ token: string }>("POST", "/api/token");
      await showToken(token);
      if (isHere()) await visit(location.pathname, "replace");
      return;
    }
    const answer = await send<{ url?: string }>(remove ? "DELETE" : "POST", remove ?? post!);
    const target = answer.url ?? go;
    if (target && isHere()) await visit(target, target === location.pathname ? "replace" : "push");
  } catch (error) {
    void tell("That didn't work", message(error));
  } finally {
    // Also after success: going back shows the same button again.
    button.disabled = false;
  }
}

document.addEventListener("click", (event) => {
  const button = (event.target as Element).closest<HTMLButtonElement>(
    "[data-copy], [data-post], [data-delete], [data-token]",
  );
  if (button) return void (button.dataset.copy ? copy(button) : act(button));
  const other = (event.target as Element).closest<HTMLElement>("[data-reset], [data-remove], #discard, #standard");
  if (other?.id === "discard") discard();
  else if (other?.id === "standard") backToStandard();
  else if (other?.dataset.reset) useStandard(other);
  else if (other) void removeCredential(other);
});
document.addEventListener("submit", (event) => {
  const form = event.target as HTMLFormElement;
  const known = form.matches("#options, #settings, .step");
  if (!known) return; // login, logout and dialogs
  event.preventDefault();
  if (form.id === "options") void submitOptions(form);
  else if (form.id === "settings") void saveSettings(form);
  else void submitStep(form, ready);
});
document.addEventListener("change", (event) => {
  const input = event.target as HTMLInputElement;
  if (input.matches("[data-attach]")) void attach(input);
  if (input.type === "file") showChosen(input);
  if (input.name === "ASC_KEY_FILE") readKeyId(input);
  if (input.id === "log-debug") document.getElementById("log")!.classList.toggle("all", input.checked);
});
// The fields are only empty after this event.
document.addEventListener("reset", (event) =>
  setTimeout(() => {
    const form = event.target as HTMLFormElement;
    for (const input of form.querySelectorAll<HTMLInputElement>("input[type=file]")) showChosen(input);
  }),
);
document.addEventListener("input", (event) => {
  const input = event.target as HTMLInputElement;
  const form = input.form;
  if ("address" in input.dataset) nameAddressButton(input);
  if (form?.id === "settings") updateSaveBar();
  if (form?.id !== "options") return;
  form.classList.add("changed");
  updateOverview();
});

function pageReady() {
  answered = asked; // the page brought its own list
  ready(document);
  updateSaveBar();
  checkAddress();
  warnIfInsecure();
  void followJob(ready);
}
document.addEventListener("page-ready", pageReady);
pageReady();
