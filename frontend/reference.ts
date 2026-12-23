// Shows the API documentation with Scalar, which `scalar.js.gz` provides. It only ever talks to this server.
import { OWN_PAGE } from "./api";

interface Call {
  requestBuilder: { headers: Headers; security: { value: string }[]; options: { disableSecurity?: boolean } };
}

declare const Scalar: { createApiReference(place: string, options: object): void };

document.getElementById("reference")!.textContent = "";
Scalar.createApiReference("#reference", {
  url: "/api/openapi.json",
  theme: "none",
  withDefaultFonts: false,
  hideDarkModeToggle: true,
  documentDownloadType: "direct",
  orderSchemaPropertiesBy: "preserve",
  modelsSectionLabel: "Data",
  // Nothing that would send the description, or anything typed here, to someone else.
  agent: { disabled: true },
  hideClientButton: true,
  hideOpenInAiLinks: true,
  showDeveloperTools: "never",
  telemetry: false,
  // Whoever reads this is logged in, so calls work without a token. One that is entered is used instead.
  onBeforeRequest({ requestBuilder }: Call) {
    if (requestBuilder.security.some(({ value }) => value)) return;
    requestBuilder.options.disableSecurity = true;
    for (const [name, value] of Object.entries(OWN_PAGE)) requestBuilder.headers.set(name, value);
  },
});

// Opened from the app, "back" means its tab. Loading the app here would show it twice.
if (window.opener) {
  // The browser copied the app's memory of a running upload, which belongs to the other tab.
  sessionStorage.clear();
  document.querySelector(".bar-home")!.addEventListener("click", (event) => {
    if (window.opener.closed) return;
    event.preventDefault();
    window.opener.focus();
    window.close();
  });
}
