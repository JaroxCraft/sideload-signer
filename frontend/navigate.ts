// Changing pages without a reload, so a running upload is not interrupted.
//
// Tells the other scripts with two events: "page-leave" before and "page-ready" after a change.

const PAGES = /^\/($|jobs|builds|settings|status|docs)/;
let loading: AbortController | undefined;

const styleOf = (page: Document) => page.querySelector("link[rel=stylesheet]")?.getAttribute("href");

/** Show another page. `history` is what happens to the address: "push", "replace" or nothing. */
export async function visit(url: string, history?: "push" | "replace") {
  loading?.abort();
  loading = new AbortController();
  const { signal } = loading;
  try {
    const response = await fetch(url, { signal });
    const page = new DOMParser().parseFromString(await response.text(), "text/html");
    // The login, or a newer version with other files: load it like any browser would.
    const known = PAGES.test(new URL(response.url).pathname);
    if (!known || styleOf(page) !== styleOf(document)) return location.assign(url);
    document.dispatchEvent(new Event("page-leave"));
    if (history) window.history[`${history}State`](null, "", response.url);
    const list = document.getElementById("list")?.scrollTop ?? 0;
    document.title = page.title;
    document.body.replaceWith(page.body);
    document.getElementById("list")?.scrollTo(0, list);
    if (history) scrollTo(0, 0);
    document.dispatchEvent(new Event("page-ready"));
  } catch {
    if (!signal.aborted) location.assign(url);
  }
}

document.addEventListener("click", (event) => {
  const link = (event.target as Element).closest<HTMLAnchorElement>("a[href]");
  const special = event.ctrlKey || event.metaKey || event.shiftKey || event.altKey;
  if (!link || special || event.defaultPrevented || link.target) return;
  const inPage = link.hash && link.pathname === location.pathname;
  if (inPage || link.origin !== location.origin || !PAGES.test(link.pathname)) return;
  event.preventDefault();
  void visit(link.href, "push");
});

let shown = location.pathname + location.search;
document.addEventListener("page-ready", () => {
  shown = location.pathname + location.search;
});
addEventListener("popstate", () => {
  // Jumping to a heading also ends up here, but the page stays the same.
  if (location.pathname + location.search !== shown) void visit(location.href);
});
