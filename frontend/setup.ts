// The setup on the start page. Each step is a small form of its own.
import { message, post } from "./api";
import { stay, visit } from "./navigate";

/** Send a step, then show the page again: it knows what is next. */
export async function submitStep(form: HTMLFormElement) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  const name = button.textContent;
  const values = new FormData(form);
  // An address is only saved from the page it opens. That proves it works, and nobody is locked out: with
  // an HTTPS address the login no longer works over HTTP.
  const address = form.querySelector<HTMLInputElement>("[data-address]")?.value;
  if (address && new URL(address).origin !== location.origin) {
    const { host, pathname } = new URL(address);
    return location.assign("https://" + host + pathname); // never another kind of address, like javascript:
  }
  button.disabled = true;
  button.textContent = button.dataset.busyText!;
  problem.textContent = "";
  const isHere = stay();
  try {
    await post(form.getAttribute("action")!, "json" in form.dataset ? Object.fromEntries(values) : values);
    if (isHere()) await visit("/", "replace");
  } catch (error) {
    problem.textContent = message(error);
  } finally {
    // Also after success: going back shows the same form again.
    button.disabled = false;
    button.textContent = name;
  }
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
  const differs = !!saved && new URL(saved.dataset.savedAddress!).origin !== location.origin;
  if (differs) {
    saved.className = "soon";
    saved.closest("li")!.className = ""; // no longer done
    saved.textContent = `iPhones download apps from ${saved.dataset.savedAddress}, but you opened this page at ${location.origin}.`;
  }
  if (!field) return;
  if (differs) field.closest("details")!.open = true;
  // With its path, which a proxy may need.
  const here = (location.origin + location.pathname).replace(/\/+$/, "");
  if (location.protocol === "https:" && (differs || !field.value)) field.value = here;
  nameAddressButton(field);
}

/** Another address than the one of this page is opened first, see `submitStep`. */
export function nameAddressButton(field: HTMLInputElement) {
  const isHere = URL.canParse(field.value) && new URL(field.value).origin === location.origin;
  field.form!.querySelector("button.primary")!.textContent = isHere ? "Use this address" : "Open this address";
}

/** Warn where others on the network can read along. Browsers trust HTTPS and this computer. */
export function warnIfInsecure() {
  for (const note of document.querySelectorAll<HTMLElement>("[data-insecure]")) note.hidden = isSecureContext;
}
