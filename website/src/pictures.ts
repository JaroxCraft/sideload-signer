import qr from "./assets/app/qr.svg?url";
import utm from "./assets/app/utm.svg?url";

const files = import.meta.glob<string>("./assets/app/*.svg", { query: "?raw", import: "default", eager: true });

/** The size and the content of a picture in assets/app/. */
export function picture(name: string) {
  const [, viewBox, content] = files[`./assets/app/${name}.svg`].match(/viewBox="([^"]+)">([^]*)<\/svg>/)!;
  return { viewBox, content: content.replaceAll("{icon.png}", utm).replaceAll("{qr.svg}", qr) };
}
