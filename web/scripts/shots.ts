// ウィンドウの撮影画像から、タイトルバーを切り落とし、角を丸めて src/assets/shots/ に置く。
import sharp from "sharp";
const [src] = process.argv.slice(2);
for (const n of ["analyze", "queue", "history", "settings", "engine"]) {
  const img = sharp(`${src}/${n}.png`);
  const m = await img.metadata();
  const crop = { left: 4, top: 33, width: m.width! - 8, height: m.height! - 33 - 30 }; // 下の状態バーも落とす
  const w = 1100, h = Math.round((crop.height * w) / crop.width);
  const mask = Buffer.from(`<svg width="${w}" height="${h}"><rect width="${w}" height="${h}" rx="14" ry="14"/></svg>`);
  await sharp(`${src}/${n}.png`).extract(crop).resize(w, h).composite([{ input: mask, blend: "dest-in" }]).png().toFile(`src/assets/shots/${n}.png`);
  console.log(n, w, h);
}
