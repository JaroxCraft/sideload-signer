// The setup on the start page. Each step is a small form of its own.
import { message, post } from "./api";
import { stay, updateFrame, visit } from "./navigate";

/** The last update of the steps. The next one waits for it, so an older page never replaces a newer one. */
let updating = Promise.resolve();

/** Send a step, then bring the others up to date: the page knows what is next. */
export async function submitStep(form: HTMLFormElement, ready: (part: ParentNode) => void) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  const name = button.textContent;
  const values = new FormData(form);
  // An address is only saved from the page it opens. That proves it works, and nobody is locked out: with
  // an HTTPS address the login no longer works over HTTP.
  const address = form.querySelector<HTMLInputElement>("[data-address]")?.value;
  if (address && !isThisPage(address)) {
    const { host, pathname } = new URL(address);
    return location.assign("https://" + host + pathname); // never another kind of address, like javascript:
  }
  button.disabled = true;
  button.textContent = button.dataset.busyText!;
  problem.textContent = "";
  const isHere = stay();
  try {
    await post(form.getAttribute("action")!, "json" in form.dataset ? Object.fromEntries(values) : values);
    const update = updating.then(() => updateSteps(form, ready, isHere));
    updating = update.catch(() => {});
    await update;
  } catch (error) {
    problem.textContent = message(error);
  } finally {
    // Also after success: going back shows the same form again.
    button.disabled = false;
    button.textContent = name;
  }
}

/** Exchange every step, except others that someone fills in or that are still being sent. */
async function updateSteps(sent: HTMLFormElement, ready: (part: ParentNode) => void, isHere: () => boolean) {
  if (!isHere()) return;
  const sentStep = sent.closest("li")!;
  const response = await fetch("/");
  const page = new DOMParser().parseFromString(await response.text(), "text/html");
  if (!isHere()) return;
  const fresh = page.querySelectorAll(".guide > li");
  // Everything is done, or the login has expired.
  if (!fresh.length) {
    if (!isFillingIn(sentStep)) return visit("/", "replace");
    // The page follows once nobody is typing anymore, see `renew`.
    const done = document.createElement("p");
    done.className = "good";
    done.dataset.outdated = "";
    done.textContent = "Done";
    sentStep.className = "done";
    return sentStep.replaceChildren(sentStep.querySelector("h2")!, done);
  }
  updateFrame(page);
  ready(document.querySelector(".side")!);
  document.querySelectorAll(".guide > li").forEach((step, index) => {
    const forms = [...step.querySelectorAll<HTMLFormElement>("form.step")];
    const inUse = forms.some((form) => isChanged(form) || form.querySelector("button.primary:disabled"));
    if (inUse && step !== sentStep) return;
    const next = fresh[index];
    step.replaceWith(next);
    ready(next);
    if (next.querySelector("[data-address], [data-saved-address]")) checkAddress();
  });
}

const isChanged = (form: HTMLFormElement) =>
  [...form.querySelectorAll("input")].some((input) =>
    input.type === "checkbox" ? input.checked !== input.defaultChecked : input.value !== input.defaultValue,
  );

/** Whether a step has entries that were not sent yet, apart from the one that was just sent. */
export const isFillingIn = (sentStep?: Element) =>
  [...document.querySelectorAll<HTMLFormElement>("form.step")].some(
    (form) => !sentStep?.contains(form) && isChanged(form),
  );

/** The address of this page as it is saved: with its path, which a proxy may need. */
const thisPage = () => withoutSlash(location.origin + location.pathname);
const withoutSlash = (address: string) => address.replace(/\/+$/, "");

function isThisPage(address: string) {
  if (!URL.canParse(address)) return false;
  const { origin, pathname } = new URL(address);
  return withoutSlash(origin + pathname) === thisPage();
}

/** A field for a file names the one that was chosen. */
export function showChosen(input: HTMLInputElement) {
  const label = input.parentElement!.querySelector<HTMLElement>("[data-empty]");
  if (!label) return; // attached files get a list of their own
  const chosen = input.files?.[0];
  label.textContent = chosen?.name ?? label.dataset.empty!;
  input.parentElement!.classList.toggle("chosen", !!chosen);
}

/** Apple names the file AuthKey_<Key ID>.p8. */
export function readKeyId(input: HTMLInputElement) {
  const id = /^AuthKey_(\w+)\.p8$/.exec(input.files?.[0]?.name ?? "")?.[1];
  const field = input.form?.querySelector<HTMLInputElement>("[name=ASC_KEY_ID]");
  if (!id || !field || field.disabled) return;
  field.value = id;
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

/** Warn if iPhones use another address than this page, and suggest this one if it is HTTPS. */
export function checkAddress() {
  const saved = document.querySelector<HTMLElement>("[data-saved-address]");
  const field = document.querySelector<HTMLInputElement>("[data-address]");
  const differs = !!saved && !isThisPage(saved.dataset.savedAddress!);
  if (differs) {
    saved.className = "soon";
    saved.closest("li")!.className = ""; // no longer done
    saved.textContent = `iPhones download apps from ${saved.dataset.savedAddress}, but you opened this page at ${thisPage()}.`;
  }
  if (!field) return;
  if (differs) field.closest("details")!.open = true;
  // As the default value, because nobody typed it.
  if (location.protocol === "https:" && (differs || !field.value)) field.value = field.defaultValue = thisPage();
  nameAddressButton(field);
}

/** Another address than the one of this page is opened first, see `submitStep`. */
export function nameAddressButton(field: HTMLInputElement) {
  const name = isThisPage(field.value) ? "Use this address" : "Open this address";
  field.form!.querySelector("button.primary")!.textContent = name;
}

/** Warn where others on the network can read along. Browsers trust HTTPS and this computer. */
export function warnIfInsecure() {
  for (const note of document.querySelectorAll<HTMLElement>("[data-insecure]")) note.hidden = isSecureContext;
}
