import utm from "./assets/apps/utm.svg?url";

const files = import.meta.glob<string>("./assets/app/*.svg", { query: "?raw", import: "default", eager: true });

/** The size and the content of a picture in assets/app/. */
export function picture(name: string) {
  const [, viewBox, content] = files[`./assets/app/${name}.svg`].match(/viewBox="([^"]+)">([^]*)<\/svg>/)!;
  return { viewBox, content: content.replaceAll("{icon.png}", utm) };
}
