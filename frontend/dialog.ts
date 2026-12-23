// Questions and error messages in the page's own style.

function button(text: string, value: string, look = "") {
  const node = document.createElement("button");
  node.textContent = text;
  node.value = value;
  node.className = `button ${look}`;
  return node;
}

function open(title: string, explain: string, buttons: HTMLButtonElement[]) {
  const dialog = document.createElement("dialog");
  const form = document.createElement("form");
  form.method = "dialog";
  const heading = document.createElement("h2");
  heading.textContent = title;
  heading.id = "dialog-title";
  dialog.setAttribute("aria-labelledby", heading.id);
  const text = document.createElement("p");
  text.textContent = explain;
  const actions = document.createElement("div");
  actions.className = "actions";
  actions.append(...buttons);
  form.append(heading, ...(explain ? [text] : []), actions);
  dialog.append(form);
  document.body.append(dialog);
  dialog.showModal();
  return new Promise<boolean>((resolve) =>
    dialog.addEventListener("close", () => {
      dialog.remove();
      resolve(dialog.returnValue === "yes");
    }),
  );
}

export const ask = (title: string, explain = "", yes = "OK", no = "Cancel") =>
  open(title, explain, [button(no, "no"), button(yes, "yes", "danger")]);

/** The token is only ever shown here. */
export function showToken(token: string) {
  const copy = button("Copy", "");
  copy.type = "button";
  copy.dataset.copy = "new-token";
  const shown = open("Your API token", token, [copy, button("Done", "no", "primary")]);
  document.querySelector("dialog p")!.id = "new-token";
  return shown;
}

export const tell = (title: string, explain: string) => open(title, explain, [button("Close", "no")]);
