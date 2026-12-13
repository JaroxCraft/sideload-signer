// Live updates in the development server only. A full reload would lose the File.
interface Revision {
  css: string;
  scripts: string;
  templates: string;
}
let revision: Revision | undefined;
async function watchSource() {
  try {
    const response = await fetch("/__dev/revision", { cache: "no-store" });
    if (response.ok) {
      const next: Revision = await response.json();
      if (revision) {
        if (
          next.scripts !== revision.scripts &&
          !document.documentElement.hasAttribute("data-uploading")
        )
          return location.reload();
        if (next.css !== revision.css)
          document.querySelector<HTMLLinkElement>(
            'link[rel="stylesheet"]',
          )!.href = "/static/app.css?v=" + next.css;
        if (next.templates !== revision.templates)
          Turbo.visit(location.href, { action: "replace" });
        next.scripts = revision.scripts;
      }
      revision = next;
    }
  } catch {
    /* Uvicorn may be restarting. */
  }
  setTimeout(watchSource, 900);
}
void watchSource();
