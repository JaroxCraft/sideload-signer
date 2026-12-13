import { readFile, writeFile } from "node:fs/promises";
import { transform } from "esbuild";

const check = process.argv.includes("--check");

// Each entry stays a classic script so pages can share common.js without a bundle.
for (const entry of [
  "app.css",
  "common.ts",
  "job.ts",
  "settings.ts",
  "upload.ts",
]) {
  const source = await readFile(new URL(entry, import.meta.url), "utf8");
  const { code } = await transform(source, {
    loader: entry.endsWith(".ts") ? "ts" : "css",
    target: "es2021",
    minify: true,
  });
  await emit(entry.replace(/\.ts$/, ".js"), code);
}

async function emit(name, content) {
  const output = new URL(
    "../src/sideload_signer/web/static/" + name,
    import.meta.url,
  );
  if (!check) return writeFile(output, content);
  const current = await readFile(output).catch(() => Buffer.alloc(0));
  // Windows checkouts may turn LF into CRLF in the generated text files.
  const same =
    typeof content === "string"
      ? current.toString("utf8").replaceAll("\r\n", "\n") === content
      : current.equals(content);
  if (!same) {
    console.error(
      name +
        " is out of date. Run bun run build and commit the generated assets.",
    );
    process.exitCode = 1;
  }
}
