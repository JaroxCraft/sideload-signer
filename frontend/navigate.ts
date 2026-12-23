// Changing pages without a reload, so a running upload is not interrupted.
//
// Tells the other scripts with two events: "page-leave" before and "page-ready" after a change.
import { ask } from "./dialog";

const PAGES = /^\/($|jobs|builds|settings|status|api$)/;
let loading: AbortController | undefined;

const styleOf = (page: Document) => page.querySelector("link[rel=stylesheet]")?.getAttribute("href");

/** Change the page with an animation where the browser has them (see `::view-transition` in the style). */
export async function animate(change: () => void) {
  if (!document.startViewTransition || document.hidden) return change();
  await document.startViewTransition(change).updateCallbackDone;
}

/** The icon in a link to an app. It grows into the one on the app's page, which is named in the style. */
let shared: HTMLElement | null | undefined;
function shareIcon(address: string) {
  // Two icons with the name would cancel the animation.
  shared?.style.removeProperty("view-transition-name");
  shared = document.querySelector<HTMLElement>(`.page a[href="${CSS.escape(address)}"] .icon`);
  shared?.style.setProperty("view-transition-name", "app-icon");
}

/** Forms with changes nobody saved. They say in `data-leave` what would be lost. */
const unsaved = () => document.querySelector<HTMLElement>("form[data-leave].changed");

async function mayLeave() {
  const form = unsaved();
  return !form || ask("Leave this page?", form.dataset.leave, "Leave", "Stay");
}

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
    const from = shown.split("?")[0];
    shareIcon(new URL(response.url).pathname);
    await animate(() => {
      if (history) window.history[`${history}State`](null, "", response.url);
      document.title = page.title;
      document.body.replaceWith(page.body);
      if (history === "push") scrollTo({ top: 0, behavior: "instant" });
      shareIcon(from);
      document.dispatchEvent(new Event("page-ready"));
    });
  } catch {
    if (!signal.aborted) location.assign(url);
  }
}

document.addEventListener("click", async (event) => {
  const link = (event.target as Element).closest<HTMLAnchorElement>("a[href]");
  const special = event.ctrlKey || event.metaKey || event.shiftKey || event.altKey;
  if (!link || special || event.defaultPrevented || link.target) return;
  const inPage = link.hash && link.pathname === location.pathname;
  if (inPage || link.origin !== location.origin || !PAGES.test(link.pathname)) return;
  event.preventDefault();
  if (await mayLeave()) void visit(link.href, "push");
});

let shown = location.pathname + location.search;
document.addEventListener("page-ready", () => {
  shown = location.pathname + location.search;
});
addEventListener("popstate", async () => {
  // Jumping to a heading also ends up here, but the page stays the same.
  if (location.pathname + location.search === shown) return;
  if (await mayLeave()) return visit(location.href);
  history.pushState(null, "", shown);
});
addEventListener("beforeunload", (event) => {
  if (unsaved()) event.preventDefault();
});
