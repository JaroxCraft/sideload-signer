// Questions, error messages and short confirmations in the page's own style.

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

export const tell = (title: string, explain: string) => open(title, explain, [button("Close", "no")]);

/** The token is only ever shown here. */
export function showToken(token: string) {
  const copy = button("Copy", "", "primary");
  copy.type = "button";
  copy.dataset.copy = "new-token";
  const shown = open("Copy your token now", "It is not shown again.", [button("Done", "no"), copy]);
  const code = document.createElement("code");
  code.id = "new-token";
  code.textContent = token;
  document.querySelector("dialog .actions")!.before(code);
  return shown;
}

/** A line at the edge of the screen that goes away on its own, with something to do if wanted. */
export function toast(text: string, action?: { name: string; run: () => void }) {
  document.querySelector(".toast")?.remove();
  const box = document.createElement("div");
  box.className = "toast";
  box.setAttribute("role", "status");
  box.append(text);
  const leave = () => {
    box.classList.add("leaving");
    setTimeout(() => box.remove(), 200);
  };
  if (action) {
    const node = button(action.name, "", "quiet");
    node.onclick = () => {
      leave();
      action.run();
    };
    box.append(node);
  }
  // Next to the page, so it survives a change of pages.
  document.documentElement.append(box);
  setTimeout(leave, action ? 10000 : 4000);
}
