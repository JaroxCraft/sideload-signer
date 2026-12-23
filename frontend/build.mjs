// Builds the files in static/ from frontend/. They are not committed: the Docker image, CI and
// `bun run dev` build them, and the Rust program packs them in.
import { readdir, stat } from "node:fs/promises";

const development = process.argv.includes("--watch");
const root = new URL("..", import.meta.url).pathname.replace(/^\/([A-Z]:)/, "$1");
const font = `${root}/node_modules/@fontsource-variable/onest`;
const lucide = `${root}/node_modules/lucide-static`;
const scalar = `${root}/node_modules/@scalar/api-reference`;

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

/** Only the shape: size and line are set in the style sheet. */
async function icon(name) {
  const source = await Bun.file(`${lucide}/icons/${name}.svg`).text();
  const shape = source.replace(/^[^]*?<svg[^>]*>|<\/svg>\s*$/g, "").replace(/\s*\n\s*/g, "");
  const svg = `<svg class="line" viewBox="0 0 24 24" aria-hidden="true">${shape}</svg>`;
  await Bun.write(`${root}/static/icons/${name}.svg`, svg);
}

async function build() {
  const names = [
    "device.ts",
    "app.ts",
    "app.css",
    "reference.ts",
    "reference.css",
    ...(development ? ["development.ts"] : []),
  ];
  const result = await Bun.build({
    entrypoints: names.map((name) => `${root}/frontend/${name}`),
    outdir: `${root}/static`,
    minify: true,
    target: "browser",
    format: "iife",
    external: ["/static/*"],
  });
  if (!result.success) throw new AggregateError(result.logs, "The build failed");
  await Promise.all(ICONS.map(icon));
  // One finished file with everything in it. Compressed here, as it is by far the largest.
  const viewer = await Bun.file(`${scalar}/dist/browser/standalone.js`).bytes();
  await Bun.write(`${root}/static/scalar.js.gz`, Bun.gzipSync(viewer, { level: 9 }));
  await Bun.write(`${root}/static/onest.woff2`, Bun.file(`${font}/files/onest-latin-wght-normal.woff2`));
  // Written last: the development stack waits for it.
  const licenses = [`${font}/LICENSE`, `${lucide}/LICENSE`, `${scalar}/LICENSE`, `${scalar}/THIRD_PARTY_NOTICES`].map(
    (path) => Bun.file(path).text(),
  );
  await Bun.write(`${root}/static/licenses.txt`, (await Promise.all(licenses)).join("\n\n"));
}

await build();
if (development) {
  // Asks for changes instead of listening: Docker Desktop does not pass file events on reliably.
  const changed = async () => {
    const files = await readdir(`${root}/frontend`, { recursive: true });
    const times = await Promise.all(files.map(async (file) => (await stat(`${root}/frontend/${file}`)).mtimeMs));
    return Math.max(...times);
  };
  let last = await changed();
  console.log("Built the frontend. Watching frontend/ for changes.");
  setInterval(async () => {
    const now = await changed().catch(() => last);
    if (now === last) return;
    last = now;
    await build().then(() => console.log("Rebuilt the frontend."), console.error);
  }, 500);
}
