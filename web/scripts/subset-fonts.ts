// LINE Seed JP (OFL) を、このページで使う文字だけに絞って woff2 にする。
// 元の 1 本が約 4MB あるので、そのまま配ると重い。文言 (src/i18n.ts) を変えたら、もう一度実行する。
//   bun scripts/subset-fonts.ts
// 中国語・韓国語は Noto Sans (@fontsource) が受け持つので、ここでは日本語と、ラテン文字・ヨーロッパの文字だけでよい。
import subsetFont from "subset-font";
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const src = join(import.meta.dir, "../../dev/assets/fonts");
const out = join(import.meta.dir, "../src/assets/fonts");
mkdirSync(out, { recursive: true });

// 文言ファイルにある文字 + 基本ラテン + ラテン補助/拡張A + 句読点
const text = readFileSync(join(import.meta.dir, "../src/i18n.ts"), "utf8");
const chars = new Set<string>(text);
for (let c = 0x20; c <= 0x17f; c++) chars.add(String.fromCodePoint(c));
for (const c of "–—‘’“”…•©®™→←↑↓×÷°±　、。「」『』・〜～！？：；（）％＆") chars.add(c);
const subset = [...chars].join("");

for (const [file, name] of [["Rg", "Regular"], ["Bd", "Bold"]] as const) {
  const buf = readFileSync(join(src, `LINESeedJP_OTF_${file}.otf`));
  const woff2 = await subsetFont(buf, subset, { targetFormat: "woff2" });
  writeFileSync(join(out, `LINESeedJP-${name}.woff2`), woff2);
  console.log(name, (woff2.length / 1024).toFixed(1), "KB", [...chars].length, "glyphs requested");
}
