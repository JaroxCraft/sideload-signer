/// <reference types="bun" />
// Builds the browser files in static/, which the Rust program packs in. `--watch` rebuilds them on every change.
import { readdir, stat } from "node:fs/promises";

/** From https://lucide.dev/icons. The pages use them by name; a missing one does not compile. */
const ICONS = [
  "arrow-up-right",
  "braces",
  "check",
  "chevron-left",
  "chevron-right",
  "download",
  "external-link",
  "history",
  "layout-grid",
  "log-out",
  "plus",
  "refresh-cw",
  "settings",
  "sliders-horizontal",
  "trash-2",
  "triangle-alert",
  "upload",
  "x",
];
const FONT = "node_modules/@fontsource-variable/onest";
const LUCIDE = "node_modules/lucide-static";
const SCALAR = "node_modules/@scalar/api-reference";

process.chdir(`${import.meta.dir}/..`);
const watching = process.argv.includes("--watch");
const read = (path: string) => Bun.file(path).text();

async function build() {
  const sources = ["device.ts", "app.ts", "app.css", "reference.ts", "reference.css"];
  if (watching) sources.push("development.ts");
  await Bun.build({
    entrypoints: sources.map((name) => `frontend/${name}`),
    outdir: "static",
    minify: true,
    format: "iife",
    external: ["/static/*"],
  });

  for (const name of ICONS) {
    // Only the shape: size and line are set in the style sheet.
    const shape = (await read(`${LUCIDE}/icons/${name}.svg`))
      .replace(/^[^]*?<svg[^>]*>|<\/svg>\s*$/g, "")
      .replace(/\s*\n\s*/g, "");
    await Bun.write(
      `static/icons/${name}.svg`,
      `<svg class="line" viewBox="0 0 24 24" aria-hidden="true">${shape}</svg>`,
    );
  }

  await Bun.write("static/favicon.svg", Bun.file("frontend/favicon.svg"));
  await Bun.write("static/onest.woff2", Bun.file(`${FONT}/files/onest-latin-wght-normal.woff2`));
  // The API viewer is by far the largest file, so it is compressed once, here.
  const viewer = await Bun.file(`${SCALAR}/dist/browser/standalone.js`).bytes();
  await Bun.write("static/scalar.js.gz", Bun.gzipSync(viewer, { level: 9 }));

  // Written last: the development stack waits for it.
  const licenses = [`${FONT}/LICENSE`, `${LUCIDE}/LICENSE`, `${SCALAR}/LICENSE`, `${SCALAR}/THIRD_PARTY_NOTICES`];
  await Bun.write("static/licenses.txt", (await Promise.all(licenses.map(read))).join("\n\n"));
}

async function lastChange() {
  const files = await readdir("frontend", { recursive: true });
  const stats = await Promise.all(files.map((name) => stat(`frontend/${name}`)));
  return Math.max(...stats.map((file) => file.mtimeMs));
}

let built = await lastChange();
await build();
if (watching) console.log("Watching frontend/ for changes.");
while (watching) {
  // Compares times, because Docker Desktop does not pass file events on reliably.
  await Bun.sleep(500);
  const changed = await lastChange().catch(() => built);
  if (changed === built) continue;
  built = changed;
  await build().then(() => console.log("Rebuilt the frontend."), console.error);
}
