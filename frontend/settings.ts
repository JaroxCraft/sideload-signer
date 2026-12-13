// Settings: upload credentials and options, confirming before credentials are removed.
"use strict";

document.addEventListener("turbo:load", () => {
  const form = document.querySelector<HTMLFormElement>("#settings");
  if (!form) return;
  const saveButton = form.querySelector("button")!;
  const errorBox = form.querySelector<HTMLElement>('[role="alert"]')!;

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const data = new FormData(form);
    // Removing the certificate or the Apple key stops all signing, so ask first.
    const removesCredentials =
      data.has("remove_CERT_P12") || data.has("remove_ASC_KEY_FILE");
    if (
      removesCredentials &&
      !confirm("Remove the selected credentials? Signing will be disabled.")
    )
      return;

    saveButton.disabled = true;
    errorBox.textContent = "";
    try {
      await Api.post("/api/settings", data);
      Turbo.visit("/settings?saved=1", { action: "replace" });
    } catch (error) {
      errorBox.textContent = (error as Error).message;
      saveButton.disabled = false;
    }
  });
});
