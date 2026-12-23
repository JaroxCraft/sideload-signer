// The "Try it" forms of the API documentation.
import { OWN_PAGE, message } from "./api";

export async function tryCall(form: HTMLFormElement) {
  const { method, path, body: kind } = form.dataset;
  const result = form.querySelector<HTMLElement>("[role=status]")!;
  const headers = new Headers(OWN_PAGE);
  const query = new URLSearchParams();
  let address = path!;
  for (const { name, value, dataset } of form.querySelectorAll<HTMLInputElement>("[data-in]")) {
    if (dataset.in === "path") address = address.replace(`{${name}}`, encodeURIComponent(value));
    else if (!value) continue;
    else if (dataset.in === "query") query.set(name, value);
    else headers.set(name, value);
  }
  const field = form.elements.namedItem("body") as HTMLInputElement | null;
  let body: BodyInit | undefined = field?.files?.[0] ?? field?.value;
  if (kind === "multipart/form-data") {
    body = new FormData();
    if (field?.files?.[0]) body.append("file", field.files[0]);
  } else if (kind && body) headers.set("Content-Type", kind);
  result.hidden = false;
  result.textContent = "Waiting for the answer";
  try {
    const url = address + (query.size ? `?${query}` : "");
    const answer = await fetch(url, { method: method!.toUpperCase(), headers, body: body || undefined });
    const location = answer.headers.get("Location");
    const text = await show(answer);
    result.textContent = [`${answer.status} ${answer.statusText}`, location, text].filter(Boolean).join("\n\n");
  } catch (error) {
    result.textContent = message(error);
  }
}

async function show(answer: Response) {
  const kind = answer.headers.get("Content-Type") ?? "";
  if (kind.includes("json")) return JSON.stringify(await answer.json(), null, 2);
  if (kind.startsWith("text/")) return answer.text();
  return kind && `${(await answer.blob()).size} bytes of ${kind}`;
}
