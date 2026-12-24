// The settings forms. Changes collect in a bar that names each of them. Nothing is saved before its
// button is pressed, and what was saved can be taken back.
import { message, post } from "./api";
import { ask, toast } from "./dialog";
import { stay, visit } from "./navigate";
import { showChosen } from "./setup";

type Control = HTMLInputElement | HTMLSelectElement;

const controls = (form: HTMLFormElement) => [...form.querySelectorAll<Control>("[data-name]")];

function original(control: Control) {
  if (control instanceof HTMLSelectElement) return [...control.options].find((option) => option.defaultSelected)!.value;
  return control.defaultValue;
}

function isChanged(control: Control) {
  if (control.type === "checkbox") return (control as HTMLInputElement).checked;
  return control.value !== original(control);
}

/** One change in words. Secrets are only named. */
function describe(control: Control) {
  const name = control.dataset.name!;
  if (control instanceof HTMLSelectElement) {
    const before = [...control.options].find((option) => option.defaultSelected)!;
    return `${name}: ${before.text} → ${control.selectedOptions[0].text}`;
  }
  if (control.type === "file") return `${name}: ${control.files![0]?.name}`;
  if (control.type === "password") return `${name}: new`;
  return control.type === "checkbox" ? name : `${name}: ${control.value || "empty"}`;
}

export function updateSaveBar() {
  const form = document.querySelector<HTMLFormElement>("#settings");
  if (!form) return;
  const changed = controls(form).filter(isChanged);
  form.classList.toggle("changed", changed.length > 0);
  const bar = document.getElementById("save-bar")!;
  bar.hidden = changed.length === 0;
  document.getElementById("save-title")!.textContent =
    changed.length === 1 ? "1 change, not saved yet" : `${changed.length} changes, not saved yet`;
  document.getElementById("save-changes")!.textContent = changed.map(describe).join(" · ");
  bar.querySelector("[role=alert]")!.textContent = "";
  for (const control of controls(form)) {
    const reset = form.querySelector<HTMLElement>(`[data-reset="${control.name}"]`);
    if (reset) reset.hidden = control.value === control.dataset.standard;
  }
}

export function useStandard(button: HTMLElement) {
  const control = document.getElementById(button.dataset.reset!) as HTMLSelectElement;
  control.value = control.dataset.standard!;
  updateSaveBar();
}

export function discard() {
  document.querySelector<HTMLFormElement>("#settings")!.reset();
  updateSaveBar();
}

/** Changes that are not saved yet, and the page they belong to. They survive when that page is shown again. */
let kept: { path: string; changes: Control[]; focused: Element | null } | undefined;
document.addEventListener("page-leave", () => {
  const form = document.querySelector<HTMLFormElement>("#settings.changed");
  kept = form
    ? { path: location.pathname, changes: controls(form).filter(isChanged), focused: document.activeElement }
    : undefined;
});
document.addEventListener("page-ready", () => {
  const form = document.querySelector<HTMLFormElement>("#settings");
  if (form && kept?.path === location.pathname) {
    for (const old of kept.changes) {
      const control = controls(form).find((control) => control.name === old.name);
      if (!control || control.disabled) continue;
      if (old.type === "checkbox") (control as HTMLInputElement).checked = true;
      else if (old.type === "file") {
        (control as HTMLInputElement).files = (old as HTMLInputElement).files;
        showChosen(control as HTMLInputElement);
      } else control.value = old.value;
      const details = control.closest("details");
      if (details) details.open = true;
      if (old === kept.focused) control.focus({ preventScroll: true });
    }
  }
  kept = undefined;
});

async function store(
  values: FormData,
  done: string,
  { undo, from = location.pathname, sent }: { undo?: FormData; from?: string; sent?: HTMLFormElement } = {},
) {
  // On another page there may be a form with changes of its own.
  const isHere = stay();
  const shown = location.pathname === from;
  await post("/api/settings", values);
  if (shown && isHere()) {
    sent?.classList.remove("changed");
    await visit(from, "replace");
  }
  toast(done, undo && { name: "Undo", run: () => void store(undo, "Changed back", { from }).catch(failed) });
}

const failed = (error: unknown) => toast(message(error));

/** Send only what was changed. */
export async function saveSettings(form: HTMLFormElement) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>(".save-bar .primary")!;
  const values = new FormData();
  const before = new FormData();
  let secrets = false;
  for (const control of controls(form).filter(isChanged)) {
    const file = (control as HTMLInputElement).files?.[0];
    values.append(control.name, file ?? control.value);
    before.append(control.name, original(control));
    secrets ||= !!file || ["password", "checkbox"].includes(control.type);
  }
  button.disabled = true;
  problem.textContent = "";
  try {
    // Old passwords and files are gone, so those cannot be brought back.
    await store(values, "Saved", { undo: secrets ? undefined : before, sent: form });
  } catch (error) {
    problem.textContent = message(error);
  } finally {
    button.disabled = false;
  }
}

export async function removeCredential(button: HTMLElement) {
  const explain = "Nothing can be signed until you add a new one. Installed apps and install links keep working.";
  if (!(await ask(button.dataset.confirm!, explain, "Remove"))) return;
  const values = new FormData();
  values.append(`remove_${button.dataset.remove}`, "on");
  await store(values, "Removed").catch(failed);
}
