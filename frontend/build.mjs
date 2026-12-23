// Builds the files in static/ from frontend/. They are not committed: the Docker image, CI and
// `bun run dev` build them, and the Rust program packs them in.
import { readdir, stat } from "node:fs/promises";

const development = process.argv.includes("--watch");
const root = new URL("..", import.meta.url).pathname.replace(
  /^\/([A-Z]:)/,
  "$1",
);
const font = `${root}/node_modules/@fontsource-variable/onest`;

async function build() {
  const names = [
    "device.ts",
    "app.ts",
    "app.css",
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
  if (!result.success)
    throw new AggregateError(result.logs, "The build failed");
  await Bun.write(
    `${root}/static/onest.woff2`,
    Bun.file(`${font}/files/onest-latin-wght-normal.woff2`),
  );
  await Bun.write(
    `${root}/static/onest-license.txt`,
    Bun.file(`${font}/LICENSE`),
  );
}

await build();
if (development) {
  // Asks for changes instead of listening: Docker Desktop does not pass file events on reliably.
  const changed = async () => {
    const files = await readdir(`${root}/frontend`);
    const times = await Promise.all(
      files.map(
        async (file) => (await stat(`${root}/frontend/${file}`)).mtimeMs,
      ),
    );
    return Math.max(...times);
  };
  let last = await changed();
  console.log("Built the frontend. Watching frontend/ for changes.");
  setInterval(async () => {
    const now = await changed().catch(() => last);
    if (now === last) return;
    last = now;
    await build().then(
      () => console.log("Rebuilt the frontend."),
      console.error,
    );
  }, 500);
}
