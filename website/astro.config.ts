import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import linksValidator from "starlight-links-validator";

const repo = "https://github.com/JaroxCraft/sideload-signer";

export default defineConfig({
  site: "https://sideload.jarox.dev",
  devToolbar: { enabled: false },
  integrations: [
    starlight({
      title: "Sideload Signer",
      logo: { src: "./src/assets/seal.svg", alt: "" },
      favicon: "/favicon.svg",
      social: [{ icon: "github", label: "GitHub", href: repo }],
      components: { Footer: "./src/components/Footer.astro" },
      editLink: { baseUrl: `${repo}/edit/main/website/` },
      customCss: [
        "./src/styles/font.css",
        "./src/styles/tokens.css",
        "./src/styles/docs.css",
      ],
      expressiveCode: {
        themes: ["github-dark-default", "github-light-default"],
        defaultProps: {
          wrap: true,
          overridesByLang: { sh: { frame: "none" } },
        },
        styleOverrides: {
          borderRadius: "12px",
          borderColor: "var(--line)",
          codeBackground: "var(--sunken)",
          codeFontFamily: "var(--mono)",
          codeFontSize: "14px",
          frames: {
            frameBoxShadowCssValue: "none",
            editorBackground: "var(--sunken)",
            terminalBackground: "var(--sunken)",
            terminalTitlebarBackground: "var(--sunken)",
            terminalTitlebarBorderBottomColor: "transparent",
            editorTabBarBackground: "var(--sunken)",
            editorActiveTabBackground: "var(--sunken)",
            editorActiveTabIndicatorTopColor: "transparent",
            editorTabBarBorderBottomColor: "var(--line)",
          },
        },
      },
      plugins: [linksValidator({ exclude: ["/#*"] })],
      sidebar: [
        {
          label: "Start here",
          items: ["docs", "docs/install", "docs/setup", "docs/first-app"],
        },
        {
          label: "Guides",
          items: [
            "docs/https",
            "docs/apple-credentials",
            "docs/updates-and-backups",
            "docs/tweaks",
            "docs/app-groups",
          ],
        },
        {
          label: "Reference",
          items: ["docs/signing-options", "docs/configuration", "docs/api"],
        },
        {
          label: "How it works",
          items: ["docs/signing", "docs/security", "docs/architecture", "docs/benchmark"],
        },
        {
          label: "Help",
          items: [
            "docs/troubleshooting",
            { label: "Contributing", link: `${repo}/blob/main/CONTRIBUTING.md` },
          ],
        },
      ],
    }),
  ],
});
