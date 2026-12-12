"use strict";

const settingsForm = document.querySelector("#settings");
settingsForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = settingsForm.querySelector("button");
  const error = settingsForm.querySelector('[role="alert"]');
  const data = new FormData(settingsForm);
  if (
    (data.has("remove_CERT_P12") || data.has("remove_ASC_KEY_FILE")) &&
    !confirm("Remove the selected credentials? Signing will be disabled.")
  )
    return;

  button.disabled = true;
  error.textContent = "";
  try {
    await Api.request("POST", "/api/settings", data, false);
    location.replace("/settings?saved=1");
  } catch (err) {
    error.textContent = err.message;
    button.disabled = false;
  }
});
