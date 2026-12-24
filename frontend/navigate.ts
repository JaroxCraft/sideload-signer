// Changing pages without a reload, so a running upload is not interrupted.
//
// Tells the other scripts with two events: "page-leave" before and "page-ready" after a change.
import { ask } from "./dialog";
import { morph } from "./morph";

const PAGES = /^\/($|jobs|builds|settings|status)/;
let loading: AbortController | undefined;
/** Another page than the one that is shown is on its way. */
let leaving = false;
/** Goes up whenever another page takes the place of the one that is shown. */
let place = 0;

export const isOn = (path: string) => location.pathname === path && !leaving;

/**
 * To be called before waiting for the server. The answer tells afterwards whether people still look at the
 * same page: nobody is pulled away from the one they went to in the meantime.
 */
export function stay() {
  const before = place;
  return () => place === before && !leaving;
}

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

/**
 * Bring the sidebar up to date. It is never exchanged: a browser drops a click when the element goes away
 * between pressing and releasing.
 */
export function updateFrame(next: Document) {
  for (const part of [".side > .button", ".tabs", "#running", "#health"]) {
    const [current, fresh] = [document.querySelector(part), next.querySelector(part)];
    if (!current || !fresh) continue;
    if (current.nodeName === fresh.nodeName) morph(current, fresh);
    else current.replaceWith(fresh);
  }
}

/** Forms with changes nobody saved. They say in `data-leave` what would be lost. */
const unsaved = () => document.querySelector<HTMLElement>("form[data-leave].changed");

async function mayLeave() {
  const form = unsaved();
  return !form || ask("Leave this page?", form.dataset.leave, "Leave", "Stay");
}

/** Pages that were left, to show them again at once when going back. */
const left = new Map<string, { page: Element; title: string; tab?: string; scroll: number }>();
const MOST_KEPT = 10;

const page = () => document.querySelector(".page")!;
const currentTab = () => document.querySelector(".tabs [aria-current]");

function keep() {
  left.delete(shown);
  left.set(shown, {
    page: page(),
    title: document.title,
    tab: currentTab()?.getAttribute("href") ?? undefined,
    scroll: scrollY,
  });
  if (left.size > MOST_KEPT) left.delete(left.keys().next().value!);
}

/**
 * Back and forward. Safari already shows the other page while it is swiped in, so it has to be there
 * the moment the finger lifts: from memory, without an animation, and only then brought up to date.
 */
async function goBack() {
  loading?.abort();
  loading = new AbortController();
  const { signal } = loading;
  const known = left.get(location.pathname + location.search);
  // A page from memory is there at once and can be used while it is brought up to date.
  leaving = !known;
  place++;
  document.dispatchEvent(new Event("page-leave"));
  keep();
  shown = location.pathname + location.search;
  if (known) {
    for (const form of known.page.querySelectorAll<HTMLFormElement>("form[data-leave]")) {
      form.reset();
      form.classList.remove("changed");
    }
    document.title = known.title;
    document.body.classList.remove("arriving");
    page().replaceWith(known.page);
    currentTab()?.removeAttribute("aria-current");
    document.querySelector(`.tabs a[href="${known.tab}"]`)?.setAttribute("aria-current", "page");
    scrollTo({ top: known.scroll, behavior: "instant" });
  }
  try {
    const response = await fetch(location.href, { signal });
    const fresh = new DOMParser().parseFromString(await response.text(), "text/html");
    const next = fresh.querySelector(".page");
    if (!next || styleOf(fresh) !== styleOf(document)) return location.reload();
    document.title = fresh.title;
    morph(page(), next);
    updateFrame(fresh);
  } catch {
    if (signal.aborted) return;
    // Without a connection the page from memory stays.
    if (!known) return location.reload();
  }
  if (leaving) place++; // until now the old page was still there
  leaving = false;
  document.dispatchEvent(new Event("page-ready"));
}

/** Show another page. `history` is what happens to the address. */
export async function visit(url: string, history: "push" | "replace") {
  loading?.abort();
  loading = new AbortController();
  const { signal } = loading;
  leaving = new URL(url, location.href).pathname !== shown.split("?")[0];
  try {
    const response = await fetch(url, { signal });
    const next = new DOMParser().parseFromString(await response.text(), "text/html");
    // The login, or a newer version with other files: load it like any browser would.
    const fresh = next.querySelector(".page");
    const known = PAGES.test(new URL(response.url).pathname) && page();
    if (!fresh || !known || styleOf(next) !== styleOf(document)) return location.assign(url);
    document.dispatchEvent(new Event("page-leave"));
    const from = shown.split("?")[0];
    shareIcon(new URL(response.url).pathname);
    const change = () => {
      if (signal.aborted) return;
      if (history === "push") keep();
      window.history[`${history}State`](null, "", response.url);
      document.title = next.title;
      document.body.classList.add("arriving");
      page().replaceWith(fresh);
      updateFrame(next);
      if (history === "push") scrollTo({ top: 0, behavior: "instant" });
      shareIcon(from);
      if (location.pathname !== from) place++;
      leaving = false;
      document.dispatchEvent(new Event("page-ready"));
    };
    // Clicks during a transition can get lost, so there is only one when an icon travels.
    if (shared || document.querySelector(".hero .icon")) await animate(change);
    else change();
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
  if (!unsaved()) return goBack();
  // Asking takes a moment, so the address goes back to the page that is still shown.
  const wanted = location.href;
  history.pushState(null, "", shown);
  if (await mayLeave()) void visit(wanted, "replace");
});
addEventListener("beforeunload", (event) => {
  // The browser may ask, and whoever stays is still on this page.
  leaving = false;
  if (unsaved()) event.preventDefault();
});
