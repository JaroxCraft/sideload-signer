// Settings: upload credentials and options, confirming before credentials are removed.
"use strict";

(() => {
  const form = document.querySelector<HTMLFormElement>("#settings");
  if (!form) return;
  const button = form.querySelector("button")!;
  const error = form.querySelector<HTMLElement>('[role="alert"]')!;

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const data = new FormData(form);
    if (
      (data.has("remove_CERT_P12") || data.has("remove_ASC_KEY_FILE")) &&
      !confirm("Remove the selected credentials? Signing will be disabled.")
    )
      return;

    button.disabled = true;
    error.textContent = "";
    try {
      await Api.post("/api/settings", data);
      location.replace("/settings?saved=1");
    } catch (err) {
      error.textContent = (err as Error).message;
      button.disabled = false;
    }
  });
})();
