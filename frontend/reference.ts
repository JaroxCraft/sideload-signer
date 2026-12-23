// The API documentation: its contents follow the reading, and its calls can be tried out.
import { OWN_PAGE, message } from "./api";

/** Mark the chapter that is being read in the list of contents. */
export function followReading() {
  const contents = document.querySelector(".contents");
  if (!contents) return;
  const links = new Map([...contents.querySelectorAll("a")].map((link) => [link.hash.slice(1), link]));
  const parts = [...links.keys()].map((id) => document.getElementById(id)!);
  const leave = new AbortController();
  let marked: HTMLElement | undefined;
  const mark = () => {
    const passed = parts.filter((part) => part.getBoundingClientRect().top < innerHeight / 3);
    const link = links.get((passed.at(-1) ?? parts[0]).id)!;
    if (link === marked) return;
    marked?.removeAttribute("aria-current");
    link.setAttribute("aria-current", "location");
    // Only the list moves, never the page.
    contents.scrollTo({ top: link.offsetTop - contents.clientHeight / 2 });
    marked = link;
  };
  addEventListener("scroll", mark, { passive: true, signal: leave.signal });
  document.addEventListener("page-leave", () => leave.abort(), { once: true });
  mark();
}

// A link to a closed part opens it.
addEventListener("hashchange", () => {
  const target = document.getElementById(location.hash.slice(1));
  if (target instanceof HTMLDetailsElement) target.open = true;
});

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
