import sharp from "sharp";
const bg = sharp({ create: { width: 1200, height: 630, channels: 4, background: "#150e1a" } });
const shot = await sharp("src/assets/shots/queue.png").resize(760).toBuffer();
const icon = await sharp("public/icon.png").resize(96).toBuffer();
const text = Buffer.from(`<svg width="1200" height="630"><style>text{font-family:'Yu Gothic UI','Meiryo',sans-serif;fill:#f3eaf8}</style>
<text x="64" y="330" font-size="64" font-weight="700">m3AMRS</text>
<text x="64" y="388" font-size="26" style="fill:#c9a8e0">AI音楽の音質を、ローカルで整える</text></svg>`);
await bg.composite([{ input: shot, left: 400, top: 110 }, { input: icon, left: 64, top: 190 }, { input: text }]).png().toFile("public/og.png");
