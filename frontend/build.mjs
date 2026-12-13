// Builds the browser assets in src/sideload_signer/web/static from the sources in frontend/.
// The output is not committed: the Docker image and CI build it, and so does `bun run dev`.
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { build as bundle, transform } from "esbuild";

const watch = process.argv.includes("--watch");
const SECONDS_BETWEEN_CHECKS = 0.5;
const output = new URL("../src/sideload_signer/web/static/", import.meta.url);
const inter = new URL(
  "../node_modules/@fontsource-variable/inter/",
  import.meta.url,
);
// Only the upload manager imports npm dependencies.
const entries = [
  "app.css",
  "common.ts",
  "job.ts",
  "settings.ts",
  "upload.ts",
  "development.ts",
];

async function build(changed = entries) {
  await mkdir(output, { recursive: true });
  for (const entry of changed) {
    if (entry === "upload.ts") {
      await bundle({
        entryPoints: ["frontend/upload.ts"],
        outfile: "src/sideload_signer/web/static/upload.js",
        bundle: true,
        target: "es2021",
        minify: true,
      });
      continue;
    }
    const source = await readFile(new URL(entry, import.meta.url), "utf8");
    const { code } = await transform(source, {
      loader: entry.endsWith(".ts") ? "ts" : "css",
      minify: true,
    });
    await writeFile(new URL(entry.replace(/\.ts$/, ".js"), output), code);
  }
  if (changed !== entries) return;
  // Inter (Latin, weight axis) for browsers without Apple's system font, with its licence.
  await writeFile(
    new URL("inter.woff2", output),
    await readFile(new URL("files/inter-latin-wght-normal.woff2", inter)),
  );
  await writeFile(
    new URL("inter-license.txt", output),
    await readFile(new URL("LICENSE", inter)),
  );
}

await build();
if (watch) {
  // Polls instead of using file events, which Docker Desktop bind mounts do not deliver reliably.
  // Rebuild only the changed entries so CSS edits do not invalidate the scripts.
  const changeTimes = async () =>
    (
      await Promise.all(
        entries.map((entry) => stat(new URL(entry, import.meta.url))),
      )
    ).map((file) => file.mtimeMs);
  let last = await changeTimes();
  console.log("Built the frontend. Watching frontend/ for changes.");
  setInterval(async () => {
    const now = await changeTimes();
    const changed = entries.filter((_, i) => now[i] !== last[i]);
    if (!changed.length) return;
    last = now;
    try {
      await build(changed);
      console.log("Rebuilt the frontend.");
    } catch (error) {
      console.error(error.message);
    }
  }, SECONDS_BETWEEN_CHECKS * 1000);
}
