# AI Music Restoration Studio — SPEC.md

- 仕様バージョン: 1.0 / 2026-12-19
- 対象: Suno等で生成した完成済みステレオ音源のローカル音質改善
- 実装言語: Rust、GUI: GPUI、主対象OS: Windows x64
- 仮称: RE:SONANCE（製品名は未確定）
- 本書はCodexへの実装指示書。以下の数値は設計初期値・検収目標であり、実測結果ではない。

## 1. 製品目標

AI生成音楽で生じることのある中低域の混濁、薄い質感、不明瞭なアタック、過度に均質な音像、高域の欠損や人工的なザラつき、空間の平坦さを、完成済み2mixを入力として改善する。音圧を上げるだけのマスタリングとは区別し、同じ聴感音量で比較したときの明瞭度、密度、空気感、奥行きを優先する。

音源がAI生成か否かは判定しない。これらの特徴はAI生成音楽に限らず発生し、すべてのSuno音源に存在するわけでもない。失われた原音の厳密な復元は保証できない。補完成分は推定・合成である。

### 1.1 対象機能

| ID | モジュール | 目的 |
|---|---|---|
| C | Clarity | 中低域の濁りと狭帯域共鳴の抑制 |
| N | Density | 音の厚み・低中域の倍音補完 |
| A | Air | 高域・微細な倍音・息遣いの改善 |
| D | Depth | ステレオ音場、初期反射、奥行き |
| P | Punch | トランジェントの強調 |
| T | Texture | 音の輪郭・質感を帯域選択的に補完 |

### 1.2 非目標

- 楽曲生成、DAW、VSTホスト、ステム分離、クラウドアップロードは初版対象外。
- 強制的なラウドネス最大化、ノイズを足して空気感を装うこと、常時ステレオ拡張は行わない。
- 学習モデルが未確定の段階ではAI高域復元済みと称さない。
- 最初のリリースはCPUのみで成立させ、GPUはGPUI描画以外には必須としない。

## 2. 要件・UX

- WAV / FLAC / MP3の入力、モノラル・ステレオに対応。AAC/M4Aは任意拡張。
- WAV 24-bit PCM（既定）、16-bit PCM、32-bit float出力。FLAC 16/24-bitはPhase 3で追加。
- サンプルレートは44.1/48/88.2/96 kHzをネイティブ処理。その他は48 kHzへ変換、入力情報をUI表示。マルチチャンネルは明示的に拒否。
- 原音を変更しない。出力先は別ファイル。上書きは確認必須。
- 再生・停止・シーク・範囲ループ・音量・A/B比較・差分試聴・モノ互換確認。
- 6モジュール個別オン/オフ、Amount 0–100、Auto Analyze、プリセット、詳細設定、Undo/Redo。
- レベルマッチ付きA/Bが既定。修復前後のLUFS、True Peak、LRA、ステレオ相関、波形、周波数スペクトルを表示。
- ネット接続不要。入力音源、パス、解析情報を外部送信しない。
- 読み込み・解析・書き出しは非同期、キャンセル可能。失敗しても原音と現在の設定を保持する。
- 初版の扱う音源上限: 20分、2ch、96kHz、デコード済みメモリ予算1 GiB。実際にはメモリ予算・RIFF上限もチェック。長尺対応は後述。

## 3. DSP設計方針

### 3.1 記号

- x[n]: 正規化PCM、通常 -1..1。内部浮動小数点では一時的に範囲外を許容。
- Fs: エンジンのサンプルレート。fN = Fs/2。
- A(d) = 10^(d/20): dBから振幅への変換。
- d(a) = 20 log10(max(abs(a), 1e-9))。
- E(P) = 10 log10(max(P, 1e-18)): パワーdB。
- clamp(x,l,h) = min(max(x,l),h)。
- s = Amount/100、範囲0..1。各モジュールはs=0か無効時に等価なユニティ処理。
- LP、HP、BP: ローパス、ハイパス、バンドパス。
- α(τ,F) = exp(-1/(τF))。τは秒、Fは更新周波数。
- 平滑器: y[n] = α y[n-1] + (1-α)x[n]。
- attack/releaseは対象の増減方向によって別のαを使用。
- M=(L+R)/2、S=(L-R)/2、L=M+S、R=M-S。

### 3.2 信号経路

```mermaid
flowchart TD
    I[Decode / sanitize] --> G[Input gain]
    G --> C[Clarity: STFT spectral shaper]
    C --> P[Punch: multiband envelope]
    P --> N[Density: low-mid harmonics]
    N --> T[Texture: mid presence harmonics]
    T --> A[Air: shelf / HF synthesis]
    A --> D[Depth: M/S / early reflections]
    D --> O[Output trim / true-peak limiter]
    O --> R[Preview / Export]
    I --> F[Analysis worker]
    F --> U[Auto parameter proposal]
    U --> C
    U --> P
    U --> N
    U --> T
    U --> A
    U --> D
```

処理順を固定し、解析は基本的に原音から行う。Clarityで先に濁りを除き、Punchで立ち上がりを整え、倍音の付加を後段に置く。Depthでの残響による再混濁を抑え、最終ピーク処理のみ共通化する。モジュールの組み替えは初版では不要。

- DSP内部: planar f32、係数計算・集計・窓の正規化にf64利用可。I/O境界のみinterleaved。
- 固定処理量は1ブロック256フレーム。STFT・SRCなどは専用FIFOで任意長を受理。
- 各フィルタはチャンネル別の状態を持つが、動的ゲインの検出は原則ステレオリンク。
- サンプルレートに依存する値は秒・Hzから変換。f >= 0.9 fN のフィルタは無効化または安全に再設定する。
- NaN/Inf入力は0に置換して警告・カウント。制御値は有限性と範囲を検証。
- 1e-15未満のIIR内部状態を0にする等によりデノーマル性能劣化を防止。
- DSP状態の生成、FFT計画、係数設計、バッファ再確保はコールバック外。
- 入力ゲインは既定0 dB、クリップ防止上必要なら静的減衰（自動値を表示）。出力は後段で補正。
- 完全バイパスでは元PCMと一致する経路を設ける（SRC、音量調整、出力形式変換を除く）。

### 3.3 基盤プリミティブ

- EQ: RBJ系biquad。ピーキングEQのA=10^(gain_db/40)、ω=2πf/Fs、α=sin(ω)/(2Q)。
  - b0=1+αA, b1=-2cos(ω), b2=1-αA
  - a0=1+α/A, a1=-2cos(ω), a2=1-α/A
  - すべてa0で除算し、DF1又はDF2Tで処理。
- HP/LP、shelfは検証済み係数設計を使用。シェルフの勾配は原則S=1。
- 帯域の信号を独立に加工する場合は、dry + filtered_delta方式を基本とし、フィルタを単に足すことでクロスオーバーの周波数特性を崩さない。
- マルチバンドで完全分割が必要な場合は位相補償済みLR4等を実装し、ユニティ再結合テストを必須とする。
- 非線形処理は共有の4xオーバーサンプリング基盤を使用（2xプレビューは任意、既定は書き出しと同品質）。
  - 2段の2x補間/デシメーション用対称FIR（Kaiser等、passband ripple <= 0.1 dB、stopband attenuation目標80 dB以上）。
  - 通過域は元のNyquistの0.85倍までを優先し、Nyquist付近は自然に減衰。フィルタ長は測定から確定。
  - 非線形wetに対応するlinear wetを同じOS経路で処理して差分を取る。dry側をFIR遅延に合わせる。
  - 遅延はフレーム単位で算出・実測し、分数サンプルがある場合は設計で整数化または補間。
- パラメータは20–50 msで平滑化。オン/オフは20 ms以上のクロスフェード。フィルタ係数の急変更は避け、範囲外の不安定な補間をしない。

## 4. Clarity — 適応型スペクトル共鳴抑制

### 4.1 方針

広帯域EQと、STFTで局所的な共鳴だけを弱める処理を併用。中低域を削り続けるのではなく、時間・周波数で変動する濁りに応じて作用させる。

### 4.2 アルゴリズム

- Fs=44.1/48kHzではN=2048、hop H=N/4=512。88.2/96kHzではN=4096、H=1024。約43–46ms窓。
- 周期Hann w0[n]=0.5-0.5cos(2πn/N)、分析/合成に sqrt(w0) を用いる。
- Xc[t,k]=RFFT(w[n] xc[tH+n])。L/R共通検出: P[t,k]=(abs(XL)^2+abs(XR)^2)/2。
- p[t,k]=10log10(max(P[t,k],eps))。絶対レベルのgate用には窓ゲイン・FFTサイズで正規化した別のband RMSを用いる。
- B[t,k]=近傍binのpの中央値または対数周波数上の平滑ベースライン。中心±1binを除外、概ね±1/3 octave（最低±3bin）。低周波では周波数分解能不足のため広帯域EQに任せる。
- excess = max(0, p-B-threshold_db)。
- target_reduction_db = -s * min(max_reduction_db, strength * excess) * W(f) * gate(t)。
- W(f)は150–5000Hzに限定した滑らかな重み。250–900Hzを最重点、2–5kHzは最大でも半分程度。
- 時間方向にattack/release平滑化、周波数方向に隣接3binの平滑化。gain = A(reduction_db) を複素スペクトルに乗算する。
- IFFTの1/Nスケーリングを明示。OLA時にsum(w_analysis*w_synthesis)で正規化し、先頭・末尾はzero padと実際の窓重なりの分母を用いる。分母0は0。元尺にtrim。
- 併用する広帯域dynamic bell: Fc=320Hz、Q=0.8、最大-2.5dB * s、参照に対する帯域過剰量または低中域比で駆動。適応型抑制と合わせて最大-6dB以下。
- 弱音・無音時は処理を徐々に解除。主旋律の持続音やボーカルフォルマントを共鳴と誤認しないよう、瞬間ピークのみで強く削らない。

| パラメータ | 既定 | 範囲 |
|---|---:|---:|
| Amount | 40 | 0–100 |
| threshold | 5 dB | 3–12 dB |
| strength | 0.5 | 0.1–1.0 |
| max reduction | 4 dB | 0–6 dB |
| attack / release | 25 / 130 ms | 10–80 / 60–300 ms |
| mud Fc / Q | 320Hz / 0.8 | 180–600Hz / 0.5–2 |

検収: 指定された400Hz共鳴の減少を確認し、近傍以外の帯域変化を制限。WOLA unity/nullテスト必須。狭帯域の減衰量は入力の実際のexcessに依存。

## 5. Density — 低中域の厚み再構築

狙いは低域を盛ることではなく、キック・ベース・コードの質感と知覚的密度を増すこと。

1. u=BP(x,70–450Hz)（HP/LPの直列、特性を測定）。
2. 4x OS上で q=tanh(drive*u)/drive、drive→0ではq=u。
3. delta=q-u。DC除去後、補完帯域120–1250Hzに限定。
4. x_out=aligned_dry + mix*s*delta。補完成分のRMSを監視し、対象帯域RMSに対して既定-18dB、最大-12dB以下に制限。
5. deltaが主に減衰方向に働く場合もあるため、必要に応じ原信号帯域の最小限の静的補正を許可する。強制メイクアップはしない。
6. 任意のsub support: 70–110Hzのbell +0〜1.5dB、原音の低域レベルが少なく、位相相関が十分な場合のみ。既定OFF。不存在の基音・サブベースは生成しない。
7. オプションのparallel compression: 低中域のみ、soft knee 6dB、ratio最大1.5:1、attack 25ms、release 140ms、wet最大10%。既定OFF。

| 項目 | 既定 | 範囲 |
|---|---:|---:|
| Amount | 25 | 0–100 |
| drive | 2.0 | 1–5 |
| mix | 0.10 | 0–0.25 |
| delta RMS cap | -18 dB | -24〜-12 dB |

検収: 低域トーンの倍音・IMDを測定し、音量一致で厚みが改善することを聴取評価する。すでに低域が多い曲ではAutoで抑制。

## 6. Air — 空気感・高域情報補完（最重要）

### 6.1 仕様

単一の高域EQではなく、次の三機構を独立して制御する。

- Air Shelf: 既存の12kHz以上の繊細な成分を持ち上げる。
- Harmonic Air: 低い帯域から新しい高域倍音を合成する。
- HF Protection: ザラつき・ハイハット・歯擦音の過剰強調を抑制。

### 6.2 Air Shelf

高域shelf Fc=11.5kHz、S=0.7–1.0、gain=2.0dB*s、上限4dB。
Nyquistに近い場合はFcをmin(11.5kHz,0.7fN)とし、利用帯域が狭い場合は弱める。
既存の高域が少ないだけで極端にboostしない。原音に高域が欠損した場合はsynthesisを優先。

### 6.3 Harmonic Air（CPU）

- donor信号 u=BP(x,3.5–8.5kHz)。カットオフが推定される場合はdonor上端をcutoff以下に制限。
- 4x OS領域で z=softclip(u * drive)/drive - u。偶数倍音が必要な場合、v=u^2-EMA(u^2)、zに小さなvを混合（係数0–0.15、既定0.05）。DC除去必須。
- softclipはtanh。補完成分 h=BP(z, Fc_lo, Fc_hi)。
  - Fc_lo=9.5kHz、既定Fc_hi=min(18kHz,0.88fN)。
  - cutoff検出時は補完下端をcutoff近傍へ滑らかに移動可能。ただし8–12kHzの範囲に制限。
  - 上下端が接近した場合は無効化。存在しない高域を全て生成するとはみなさない。
- hを原音の短時間donor energyに追従させる。RMS時定数50ms、hのRMSはdonor RMSの-24dBを目標、最大-15dBまで。入力が静かなら補完も静かになる。
- 実際の補完ゲイン g=min(1,A(cap_db)*rms(u)/max(rms(h),eps))。増幅し続けず、gate・mixと併用。
- output=Shelf(aligned_dry)+s*mix*g*gate*h。追加高域を大きくし過ぎない。
- donorが疎な場合、無理に高域を合成しない。ホワイトノイズ等の挿入は初版では禁止。

### 6.4 HF Protection

5–10kHzと10–18kHzの短時間RMS、および高域spectral flatnessと急激なfluxを評価。

ratio_db=E(P_5_10)-E(P_1_5)
flatness=exp(mean(log(P+eps)))/mean(P+eps)

- 解析で高域ノイズや歯擦音の疑いがある場合、追加Shelf/Harmonic Airゲインを最大-6dBまで弱める。
- ratioの初期閾値 -6dB、flatness>0.6かつHF flux大の場合に保守的にgateを下げる。楽器種別の確定判定ではない。
- attack 5ms、release 100ms。必要なら別途ダイナミックde-esser（5–9kHz、最大-2dB）を詳細設定で有効化。
- 解析で元の高域エネルギーが十分な場合、Air Shelfのみ、またはAir=0を提案。

| 項目 | 既定 | 範囲 |
|---|---:|---:|
| Amount | 35 | 0–100 |
| Shelf boost (最大時) | 2.0 dB | 0–4 dB |
| Shelf Fc | 11.5kHz | 9–15kHz |
| harmonic drive | 3.0 | 1–6 |
| harmonic mix | 0.15 | 0–0.35 |
| harmonic RMS cap | -24dB | -32〜-15dB |
| protection | ON | ON/OFF |

検収: 12kHz LPを掛けた試験音源で高域の増加を測定し、静音時にノイズフロアを上げない。元の高域が正常な曲に対し、余計な刺さり・エイリアスが発生しないことを確認。合成高域は推定値であり、原信号との差を完全に埋めることを目標にしない。

## 7. Depth — 空間・奥行き・初期反射

### 7.1 帯域別M/S

S_out=S + (w_lo-1)*LP(S,150Hz)+(w_hi-1)*HP(S,2.5kHz)。
Mは維持。必要に応じ、400–900Hz Sideの過剰成分のみbell -1dB以内。
幅w=1+s*(w_target-1)。低域w_target既定0.85、高域1.12。高域Sideが強い原音では拡張しない。
モノ入力は既定で出力もモノ、ステレオ化オプションは明示的に有効化する場合のみ。

### 7.2 Micro Ambience

長いリバーブでごまかさず、短い初期反射と微細な残響で距離感を補う。

- 反射の励振信号 u=LP(HP(M,300Hz),9kHz)。
- 反射tapの例: L=[(11ms,+0.53),(23ms,-0.28),(41ms,+0.19)]、R=[(15ms,+0.49),(31ms,-0.31),(47ms,+0.20)]。係数は合計絶対値<=1に正規化。
- tap位置はFs換算。補間は固定delayの丸めで可変にしない。
- tap出力を短いオールパス拡散器または有限FIRで密度補完。尾は最大150ms、初期版では安定性を優先して有限FIR。
- y_c=aligned_dry_c + s*wet*reflection_c。既定wet=0.025、最大0.05。反射RMSはdry RMSより-26dB以下を推奨。
- 既存残響が多い音源、位相相関の悪い音源ではAutoでwet=0にする。
- 低相関・負相関判定: 400ms窓 ρ=sum(LR)/sqrt(sum(L²)*sum(R²)+eps)。入力ρ<0.1なら追加幅抑制、処理後ρが入力を0.15以上悪化する場合、追加幅とwetを縮小。無音窓は評価しない。
- Mおよびモノダウンミックスの変化を監視し、コムフィルタが顕著なら反射のwetを減らす。

| 項目 | 既定 | 範囲 |
|---|---:|---:|
| Amount | 20 | 0–100 |
| low width target | 85% | 70–100% |
| high width target | 112% | 90–125% |
| reflection wet | 2.5% | 0–5% |
| tail | 100ms | 50–150ms |

検収: モノ互換、低域相関、ノッチの発生を試験。相関のみを音質指標としないこと。人工的な左右遅延・Haas拡張だけで広げない。

## 8. Punch — トランジェント強調

バンド検出によるエンベロープ差分を用いる。主にキック/スネア/打楽器の立ち上がりを強調し、サステインを過度に削らない。

- 検出帯域: 45–180Hz（kick）、180Hz–2kHz（body）、2–7kHz（attack）。
- 検出包絡の入力 v[n]=sqrt((uL²+uR²)/2)。
- ef=EMA(v, attack 2ms, release 30ms)、es=EMA(v, attack 20ms, release 120ms)。
- td=20log10((ef+eps)/(es+eps))。
- g_db=s*clamp((td-threshold_db)*0.35,0,max_boost_db)*gate。
- g_dbをattack 2ms/release 60msで平滑。
- 出力はdry+Σ BP_b(x)*(A(g_db,b)-1)。全バンド同時に強く反応した場合は合計ゲインを制限。
- 各BPの位相を確認し、dryとの加算による不自然なピーク・ノッチを検証する。
- 任意のsustain減衰は最大-1dB、既定0。
- 強くクリッピングされた原音では、先にゲインを確保し、追加Punchも抑制する。クリッピング消失部分はトランジェント処理だけでは復元不可。

| 項目 | 既定 | 範囲 |
|---|---:|---:|
| Amount | 30 | 0–100 |
| threshold | 2dB | 0–6dB |
| max boost | 2.5dB | 0–4dB |
| release | 60ms | 25–150ms |

検収: インパルス・ドラム試験音源のアタック相対レベルを測定。定常サイン波・静音時に不必要なゲイン変動を抑える。

## 9. Texture — 中高域の質感補完

Densityは低中域の厚み、Airは高域の空気感、Textureは700Hz–5kHz付近の存在感と質感を担当。帯域の重複は合計制御で管理。

- u=BP(x,650–2500Hz)。
- 4x OS非線形: z=tanh(drive*u)/drive-u + β*(u²-EMA(u²))。
- βは既定0.025、範囲0–0.10。DC除去後、BP(z,1.2–5.5kHz)。
- output=aligned_dry+s*mix*limited_delta。
- 追加deltaのRMS上限は元の対象帯域の-22dB、最大-15dB。
- 2–5kHzの過剰エネルギーを検出したらmixを自動縮小。Clarityによる抑制を無制限に打ち消さない。
- ノイズ、人工的なクリック、粒状音を常時合成しない。
- 任意: presence bell Fc=3kHz、Q=0.7、+0〜1dB、既定OFF。

| 項目 | 既定 | 範囲 |
|---|---:|---:|
| Amount | 25 | 0–100 |
| drive | 2.0 | 1–4 |
| mix | 0.10 | 0–0.20 |
| delta cap | -22dB | -30〜-15dB |

## 10. 出力処理・レベルマッチ

### 10.1 True Peak対策

- ステレオリンク、4xオーバーサンプリングによるピーク推定、lookahead 5ms、release 80ms。
- ceiling=-1.0dBTP（設定範囲-3〜-0.3dBTP）、内部推定の安全余裕0.2dB。
- lookahead内の補間ピークpに対し、要求gain=min(1,A(ceiling-0.2)/max(p,eps))。
- gain下降は必要時に上限以下へ即時決定し、先読み区間で滑らかに落とす。上昇をrelease平滑し、要求上限を超えないようにする。
- 4x補間フィルタの遅延を含む。単純なsample clipをリミッターとしない。
- 書き出し時は最終レート・最終PCMで測定を再実行。超過した場合は全体減衰して再量子化、再測定。数値は0.1dBTP以内の測定許容差を設定。
- limiterの減衰量が3dBを継続して超える場合、警告と出力trimの減衰を提案。

### 10.2 ラウドネス

- ebur128のIntegrated LUFS / Short-Term / LRA / true_peakを使用。
- Match source（既定）: target=原音LUFS、別途手動目標も可（例 -14 LUFS）。無音やゲート未成立の場合は正規化をスキップ。
- 修復処理後・limiter前の測定からtrim=target-current、最大±6dBに制限。limiter後の実測が目標と異なる場合は許容し、ピーク制限を優先する。
- プレビューA/B: 原音と修復音のLUFSを事前測定した静的ゲインで一致させる（±0.3LU目標）。修復処理の変更後は背景で再測定し、音量更新は300ms以上で平滑。
- A/Bレベルマッチはモニターだけに適用し、出力設定とは分離する。
- Difference: 遅延・レートを補償した未レベルマッチのdryとwetの差分。安全な固定減衰とモニター用ピーク保護。差分は追加/除去された成分の確認向け。

### 10.3 量子化・書き出し

- ソースと異なる出力レートを指定した場合は高品質SRCを適用し、True Peak評価をやり直す。
- 整数PCMのLSB=2^(-(bits-1))。TPDF dither=(U1-U2)*LSBを最終量子化直前に1回加算。floatには不要。無音素材では必要に応じdither OFF。
- FLACは量子化済みPCMをlossless圧縮。デコードしてPCMが一致することを検証。
- RIFFサイズ上限を事前チェック。超える場合は明示的エラー（RF64実装までは拒否）。
- 同一ディレクトリ内の一時ファイルに書き、正常終了・検証後にatomic rename相当を行う。Windowsの既存ファイル置換は明示的同意と対応APIを使用。
- WAV埋め込みタグの完全保存は初版では保証しない。保持される項目を明記。
- 尺は原音を維持（最終リバーブtailは既定trim）。任意のtail保持は後日追加。

## 11. 自動解析と調整提案

### 11.1 解析結果

- 全長の音源情報、sample peak、true peak、LUFS-I/S、LRA、クリッピング疑い（連続上限サンプル）、DC offset。
- STFTから1/3octave周波数バンドパワー。窓補正を行い、DC/Nyquist以外の片側FFTパワーを2倍する。
- Band RMS: 各帯域で線形パワーを積算してからdB化。窓ごとに算出し、活動区間のmedian/percentileを保存。
- Activity gate: フレームRMSが最大フレームから-45dB以内かつ絶対-65dBFS以上。無音を基準から除外。ITU loudness gateとは別物。
- low-mid 200–500Hz / body 500–1500Hz / presence 2–5kHz / HF 8–12kHz / Air 12–min(19kHz,0.9fN)。
- mid_ratio=E(P_200_500)-E(P_500_2000)、presence_ratio=E(P_2k_5k)-E(P_500_2k)、air_ratio=E(P_12k_19k)-E(P_2k_8k)。帯域幅が異なるため固定閾値は実素材で調整する。
- spectral flatness、centroid、rolloff 95%、flux、crest factor（400ms窓peak/RMS）、M/Sエネルギー比、短時間相関分布。
- cutoff推定: 6–19kHzを1/6octave平滑。活動区間の多数で隣接帯域の急落が12dB以上、上側の持続的な低エネルギーが確認できる場合のみ候補とする。必要最低持続60%。自然なスペクトル傾斜と区別できない場合はunknown。
- 残響量のproxy: transient後のエネルギー減衰、低flux・持続成分比、Sideエネルギー。2mixでRT60を確定推定しない。

### 11.2 提案ロジック（ルールベース）

- referenceをロードした場合、活動区間の帯域比、crest、相関を比較。ジャンル・音作りの差に注意し、全帯域の完全追従は禁止。
- referenceなしでは診断結果の信頼度を低めにし、控えめな値を提案。
- normalized excess deficit は各特徴の差を6–10dB程度のスケールで正規化し0..1にclamp。閾値とスケールは外部json設定化、初期値は検証用。
- referenceがある場合の比率比較は同等のラウドネス条件・サンプルレートに揃える。
- 出力候補の例:

| モジュール | スコア | 提案Amount範囲 |
|---|---|---:|
| Clarity | 中低域過剰 + 局所共鳴占有率 | 0–60 |
| Density | low-mid不足、クリップ/低域過剰時は抑制 | 0–35 |
| Air | 高域不足 + cutoff信頼度 - HFノイズ疑い | 0–55 |
| Depth | Side不足かつmono互換良好。残響疑いで抑制 | 0–30 |
| Punch | 活動区間のcrest/flux不足。過圧縮・クリップ時は抑制 | 0–40 |
| Texture | presence不足。共鳴/歯擦音で抑制 | 0–35 |

- 具体的な暫定コード: amount_i=round(max_i*clamp(deficit_i,0,1)*confidence_i*(1-risk_i))。
- 楽曲全体の静的提案を作成し、フレームごとの動的処理は各DSPが担当する。
- 入力がすでに良好なら0を提案できること。無音、異常データ、短すぎる素材はAutoを実施しない（例: 活動音声2秒未満）。
- 解析結果・設定変更理由（例: 「300Hz付近の相対エネルギーが参照より高い」）と信頼度をUI表示。「AI品質スコア」のような真偽不明な一律評価はしない。
- Auto Analyzeはユーザーが提案を適用するまで既存設定を変更しない。Undoで復元可能。

## 12. Rustワークスペース構成

```
workspace/
  Cargo.toml
  Cargo.lock
  rust-toolchain.toml
  crates/
    restore-core/       # AudioBuffer, Params, error, time/frame型
    restore-dsp/        # filters, stft, oversampling, modules, limiter
    restore-analysis/   # FFT features, ebur128, auto suggestions
    restore-io/         # decode, resampling, wav/flac export
    restore-engine/     # playback, commands, worker, transport, cache
    restore-ai/         # optional; ONNX adapter and manifest
    restore-ui/         # GPUI views, state, visualizations
  apps/
    desktop/            # Windows entry point
    cli/                # headless batch/test
  fixtures/             # synthetic, licensed test samples only
  tests/
  docs/
  .github/workflows/
```

依存方向: core ← dsp / analysis / io / ai ← engine ← desktop/UI。CLIはcore/dsp/analysis/ioを使い、GPUIとCPALに依存しない。AIはデフォルト機能に含めない。dspはファイル・スレッド・UI・ONNXに依存しない。

### 12.1 主要インターフェース案

```rust
pub struct AudioSpec {
    pub sample_rate: u32,
    pub channels: u16,
}
pub struct StereoBlock<'a> {
    pub left: &'a mut [f32],
    pub right: Option<&'a mut [f32]>,
}
pub trait Processor: Send {
    fn prepare(&mut self, spec: AudioSpec, max_block: usize) -> Result<(), DspError>;
    fn latency_frames(&self) -> usize;
    fn reset(&mut self);
    fn set_params(&mut self, p: &ValidatedParams);
    fn process(&mut self, block: StereoBlock<'_>);
}
```

このAPIはプロジェクトの独自traitで、外部クレートの実APIではない。prepareは非RT、set_paramsは検証済みパラメータのみ・割当なし、processは割当なしを保証。固定長の入出力にSTFTの遅延を内部保持する。flushはエンジン側から必要量のゼロを送り、遅延補正済みフレームのみ採用する。

```rust
#[derive(Clone, Copy)]
pub struct Amounts {
    pub clarity: f32,
    pub density: f32,
    pub air: f32,
    pub depth: f32,
    pub punch: f32,
    pub texture: f32,
}
pub struct ParamSnapshot {
    pub revision: u64,
    pub amounts: Amounts,
    // enabled flags, advanced settings, output settings
}
```

ParamSnapshotはserdeによる永続化と別に、エンジンへ固定サイズのCopy可能な検証済み構造を渡す。AudioDocumentはsource metadataとArcによる読み取り専用PCM/波形キャッシュを保持。Project stateは音源パス、設定、範囲、UI設定を保存（原音を埋め込まない）。

## 13. 依存ライブラリ・Windows互換性

2026-12-19に公式サイトとdocs.rsで確認できた候補。検索キャッシュの時点差があるため、以下は確認できた具体的なバージョンを採用候補とするもので、すべてが最新であることを保証しない。Windows実機でのコンパイル・機能組み合わせは未検証。

| Crate | 固定候補 | 用途・注意 |
|---|---|---|
| gpui | =0.3.0 | UI、Entity/Render等。pre-1.0のため旧APIを流用しない |
| gpui_platform | =0.3.0 | Windowsネイティブbackend、application() |
| cpal | =0.18.2 | WASAPI、デバイス列挙、出力stream |
| symphonia | =0.6.1 | WAV/FLAC/MP3デコード。形式featureを明示 |
| hound | =3.5.1 | PCM/float WAV encoder |
| flacenc | =0.5.1 | Rust FLAC encoder、任意feature |
| rustfft | =6.4.1 | FFT plan、SIMD |
| realfft | =3.5.1 | RFFT/IRFFT、scratch再利用、逆変換正規化 |
| biquad | =0.6.0 | DF1/DF2T、フィルタ |
| rubato | =5.0.0 | SRC。adapterベースAPI、遅延を考慮 |
| ringbuf | =0.6.0 | lock-free SPSC、producer/consumer |
| ebur128 | =0.1.11 | LUFS、LRA、True Peak測定 |
| rfd | =0.17.2 | ファイルダイアログ |
| ort | =2.0.0-rc.15 | 任意。ONNX Runtime 1.31向けRC、CPU/CUDA/DirectMLの検証が必要 |

補助依存はserde 1系、serde_json 1系、thiserror 2系、tracing 0.1系、rayon 1系（曲単位など独立処理のみ）、criterion 0.8系（ベンチ）。これらのパッチの最新性は未確認。不要なクレートは追加しない。CLI引数は最小限の標準ライブラリ又はclap。

### 13.1 実装開始時の必須スパイク

1. Windows 11 x64、Visual Studio Build ToolsのC++ workloadとWindows 10/11 SDK、Rust stable MSVC toolchainをインストール。Windows 10は拡張対象（実機検証後に対応表明）。
2. Rust stableの実バージョンを記録し、rust-toolchain.tomlで固定。GPUIは最新stable追従方針で、固定MSRV保証を前提にしない。
3. 小規模なGPUIアプリをgpui_platform::application()で起動し、ウィンドウ・日本語・DPI・再描画、描画APIを確認。Windows用gpui_platformにはLinux/macOS用featureを追加しない。
4. CPALで既定WASAPIデバイスとf32/i16等の実際のSampleFormatに対応し、連続音を再生。デバイス切断の復旧確認。
5. Symphonia 0.6.1の現行format/decoder/audio buffer APIで3形式の読み込み。rubatoのprocess_into_buffer、input_frames_next、output_delay、adapter型を小実装で確認。
6. cargo check --workspace、cargo test --workspace、cargo tree -d、cargo metadata、release buildを実行。不整合がある場合はCargo.lockを保持して候補版を調整し、変更理由を記録。
7. crates.ioのfeature一覧・ライセンス・既知の脆弱性を確認。全依存を固定したCargo.lockをコミットし、CIを--lockedで実行。必須ライブラリのビルド失敗を隠して進めない。
8. ONNXは別featureで後日スパイク。モデルなしの通常ビルドでDLLの取得・インストールが起きないことを確認。

GPUIはWindowsの描画バックエンドを使うため、アプリに独立したwgpu描画基盤を二重に導入しない。必要なカスタム描画はGPUIの現行canvas/paint APIをスパイクで確定する。gpui-componentはバージョン整合・描画品質を確認してから必要時に追加する。

## 14. リアルタイムオーディオ設計

### 14.1 スレッド

- UI/main: GPUI状態管理・入力・描画。デコードやFFT全長解析を直接行わない。
- Playback DSP worker: 固定ブロックでdry/wet処理、出力SRC、クロスフェード、リングバッファへ出力。
- CPAL callback: リングからフレームを読み、デバイス形式変換と出力のみ。DSPは実行しない。
- Analysis worker: 楽曲全体の統計・waveform/FFTキャッシュ作成。
- Export worker: 設定スナップショットを使った独立DSP状態・書き出し。
- Optional AI worker: ONNX、CPU/GPU推論。コールバックとは完全分離。

### 14.2 バッファ、制御

- デコード済みPCMはimmutable Arcで参照。入力全長のwetコピーを常駐させない。
- SPSCリング: 要素をステレオフレーム等とし、左右の欠落防止。初期capacity 16384 frames、通常target fill 2048–4096 frames、デバイス仕様に合わせ調整。
- Windowsの出力周波数・サンプル形式はCPALのsupported/default configから取得。Fsが異なればworkerでSRC。永続的にズレないようframe indexを変換し、SRC delayも補正。
- callbackの禁止事項: Mutex、割当/再割当、ログ、FS/ネットワーク、await、FFTs、GPUI呼び出し、重いArcの最終drop。
- callbackはアンダーラン時に残りを0で埋め、AtomicU64カウンタ更新。worker側で復旧・短いfade-in。反復時はバッファ調整を提示。
- 通常コマンドは固定サイズSPSC（play/pause/seek/loop/params）。スナップショットは連番。UI連続操作はcoalesceし最新値を保持。stop/seekは失わない別制御経路を用意。
- AtomicU64のtransport positionは実際に消費した出力フレームを基にソース位置へ変換する。デバイスの残りバッファ時間は推定表示。
- パラメータ操作の遅延目標150ms以内（通常負荷、バッファを含む）。Preview qualityは原則同一DSP; 低品質モードの場合はUI表示し、書き出しと差があることを明示。

### 14.3 遅延とA/B・シーク

- 各モジュールの遅延を合算: STFTの実装遅延はまずN程度を上限の設計値とし、インパルスで正確に計測。OS FIR、limiter、SRCの実遅延を合算。
- latency compensation FIFOでdryをwetに整列。オン/オフにかかわらずプレビュー中の遅延を一定にする。
- 同じソースframe indexのA/Bを比較、20–50msのequal-gain crossfadeで切替（相関の強い素材でequal-powerはレベル上昇するため原則使わない）。
- シーク: transport epoch/generationを更新し、古いリングデータが再生されないようcallback側でepoch不一致を破棄または停止状態でリング再初期化。ロックなし。DSP/SRC stateをreset、最低0.5秒程度のprerollから対象位置へ進み、fade-in。ファイル先頭はzero pad。
- グローバルな状態遷移: Empty → Loading → Ready → Playing/Paused → Ready。Export jobは別状態 Pending/Running/Cancelled/Completed/Failed。
- デバイス変更・error callback: atomicで通知、controllerがstreamを破棄/再生成し、サンプルレート再設定、再開。ユーザーに状態表示。
- Exportとの同時実行が再生に影響する場合はworker優先度と並列数を制限。

## 15. GPUIフロントエンド設計

- Windows 11風の視覚言語を参考にしつつ、独自のダークUI。ラベンダー/シアンのアクセント。一般的なDAWを模倣した外観ではなく操作の少ない修復専用UI。
- 初期ウィンドウ1280x800、最小960x640、DPI 100/125/150/200%。
- ヘッダー: Open、Save Preset、Settings、Export。ファイル・形式・時間情報。
- メイン: 波形（全体/ズーム/範囲選択）、スペクトログラム（切替式）、リアルタイムFFT・修復前後比較。
- 右ペイン又は下ペイン: 6モジュールのノブ/数値/切替、Auto Analyze、詳細設定、提案理由。
- フッター: transport、A/B、Difference、Mono、LUFS、True Peak、device/underrun表示、音量。
- 設定にオーディオデバイス、品質、ピーク上限、出力形式/レート、UI言語。
- 色だけでON/OFFや警告を伝えない。キーボード操作、フォーカス、数値入力、スクリーンリーダー向けラベル。
- Open Ctrl+O、Space再生/停止（テキスト入力時を除く）、Ctrl+Z/Ctrl+Y、Ctrl+E書き出し。
- ノブdrag、wheelは通常1刻み、Shiftは微調整。ダブルクリックで既定値。Amount=0でバイパス相当。
- ドラッグ＆ドロップ対応はGPUI版のAPIスパイク後に追加。

### 15.1 ビュー状態

```text
AppState
  document: Option<AudioDocument>
  params: ParamSnapshot
  analysis: AnalysisState
  transport: TransportState
  export: ExportState
  view: ViewSettings
  undo: bounded history
```

GPUIのEntity/Renderおよびイベントで状態更新 → cx.notify()。変動がない画面を常時描画しない。workerからの通知をUI executorへ安全に移送する。クロージャからUI/音声状態に巨大データをcloneしない。

### 15.2 描画負荷

- Waveform: ピラミッド化したmin/max peak cache（解像度毎）。可視範囲に必要な頂点のみ作る。
- Spectrogram: STFT powerを対数周波数と固定dBレンジに変換、tile画像またはGPUI現行描画プリミティブで描画。100万個のElementを作らない。必要なtileだけ保持。
- FFT: 30fps目標、meter 20–30fps、transport 30–60fps。バックグラウンドでは低頻度または停止。
- クリッピング、過剰補正等の警告を該当モジュールの近くに提示。
- 設定変更中は全長スペクトログラムの再構築をdebounce。古いrevisionの結果を表示に混在させない。

### 15.3 プリセット初期値

| Preset | Clarity | Density | Air | Depth | Punch | Texture |
|---|---:|---:|---:|---:|---:|---:|
| Neutral Restore（既定） | 40 | 25 | 35 | 20 | 30 | 25 |
| Airy Electronic | 35 | 20 | 55 | 25 | 30 | 20 |
| Warm & Full | 30 | 40 | 20 | 15 | 20 | 25 |
| Vocal Focus | 45 | 20 | 30 | 10 | 15 | 30 |
| Transparent | 20 | 10 | 15 | 0 | 10 | 10 |
| Bypass | 0 | 0 | 0 | 0 | 0 | 0 |

JSON: schema_version、name、amounts、enabled、advanced、output。入力値は範囲チェック。将来のschema_versionに対してはエラーまたは安全な既定値。修復の上限を守り、プリセットで良化を保証しない。

## 16. Optional ONNX — 高域再生成

### 16.1 位置付け

AI拡張はPhase 5。特定モデル未選定のため、モデルファイル・重み・変換が利用可能とは仮定しない。AudioSR等は研究候補であり、そのままONNXで正常・高速に動作するとは限らない。モデルライセンス、学習条件、生成成分の音質、ONNX変換可能性、Windows実行可否を検証してから採用。

実装はモデル依存部のみadapterに隔離。通常のDSPだけで全機能が使えること。

### 16.2 モデル契約案

- ort crateをfeature=aiで有効化。ai-cuda、ai-directmlは個別featureとし、配布時に対応ONNX Runtime DLL、CUDA/cuDNN等との整合性を検証。
- provider優先順はユーザー指定。Autoでは検証済みCUDA → DirectML → CPUの順を候補とするが、環境・モデル不適合時は理由を表示。
- RTX 5060 Ti 8GB等でも動作するモデルを目標にするが、VRAM・速度は実測前に保証しない。
- ONNX推論は事前生成またはオフラインのみ。プレビュー中のリアルタイム推論は要件に含めない。
- manifest: model_id/version、sha256、license、sample_rate、channels、tensor names/shapes/dtypes、chunk duration、overlap、normalization、output contract、latency、tested providers。
- プロジェクト側標準adapter例: float32 [1,2,N] inter-channel tensor、48kHz、5秒chunk、1秒overlap。モデル固有入出力へadapterで変換。これは新規契約案であってAudioSR等の既存仕様ではない。
- stereoモデル優先。monoモデルへL/R独立適用すると位相や音像の破綻があり得るため、初版原則不採用。
- 入出力のfinite・尺・shapeを検証。非連続chunkはsqrt-Hann等で重み付きOLA、重み和で除算。
- original aligned と model aligned の差分 delta=HP(model-original,fc)。fcは推定cutoff近傍、既定10kHz。差分は高域のみ、gain capとHF Protectionを適用してAir合成経路の代替とする。原音中低域を原則維持。
- CPU AirとAI Airを重複適用しない。AI補完はClarity後、残りのDSPとの位置は最終的にadapterで整合させ、Air stageに同一遅延の補完差分を供給。
- GPUメモリ不足・モデル不一致・DLL不足・非finite出力時は候補結果を破棄。CPU推論が可能なら許可の上でfallback、不可なら通常DSPのみで継続。
- モデルの自動ダウンロードは既定OFF。ローカル登録、ハッシュ検証。推論結果キャッシュのキーはsource hash・model hash・設定・engine rate。
- メモリ予算、ファイルサイズ・ONNX形状の上限を検証。任意モデルの実行は信頼済みモデルのみを推奨。

## 17. CLI仕様

GUIなしでDSP・比較・CIを検証するため先に実装。

```powershell
restore analyze input.wav --json analysis.json
restore process input.wav --preset neutral --out restored.wav
restore process input.flac --clarity 45 --air 40 --depth 20 --out restored.wav
restore process input.wav --auto --target-lufs source --ceiling -1 --out restored.wav
restore process input.wav --bypass --out test.wav --format wav-f32
```

終了コード: 0成功、2引数不正、3decode不正、4処理失敗、5書き出し失敗、130キャンセル。既存ファイルへの上書きは--overwriteを要求。JSON報告に入力/出力メタデータ、設定、解析値、処理時間、警告を含む。

## 18. テスト・検収

### 18.1 単体・DSP数値テスト

| テスト | 受入基準 |
|---|---|
| STFT unity | 44.1/48/96kHz、端部含め遅延補正後の最大誤差<=1e-5 |
| 全バイパス | same-rate floatでsample一致、フレーム長一致 |
| EQ | 静的sine sweep、仕様応答から0.25dB以内（遷移帯は別評価） |
| OS | 高域sin入力、alias spur低減を1xと比較、FIR ripple/attenuationを実測 |
| Clarity | 人工共鳴で狙った帯域を抑え、制限値超過なし |
| Density/Texture | 補完帯域・RMS cap・DC抑制、無音時に出力増加なし |
| Air | LP済み試料で補完量を測定、HF Protectionが過剰なHF追加を抑制 |
| Depth | dual mono/逆相/極端なSide等、mono互換とガード動作 |
| Punch | attack比向上、定常入力で無意味な増減なし |
| Limiter | intersample peak fixture、最終出力<=ceiling+0.1dBTP |
| Chunking | 任意分割（1, 17, 256, 1024等）でも処理結果が許容誤差内 |
| Sanitize | NaN/Inf、無音、微小振幅、極短音源、最大値、異常パラメータでpanicなし |
| Latency | impulseで全モジュール遅延を測定、dry/wetの時間位置を一致 |
| Reproducibility | 同じ入力・設定・DSP版・dither seedで同じPCM（CPU差は許容誤差） |

- テスト音源は正弦波、impulse、chirp、マルチトーン、設計されたドラムエンベロープ、帯域制限済み信号をコードで生成。
- プロパティテスト: Fs, Amount, chunk length, silence, random有限PCM、filter parameters。有限性・上限・出力長・panicなし。
- 許容誤差はf32およびSIMD差を考慮。測定方法、入力ファイル、seedを固定する。
- EBU R128テスト信号でLUFS/TPを参照値と比較。独立した外部計測でも最終True Peakを確認する。

### 18.2 I/O・統合

- Windows CIでcargo fmt --check / clippy / test / build --release --locked。
- WAV16/24/f32、FLAC、MP3、Unicode/日本語/長いパス、破損ファイル、読み取り専用、ディスク容量不足、キャンセル、出力名衝突、ファイル欠落。
- seek、loop、A/B切替、デバイス切断、スリープ復帰、サンプルレート変更、既定デバイス変更。
- 30分再生中、対応機種でunderrun=0を目標。CPU負荷を加えた場合の安全な復旧を検証。
- audio callbackのアロケーションをテスト用allocatorで検出し0回。実機でロックなし・ログなしをコードレビュー。
- プレビューとオフライン出力は同じDSPコード・品質設定・パラメータで、レベルマッチやモニター音量を除いた結果をオフラインシミュレーションで比較。
- パラメータstepping、急速なseek、処理のON/OFFでクリックや古いフレームの混入なし。
- GPUI: 960x640/1280x800、DPI倍率、日本語と長いファイル名、keyboard、色コントラスト、focus、スクロール、エラー表示を実機確認。

### 18.3 音質評価（必須）

- 自作・利用許諾ある試験音源を少なくとも20曲。AI曲と非AI曲、J-pop/electronic/rock/acoustic、ボーカル/インスト、既に良好な音源を含める。
- 原音 vs 既定修復 vs Auto vs 個別モジュールを同レベル（±0.3LU）・ランダム順で評価。可能なら5名以上。
- 5段階の clarity、density、air、depth、punch、texture、harshness、artifact、preference。評価者に「修復」が正解になるような誘導をしない。
- 初期合格目標: 問題素材の過半数で原音より好まれること、良好な素材の中央値を悪化させないこと。新たなクリッピングや顕著なエイリアスは不合格。失敗例を保存し、既定値・Autoの上限を調整する。
- スペクトルの増減だけを成功としない。特にAirとDepthは過剰なザラつき・不自然な残響がないことを優先。

### 18.4 性能目標（未測定）

測定機: 一般的な6コアx64、16GB RAM、Windows 11、48kHz stereo、4x OS、全6処理ON。
- DSP worker処理のp99が実時間ブロック予算256/Fs=5.33ms未満。平均CPU負荷は余裕を持たせる。
- 4分曲の全DSPオフライン処理は実時間の2倍以上（目標120秒未満、decode/export含む時間も別計測）。
- 5分48kHz stereoのデコードPCM約115.2MB。通常操作時の総RSSは500MB以下を目標（GPUI、PCM、キャッシュ、書き出し作業領域を測る）。
- 低負荷GPUIで60fps目標。解析・書き出し中の操作を妨げない。
- AI性能はモデル選定後に別途RTF/VRAMを測定、目標改定。
- 長尺拡張ではPCMをディスクキャッシュ又はchunk streamingとし、全長保持と全長FLACメモリバッファを避ける。

## 19. 開発ロードマップ

| フェーズ | 実装 | 完了条件 |
|---|---|---|
| 0 | Windows/GPUI/CPAL/依存スパイク、workspace | 実機ウィンドウ、日本語描画、音声再生、3形式decode |
| 1 | CLI、core、WAV I/O、STFT、Clarity、Air | unity、alias/air測定、float roundtrip |
| 2 | Density、Punch、Texture、Depth、Limiter | 6モジュールテスト、遅延・安全上限、A/B用オフライン比較 |
| 3 | GPUI、transport、worker、A/B、FLAC、プリセット | 操作可能なデスクトップMVP、エラー・キャンセル、Windows実機検収 |
| 4 | Auto Analyze、reference、バッチ、音質調整、配布 | 20曲以上の比較評価、性能・安定性・ライセンス確認 |
| 5 | Optional ONNX、高域再生成 | モデル/EP検証、DSP-only fallback、VRAM/RTF評価 |

Phase 0–2はUIを作り込むよりDSPの正しさを優先。機能追加は小さなcommitとテスト単位。計画変更は仕様書とADRに記録。

## 20. 配布・保守

- Windows x64 portable ZIPを先行。インストーラ・コード署名は後日。VC++ runtimeやnative DLLの要否はclean Windows環境で検証。
- 設定はOSのユーザーデータディレクトリに保存。モデルは明示パス。原音/生成音は任意のユーザー指定場所。
- 通常版にONNX DLLを同梱しない。AI版は依存とライセンスを分離。
- THIRD_PARTY_NOTICES、cargo deny等で依存ライセンス・脆弱性を確認。生成音源の権利はユーザー側にあり、アプリは自動共有しない。
- エラーメッセージとローカル診断ログを準備。原音データをログへ含めない。

## 21. Codexへの実装指示

1. まずPhase 0の検証を行い、結果と実際の依存解決版をdocs/に記録する。
2. 本仕様に要求がない機能を勝手に広げない。主要な仕様変更は先に説明する。
3. Phase 1のCLIと数値テストから始め、動くGPUIの見た目だけで完了扱いにしない。
4. dspの処理順、遅延、STFT正規化、OS、ゲイン制限、float/I/O変換を別途テストする。
5. モジュールを一つずつ実装し、無効化時のunity、効果、制限を検証してから結合。
6. AirとClarityを先に音質検証。次にDepthを検証し、過剰処理を避ける。
7. UIは実際のエンジン・可視化データに接続し、ダミー波形や数値を製品状態で使わない。
8. 依存のAPIは以下の公式資料・固定版のrustdocを参照。バージョンが合わない古いサンプルをそのまま使わない。
9. Windows native buildが実行できない環境では、DSP/CLIのみを検証し、Windows CI/実機確認を未完了として明示する。
10. 最終成果物は依存固定済みのsource、テスト、README、Windows実行物、音質・性能の検証結果。ONNX未完成の場合も通常版を壊さない。

## 22. 公式資料（依存仕様確認）

確認日: 2026-12-19。以下は公開ドキュメントによる確認で、Windows実機ビルド検証ではない。

- GPUI公式導入・プラットフォーム: https://gpui.rs/docs/installation/
- GPUI Windows: https://gpui.rs/docs/platforms/windows/
- GPUI 0.3.0: https://docs.rs/crate/gpui/0.3.0
- GPUI platform 0.3.0: https://docs.rs/gpui_platform/0.3.0/gpui_platform/
- CPAL 0.18.2（WASAPIなど）: https://docs.rs/crate/cpal/0.18.2
- Symphonia 0.6.1（入力形式・feature）: https://docs.rs/symphonia/0.6.1/symphonia/
- Hound 3.5.1: https://docs.rs/crate/hound/3.5.1
- flacenc 0.5.1: https://docs.rs/crate/flacenc/0.5.1
- RustFFT 6.4.1: https://docs.rs/rustfft/6.4.1/rustfft/
- RealFFT 3.5.1: https://docs.rs/crate/realfft/3.5.1
- biquad 0.6.0: https://docs.rs/biquad/0.6.0/biquad/
- Rubato 5.0.0（Resampler, adapter, delay）: https://docs.rs/rubato/5.0.0/rubato/trait.Resampler.html
- ringbuf 0.6.0: https://docs.rs/crate/ringbuf/0.6.0
- ebur128 0.1.11: https://docs.rs/crate/ebur128/0.1.11
- rfd 0.17.2: https://docs.rs/crate/rfd/0.17.2
- ort 2.0.0-rc.15: https://docs.rs/crate/ort/2.0.0-rc.15
- ONNX Rust adapter documentation: https://ort.pyke.io/

以上。
