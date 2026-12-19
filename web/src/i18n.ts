// ページの文言。m3AMRS は日本語のみ。
export const LANGS = ["ja"] as const;
export type Lang = (typeof LANGS)[number];

export const NATIVE: Record<Lang, string> = { ja: "日本語" };

export const pathFor = (_l: Lang) => "/";

export interface Copy {
  title: string;
  description: string;
  nav: { features: string; light: string; needs: string; download: string; language: string; skip: string; onPage: string };
  hero: { title: string; kind: string; lead: string; primary: string; platform: string; secondary: string; shotAlt: string };
  needs: { title: string; artAlt: string; lead: string; rows: [string, string][] };
  features: { title: string; panels: { id: string; title: string; body: string; alt: string }[] };
  light: { title: string; rows: [string, string][]; note: string; shotAlt: string };
  more: { title: string; rows: [string, string][] };
  close: { title: string; lead: string; button: string; version: string; pending: string; smartscreen: string; shotAlt: string };
  archive: { link: string; title: string; lead: string; latest: string; download: string; changes: string; size: string; back: string; notes: Record<string, string[]> };
  footer: { text: string; mascotAlt: string };
}

const FOOT = "© 2026 mashiro3. All rights reserved.";

export const copy: Record<Lang, Copy> = {
  ja: {
    title: "m3AMRS | AI音楽の音質を、ローカルで整える",
    description: "AIで作った音楽の、こもり・平坦さ・ざらつきを整える Windows 用スタジオ。AI生成曲向けの修復、手動のEQやコンプ、マキシマイザー、楽器ごとの編集まで。すべてあなたのPCの中で処理します。",
    nav: { features: "機能", light: "AI機能", needs: "動作環境", download: "ダウンロード", language: "言語", skip: "本文へ移動", onPage: "ページ内" },
    hero: {
      title: "AIの音を、|整える。",
      kind: "m3 AI Music Restoration Studio",
      lead: "AI生成の曲に出がちな、こもりや平坦さを、自動で見つけて整えます。聴きながらA/B比較でき、そのまま書き出せます。処理はすべて、あなたのPCの中で行います。",
      primary: "ダウンロード",
      platform: "Windows 10 / 11 (64ビット)",
      secondary: "機能を見る",
      shotAlt: "ダークテーマの m3AMRS。波形、A/B比較、調整スライダー。",
    },
    needs: {
      title: "動作環境",
      artAlt: "m3AMRS のキャラクター",
      lead: "入れるだけで使えます。AI機能のモデルは、必要なときだけ、ボタンで取得します。",
      rows: [
        ["対応 OS", "Windows 10 / 11 (64ビット)"],
        ["インストーラー", "約 42 MB"],
        ["読み込める形式", "WAV / FLAC / MP3 など (複数のファイルを、タブで同時に開けます)"],
        ["書き出し形式", "WAV (24 / 16 bit / 32 bit float)、FLAC (24 / 16 bit)"],
        ["AI機能のモデル", "ステム分離は約 90〜170 MB。ステムタブのボタンで、公開モデルを取得します"],
        ["GPU", "GPU があれば自動で使い (DirectML)、なければ CPU で動きます"],
        ["アンインストール", "設定を残すか消すか、選べます"],
      ],
    },
    features: {
      title: "ひとつずつ、見てみる。",
      panels: [
        { id: "analyze", title: "聴きながら、整える", body: "明瞭感、密度、空気感、奥行き、アタック、質感。6つの項目を、スライダーでかけ具合を決められます。原音(A)と修復後(B)を、再生したまま切り替えて比べられます。", alt: "調整タブ。波形と、6つの調整スライダー" },
        { id: "queue", title: "手動のエフェクトも、本格的に", body: "8バンドのパラメトリックEQは、Pro-Q のようにノードをドラッグして操作できます。コンプレッサー、サチュレーター、エンハンサー、ステレオ操作、音圧を上げるマキシマイザーも、ひとつのタブにまとまっています。", alt: "エフェクトタブ。大きなEQ画面とノード" },
        { id: "history", title: "楽器ごとに、分けて編集", body: "AIでドラム・ベース・ボーカル・その他に分けて、音量やミュート、ソロ、エフェクトの量を、楽器ごとに変えられます。GPUがあれば、数秒で分離できます。", alt: "ステムタブ。楽器ごとの音量とエフェクト量" },
        { id: "settings", title: "細かいところまで", body: "出力デバイス、書き出し形式、書き出しの音量は、ドロップダウンで選べます。ファイルは、タブで何曲でも同時に開けます。", alt: "設定の画面" },
      ],
    },
    light: {
      title: "AI機能は、必要なときだけ。",
      rows: [
        ["ステム分離", "HT-Demucs (公開モデル)。ボタンひとつで取得し、ハッシュで検証します"],
        ["高域の補完", "公開されている ONNX モデルを、設定で指定して使えます (実験的)"],
        ["GPU の自動選択", "CUDA、DirectML、CPU の順に試し、使えるものを自動で選びます"],
        ["通信", "モデルを取得するときだけです。音声ファイルは、外へ送りません"],
      ],
      note: "モデルごとにライセンスが異なります。取得の前に表示される内容を、確認してください。",
      shotAlt: "解析タブ。スペクトルと、音量の指標。",
    },
    more: {
      title: "ほかにも",
      rows: [
        ["自動の提案", "曲を解析して、おすすめの調整を出します。参照曲を指定すると、その曲に寄せます。"],
        ["プリセット", "設定を保存して、読み込めます。エフェクトの設定も含まれます。"],
        ["ループ範囲", "Shift+ドラッグで、気になる部分だけを繰り返し聴けます。"],
        ["低域のモノ化", "90 Hz 以下のサイドを切って、低音を安定させます。"],
        ["音圧と安全", "目標の LUFS まで上げ、True Peak リミッターでピークを抑えます。"],
        ["長い曲も", "8 分を超える曲は、区切って処理します。"],
      ],
    },
    close: {
      title: "ダウンロード",
      lead: "Windows 10 / 11 用。",
      button: "Windows 版をダウンロード",
      version: "バージョン",
      pending: "配布ページは準備中です。",
      smartscreen: "署名をしていないため、初回の起動で Windows の SmartScreen が警告を出すことがあります。",
      shotAlt: "ステムタブの画面。",
    },
    archive: {
      link: "過去のバージョン",
      title: "アーカイブ",
      lead: "m3AMRS のこれまでの版です。",
      latest: "最新",
      download: "ダウンロード",
      changes: "変更点",
      size: "サイズ",
      back: "← トップへ戻る",
      notes: { "0.1.0": ["最初のバージョンです。"] },
    },
    footer: { text: FOOT, mascotAlt: "m3AMRS のキャラクター" },
  },
};

export const archivePathFor = (l: Lang) => pathFor(l) + "archive/";
export const htmlLang = (l: Lang) => l;
