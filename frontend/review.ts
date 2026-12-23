// The form in which an app is checked before it is signed, and the overview of all choices next to it.
import { message, post } from "./api";

/** The form as signing options (see src/signing/options.rs). */
function options(form: HTMLFormElement) {
  const data = new FormData(form);
  const text = (name: string) => String(data.get(name) ?? "").trim();
  const level = text("zip_level");
  const boxes = (kind: string, on: boolean) =>
    [...form.querySelectorAll<HTMLInputElement>(`[data-kind=${kind}]`)]
      .filter((box) => box.checked === on)
      .map((box) => box.value);
  // Switches the app has no use for are not in the form and keep their default.
  const flags = Object.fromEntries(
    [...form.querySelectorAll<HTMLInputElement>("input[type=checkbox][name]")].map((box) => [box.name, box.checked]),
  );
  return {
    ...flags,
    display_name: text("display_name") === form.dataset.name ? "" : text("display_name"),
    // With a bundle ID of its own, an app cannot also use the App ID form.
    bundle_id_mode: text("bundle_id") ? "original" : text("bundle_id_mode"),
    bundle_id: text("bundle_id"),
    version: text("version"),
    minimum_os: text("minimum_os"),
    remove_extensions: boxes("extension", false),
    remove_dylibs: boxes("library", false),
    inject: boxes("tweak", true),
    icon: boxes("icon", true).at(-1) ?? "",
    zip_level: level === "" ? null : Number(level),
  };
}

export async function submitOptions(form: HTMLFormElement) {
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const button = form.querySelector<HTMLButtonElement>("button.primary")!;
  if (uploads.get(form)) return void (problem.textContent = "Wait until all files are uploaded.");
  problem.textContent = "";
  button.disabled = true;
  try {
    // The page is following the job and shows the progress on its own.
    await post(`/api/jobs/${form.dataset.id}/options`, options(form));
    form.classList.remove("changed");
  } catch (error) {
    problem.textContent = message(error);
    button.disabled = false;
  }
}

/** Files that are on their way, by form. Icon and tweaks can be chosen while others still upload. */
const uploads = new WeakMap<HTMLFormElement, number>();

/** Signing waits for every file. */
function countUploads(form: HTMLFormElement, change: number) {
  const running = (uploads.get(form) ?? 0) + change;
  uploads.set(form, running);
  const sign = form.querySelector<HTMLButtonElement>("button.primary")!;
  sign.disabled = running > 0 || !("ready" in sign.dataset);
  return running;
}

/** Tweaks and icons are uploaded as soon as they are chosen. */
export async function attach(input: HTMLInputElement) {
  const form = input.form!;
  const problem = form.querySelector<HTMLElement>("[role=alert]")!;
  const icon = input.id === "icon";
  const list = document.getElementById(icon ? "attached-icon" : "attached")!;
  // What went wrong with a file stays visible while others are still on their way.
  if (countUploads(form, 1) === 1) problem.textContent = "";
  input.disabled = true;
  try {
    for (const file of input.files ?? []) {
      const body = new FormData();
      body.append("file", file);
      const { name } = await post<{ name: string }>(`/api/jobs/${form.dataset.id}/attachments`, body);
      if (icon) list.replaceChildren();
      const known = [...list.querySelectorAll("input")].find((box) => box.value === name);
      if (known) known.checked = true;
      else list.append(fileSwitch(icon ? "icon" : "tweak", name));
    }
  } catch (error) {
    problem.textContent = message(error);
  } finally {
    input.value = "";
    input.disabled = false;
    countUploads(form, -1);
    form.classList.add("changed");
    updateOverview();
  }
}

/** Like `switch` in src/web/pages/review.rs. */
function fileSwitch(kind: string, name: string) {
  const label = document.createElement("label");
  label.className = "switch";
  const text = document.createElement("span");
  text.textContent = name;
  const box = document.createElement("input");
  box.type = "checkbox";
  box.setAttribute("role", "switch");
  box.dataset.kind = kind;
  box.dataset.standard = "0";
  box.value = name;
  box.checked = true;
  label.append(text, box);
  return label;
}

// The overview: every setting with what it is now, so nothing can be missed

type Control = HTMLInputElement | HTMLSelectElement;
const controls = (part: ParentNode) => [...part.querySelectorAll<Control>("[data-standard]")];
const isBox = (control: Control): control is HTMLInputElement => ["checkbox", "radio"].includes(control.type);

const isStandard = (control: Control) =>
  isBox(control) ? control.checked === (control.dataset.standard === "1") : control.value.trim() === "";

/** What an item is set to, in a few words. */
function describe(item: HTMLElement) {
  const all = controls(item);
  const boxes = all.filter(isBox);
  const field = all.find((control) => !isBox(control));
  const on = (kind: string, wanted = true) =>
    boxes.filter((box) => box.dataset.kind === kind && box.checked === wanted).length;
  if (field instanceof HTMLSelectElement) return field.selectedOptions[0].text;
  if (field) return field.value.trim() || (field as HTMLInputElement).placeholder;
  switch (item.id) {
    case "item-mode":
      return boxes.find((box) => box.checked)?.dataset.short ?? "";
    case "item-extensions":
      return on("extension") === boxes.length ? `All ${boxes.length}` : `${on("extension")} of ${boxes.length}`;
    case "item-tweaks":
      return (
        [on("tweak") && `${on("tweak")} added`, on("library", false) && `${on("library", false)} removed`]
          .filter(Boolean)
          .join(", ") || "None added"
      );
    case "item-icon":
      return boxes.find((box) => box.checked)?.value ?? "From the app";
  }
  return boxes[0].checked ? "On" : "Off";
}

/** Show the current choices next to the form. */
export function updateOverview() {
  const form = document.querySelector<HTMLFormElement>("#options");
  if (!form) return;
  const items = [...form.querySelectorAll<HTMLElement>("[data-item]")];
  const list = document.getElementById("overview")!;
  let changes = 0;
  items.forEach((item, index) => {
    const changed = !controls(item).every(isStandard);
    changes += Number(changed);
    let line = list.children[index] as HTMLElement | undefined;
    if (!line) {
      line = document.createElement("li");
      line.innerHTML = `<a><span></span><b></b></a>`;
      line.querySelector("a")!.href = `#${item.id}`;
      line.querySelector("span")!.textContent = item.dataset.item!;
      list.append(line);
    }
    line.classList.toggle("changed", changed);
    line.querySelector("b")!.textContent = describe(item);
  });
  const summary = changes === 0 ? "All standard" : changes === 1 ? "1 change" : `${changes} changes`;
  for (const id of ["changes", "changes-short"]) document.getElementById(id)!.textContent = summary;
  document.getElementById("standard")!.hidden = changes === 0;
  document.getElementById("standard-note")?.toggleAttribute("hidden", changes > 0);
  document.getElementById("preview-name")!.textContent = describe(document.getElementById("item-display_name")!);
}

export function backToStandard() {
  for (const control of controls(document.querySelector("#options")!)) {
    if (isBox(control)) control.checked = control.dataset.standard === "1";
    else control.value = "";
  }
  updateOverview();
}
