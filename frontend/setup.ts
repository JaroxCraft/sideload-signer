// The setup on the start page. Each step is a small form of its own.
import { message, post } from "./api";
import { visit } from "./navigate";

/** Send a step, then show the page again: it knows what is next. */
export async function submitStep(form: HTMLFormElement) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  const name = button.textContent;
  const values = new FormData(form);
  // An address is only saved from the page it opens. That proves it works, and nobody is locked out: with
  // an HTTPS address the login no longer works over HTTP.
  const address = form.querySelector<HTMLInputElement>("[data-address]")?.value;
  if (address && new URL(address).origin !== location.origin)
    return location.assign("https://" + new URL(address).host);
  button.disabled = true;
  button.textContent = button.dataset.busyText!;
  problem.textContent = "";
  try {
    await post(form.getAttribute("action")!, "json" in form.dataset ? Object.fromEntries(values) : values);
    await visit("/", "replace");
  } catch (error) {
    problem.textContent = message(error);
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

/** Whoever opens the page over HTTPS already has the right address. Others go there first. */
export function fillAddress() {
  const field = document.querySelector<HTMLInputElement>("[data-address]");
  if (!field) return;
  if (location.protocol === "https:") field.value ||= location.origin;
  else field.form!.querySelector("button.primary")!.textContent = "Open this address";
}
