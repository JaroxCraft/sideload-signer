// Builds the browser assets in src/sideload_signer/web/static from the sources in frontend/.
// The output is not committed: the Docker image and CI build it, and so does `bun run dev`.
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { transform } from "esbuild";

const watch = process.argv.includes("--watch");
const SECONDS_BETWEEN_CHECKS = 0.5;
const output = new URL("../src/sideload_signer/web/static/", import.meta.url);
const inter = new URL(
  "../node_modules/@fontsource-variable/inter/",
  import.meta.url,
);
// Each entry stays a classic script so pages can share common.js without a bundle.
const entries = ["app.css", "common.ts", "job.ts", "settings.ts", "upload.ts"];

async function build() {
  await mkdir(output, { recursive: true });
  for (const entry of entries) {
    const source = await readFile(new URL(entry, import.meta.url), "utf8");
    const { code } = await transform(source, {
      loader: entry.endsWith(".ts") ? "ts" : "css",
      target: "es2021",
      minify: true,
    });
    await writeFile(new URL(entry.replace(/\.ts$/, ".js"), output), code);
  }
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
  // The times the source files last changed, as one piece of text that changes with any of them.
  const changeTimes = async () =>
    (
      await Promise.all(
        entries.map((entry) => stat(new URL(entry, import.meta.url))),
      )
    )
      .map((file) => file.mtimeMs)
      .join();
  let last = await changeTimes();
  console.log("Built the frontend. Watching frontend/ for changes.");
  setInterval(async () => {
    const now = await changeTimes();
    if (now === last) return;
    last = now;
    try {
      await build();
      console.log("Rebuilt the frontend.");
    } catch (error) {
      console.error(error.message);
    }
  }, SECONDS_BETWEEN_CHECKS * 1000);
}
