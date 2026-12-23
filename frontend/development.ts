// Only in the development server: show changes without reloading by hand.
interface Revision {
  css: string;
  code: string;
}
let known: Revision | undefined;

async function look() {
  try {
    const response = await fetch("/__dev/revision", { cache: "no-store" });
    const next: Revision = await response.json();
    // A full reload would lose the file of a running upload.
    const uploading = !document.getElementById("transfer")?.hidden;
    if (known && next.code !== known.code && !uploading)
      return location.reload();
    if (known && next.css !== known.css)
      document.querySelector<HTMLLinkElement>("link[rel=stylesheet]")!.href =
        "/static/app.css?v=" + next.css;
    known = { css: next.css, code: known?.code ?? next.code };
  } catch {
    // The server is being rebuilt.
  }
  setTimeout(look, 700);
}
void look();
export {};
