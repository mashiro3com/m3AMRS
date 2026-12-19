# m3AMRS 紹介ページ

Astro (静的出力) と素の CSS で作った、9 言語 (日本語 `/`、英語 `/en/`、簡体字 `/zh/`、繁體中文 `/tw/`、韓国語 `/ko/` ほか) の紹介ページと、過去の版を載せるアーカイブ (`/archive/`、`/<言語>/archive/`)。Cloudflare Pages にそのまま置けます。パッケージ管理と実行は bun です。

```sh
bun install
bun run dev        # http://localhost:4321
bun run build      # dist/ に静的ファイルを出力
bun run preview
```

## Cloudflare Pages に公開する

| 項目 | 値 |
| --- | --- |
| ルートディレクトリ | `web` |
| ビルドコマンド | `bun run build` |
| ビルド出力 | `dist` |

直接アップロードするなら、`bun run build` のあとに `bunx wrangler pages deploy dist --project-name m3AMRS` です。
`public/_headers` で、ハッシュ付きのファイルを 1 年キャッシュしています。

## 新しい版を出すとき

- `src/config.ts` の `RELEASES` の先頭に足す (トップの「ダウンロード」は先頭の版)。
- 各言語の変更点を `src/i18n.ts` の `archive.notes` に、同じ版の名前で書く。
- インストーラーは `setup/out/` にできる。Pages の 1 ファイルは 25MB までなので、Cloudflare の配布先 (`distribution.mashiro3.com`) に置く。
- 公開するドメインが決まったら、`astro.config.mjs` の `site` を直す。

## 画面写真

`src/assets/shots/` の PNG は、アプリのウィンドウを撮って、枠を切り落とし、角を丸めたもの (1100 × 791)。動画は著作権の問題がない、Blender 財団のオープンムービーなどを使うこと。

## フォント

- 見出しと本文は LINE Seed JP。元のフォント (`dev/assets/fonts/`) は大きいので、`src/i18n.ts` に出てくる文字だけに絞った woff2 を `src/assets/fonts/` に置いている。**文言を変えたら、`bun run fonts` で作り直す。**
- 簡体字・繁体字・韓国語は Noto Sans (`@fontsource-variable`)。文字の範囲ごとに分かれていて、ブラウザは使う範囲のファイルだけを読み込む (ビルドの出力には全部入る)。
