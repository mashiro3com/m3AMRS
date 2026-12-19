import { defineConfig } from "astro/config";

// Cloudflare Pages に静的ファイルとして置く (adapter は不要)。公開するドメインが決まったら site を設定する。
export default defineConfig({
  site: "https://m3amrs.mashiro3.com",
  output: "static",
  build: { inlineStylesheets: "auto" },
  i18n: { defaultLocale: "ja", locales: ["ja"] },
});
