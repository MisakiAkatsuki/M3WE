# MME 0.37 の API 対応チェックリスト

対象は MMEffect x64 v0.37 同梱の `REFERENCE.txt`（CP932、1,530行）。
表の行番号は原本の空行も数える。原本の SHA-256 は `908cbdfff7a681ec167c54cecd5aa2c7046aa54382f75172de46a094bbd82d65`。
WindowsとMacで同じ原本の全1,530行と実装をそれぞれ照合した。両OSの実行結果は別々に記録する。
シェーダーから見た命令、値、既定値、例外を区別する。同じ行でも型や条件ごとに複数の判定がある。
判定範囲は各行の「期待する動作」と「残りの条件・注記」に示す。Direct3D 9全体、任意のシェーダーや機器との互換性は保証しない。

|項目数|確認済み|一部対応|未対応|未検証|対象外|
|---:|---:|---:|---:|---:|---:|
|308|297|0|0|0|11|

**確認済み** は表に書いた動作を試験した項目。機器に依存する形式や精度、入力サイズの範囲は注記と下記の制約を参照。**一部対応** は表にある動作の一部だけを実行できた項目。**未対応** は実行経路がない項目。**未検証** は実装を確認しても結果を検査できていない項目。**対象外** は履歴、仕様上の保証外、MME自体が未対応の項目。

## 判定の根拠

実機はWindowsのVulkanとMacのMetal。試験用の値を出すFXを読み、GPUから取得した値やRGBAのハッシュ、呼び出したパスの列を確認する。
共通入力は同じPMM（SHA-256先頭 `20f3dec6c1d7`、1024×768、原則30F）。時刻に依存する項目は別フレームも指定した。
「合格」は期待値に対する判定、「実行」は配布FXが処理を完走したことを示す。1つの試験が複数項目を検査する。表の行数は個別に起動した試験の本数ではない。
実機確認は共通描画経路（`mme-runtime`）を使った。Windows専用のDirect3D 9単体コマンドは一部の形式を比べるために使った。GUIの目視確認は含まない。

|記号|試験|確認した範囲|
|---|---|---|
|A|描画命令|pmmspec_commands。6回の描画で4区画の色を照合し、Draw=GeometryからDraw=Bufferに渡した形状を背景と区別。|
|B|描画の役割|pmmspec_commands。PMMのモデルに対する影の有無をメモリ上で切り替え、object、object_ss、zplotの読み出し、shadow、edgeを個別に確認。|
|C|時刻と継承|pmmspec_commands。GIFとAPNGの0、4、10、15、18、7Fを順に確認。24、30、31FでTEXTUREVALUEの前フレーム参照、共有先の2×2と浮動小数点形式も検査。|
|O|同時描画|pmmspec_commands。4つの画像への同時出力、アルファテストで4面とも破棄する範囲、対象ごとの書き込みマスクを全ピクセルで確認。|
|K|基本|check-mme-api.mjs。空・標準・対象外、頂点番号、別画面、共有、行列、既定値、入力の10条件。|
|D|配布|Windowsは配布FXを単体で12件、Macはそのうち画面用2件。Windowsはさらに共有画像の供給側を含む2段と3段を実行。両組とも未解決の入力、飛ばした候補は0件。|
|M|画像|check-mme-maps.mjs。DDSの6面と複数スライス、DIB、未指定の画像、寸法と型を確認する。|
|T|形式|同スクリプト。RGだけのターゲット、ミップ4段、D16、既定のD24S8を確認する。|
|U|単体|Rustの時間・入力・範囲・ループ・サンプラー・アニメーションの単体試験。|
|F|実行順|check-mme-order.mjs。ポストの前段、プリ、通常描画、ポストの後段を区別し、共有先の型の違いと背景の引き継ぎを調べた。|
|R|対象|pmmspec_control_values。読込後のメモリだけで親子・表示・透明度を設定し、ボーン、表情、負の拡大率、同名の描画順を検査した。|
|S|命令|Rustで描画段階やループの禁止条件10通り、入れ子、複数の繰り返し番号、動的な値の参照を確認した。|
|V|状態|check-mme-state.mjs。色と深度の動的な値、子FXの共有範囲。|
|L|材質ループ|check-mme-state.mjs。選択条件と入れ子ループで頂点番号と複数の繰り返し番号を出し、両者のハッシュを照合。Macも描画単位の修正後に一致。|
|Q|大きな画像|APNGの区間検査と逆方向シーク。4 GiBを超えるチャンク位置の試験は仮想ファイルを使用。1 GiBを超えた位置のAPNGフレームも実際に復号。|
|J|画像共有|check-mme-candidates.mjs。CP932のファイル名、共有された配列・数値・深度面と外部制御による時刻を照合。|
|H|候補|check-mme-candidates.mjs。命令とシェーダーの無効な候補を飛ばし、先に宣言した有効な候補を選択。全候補失敗時の標準描画と、真偽の引数も照合。|
|PM|材質値|Rustのmaterial_testsで、PMMの1材質にメモリ上で加算・乗算の変形を与え、色・指数・透明度・材質の数・描画条件と、アクセサリの初期値を直接照合。EMDの全体指定・部分指定・範囲外の拒否も確認した。|
|PS|材質の入力|check-mme-material.mjs。FXの条件分岐で画像の有無、左下のトゥーン色、光源と材質の計算、複数フラグを判定し、通常時と半透明フラグ指定時を基準値と照合。|
|TV|画像の値|check-mme-texels.mjs。共有した通常画像を頂点側で読み、1次元と縦横添字、行境界、最終要素、宣言順、異なるセマンティクスの分離、参照先がない場合の位置と行列を判定。|
|TR|宣言|Rustのtexture_rules_でLight指定、型と寸法の矛盾、深度の読み出し、2倍の寸法、別画面の既定値、配列の宣言と画像3形式を確認。|
|ST|省略時|check-mme-stages.mjs。影を受ける本体だけを明示した場合と、頂点・ピクセルをそれぞれ省略した場合を確認。|
|AA|複数の出力|check-mme-offscreen.mjs。256×192の別画面で、2個の色出力、4サンプル中2サンプルの書き込み、合成前後の8ビット変換、説明・割当規則、深度0.25と0.75を検査。|
|LI|作品内の値|pmmspec_live_inputs と reference_shadow_subsets。同名のモデル、回転とボーン、入力座標、影モードの切替、材質ごとの自動割当、部分集合の一致を検査。|
|DDS|DDSの画素と配置|check-mme-dds.mjs と asset:: の試験。実際のチャンネル、符号と範囲、行間隔、ミップ、キューブ面、奥行き、圧縮ブロックを検査。|
|FM|保存形式|check-mme-storage.mjs。12種類の形式で画素を書き込み、最終ミップから読み出す。未格納成分、符号、ビット数、接頭辞を検査。|
|Z|深度とステンシル|check-mme-depth.mjs。既定値と指定11形式で書き込み、読み取り、棄却の37パス。1、4、8ビットとピクセルシェーダーからの深度出力も確認。|
|BL|32ビット合成|check-mme-float-blend.mjs。材質用FXから2成分の浮動小数点面へ合成し、読み出し値と実際の形式（両OSともRg32Float）を確認。|
|PNG|通常のPNG|mme-time.mjs の static.fx。7Fで同じPNGを通常画像として参照し、Formatの指定が無視され、最初の赤い画像だけが使われることを検査。|

### 同じPMMでの測定結果

PMMから表情を持つ最初のモデルだけを表示し、影を受ける設定、影を落とす設定、輪郭をメモリ上で有効にした。
[`mme-pass-bands.fx`](../app/scripts/mme-pass-bands.fx) は各処理の結果を横方向に分ける。表の数値は、各区画で指定の色に一致した画素数。
地面影と輪郭を有効にしたまま、セルフシャドウだけを切り替えた。

| OS | セルフシャドウ | object | object_ssでRGBが（64, 255, 0） | shadow | edge |
|---|---|---:|---:|---:|---:|
| Windows | オフ | 28,288 | 0 | 5,138 | 29,515 |
| Mac | オフ | 28,288 | 0 | 5,138 | 29,515 |
| Windows | オン | 0 | 26,705 | 5,138 | 29,515 |
| Mac | オン | 0 | 26,705 | 5,138 | 29,515 |

判定条件は有効な処理から値を取得でき、無効な処理の値が出ないこと。両OSで通過した。

#### セルフシャドウの画素位置

試験Bでは、`zplot` で深度画像に0.25を書き込む。未描画部分の値は1とする。
`object_ss` はサンプラー `s0` から深度を読み、赤成分に出力する。
第2区画で緑が255かつ青が0の画素を本体の判定対象とし、そのうち赤が64の画素を数える。
深度0.25を8ビットの赤に変換すると、0.25×255＝63.75を四捨五入して64になる。
影の境界では周囲の深度が混ざるため、赤が65以上になる画素もある。

修正前はWindowsだけで条件に合う位置が10か所、Macだけで合う位置が47か所あり、件数に37画素の差があった。
両OSで本体の判定対象は同じ28,288画素だった。
2,048×2,048の深度画像でも、0.25を書き込んだ21,986か所が一致した。

| 処理段階 | Windowsで赤が64 | Macで赤が64 |
|---|---:|---:|
| 修正前 | 26,716 | 26,753 |
| 4サンプルの合成後にRGBを丸め、Metalで面ごとに補間 | 26,709 | 26,705 |
| さらに影の深度を共通の重みで補間 | 26,706 | 26,705 |
| さらに各サンプルの保存時にもRGBを丸める | 26,705 | 26,705 |

- **面の境界**　Apple M1で1画素を4点で描画すると、頂点を共有する隣の三角形の座標を使って影を参照する点があった。
  [Apple M4 Proでの検証例](https://gariasf.github.io/praxis/guides/metal-quirks.html)を参考に、[サンプルマスクを補間しない入力として渡す](../app/src/mme_portable/coverage.rs)。
  この変更で、差のあった57か所の全228サンプルが、面ごとに頂点を分けた対照と同じ赤成分になった。
- **影の参照**　[深度の読み出し](../app/src/mme_portable/channels.rs)では周囲4点を取得し、縦横それぞれの重みを1/256刻みにそろえて補間する。
  深度値は浮動小数点のまま計算する。
- **色の保存**　4サンプルの赤が64、66、64、64のとき、明るさを線形に変換して平均し、元の色空間で8ビット換算すると約64.507になる。
  修正前のWindowsでは、この値が64で保存されていた。
  [各サンプルの保存時](../app/src/mme_portable/coverage.rs)と[合成後](../app/src/resolve.wgsl)にRGBを明示的に四捨五入する。
  合成前の丸めはブレンドを使わないメッシュの8ビット描画先（BGRA8Unorm、RGBA8Unorm）に限る。

[`pmmspec_commands`](../app/src/mme_portable/command_tests.rs) は、各行を左から右へ、上の行から順に読み取る。
各画素の判定結果を1バイトの0または1で表し、その並びのSHA-256を出力する。
`body` は第2区画の全画素、`matches` はそのうち本体と判定した画素だけを順に調べる。
修正後は両方の値がWindowsとMacで一致した。

| 判定 | Windows・Mac共通のSHA-256 |
|---|---|
| `body` | `77d34cfc7ded851c703c478978c0f27411b0aaa99724b0bad17cf74c8f8e9335` |
| `matches` | `a83155a728fd492eb6513b72f3292eceed9a15d4e1994e6500b93d8d22904105` |

#### 描画命令とリソースの測定結果

| API | 判定値 | Windows | Mac |
|---|---|---|---|
| RenderColorTarget0～3 | 8等分した領域で黒・赤・緑・緑・青・青・赤青・赤青 | 一致 | 一致 |
| TEXTUREVALUE | 24Fで緑、30FでRGB（255,255,204）、31Fで白 | 一致 | 一致 |
| shared | 2段目の画像が2×2のRGBA16Fで、加算後は黄 | 一致 | 一致 |
| GIFとAPNG | 0・4・10・15・18・7Fで左側が赤・緑・青・赤・緑・緑、右側が赤・赤・青・青・赤・緑 | 一致 | 一致 |
| PNG | 同じAPNGを普通のテクスチャとして参照すると、7Fでも先頭の赤 | 一致 | 一致 |
| 色の合成 | 2成分の32ビット浮動小数点面で、半精度では区別できない差を読める | Rg32Floatで一致 | Rg32Floatで一致 |
| 深度面 | 既定値と11の指定形式で深度・ステンシルの判定を検査 | 37パスで一致 | 37パスで一致 |

画面の色はGPUから読み出したBGRAをRGBAに並べ直して判定した。形状の有無を示す色は8ビットの整数値を指定した。
緑に0.5を指定した初回はWindowsで127を観測した。8ビット換算で127と128の中間になるため、再確認では試験用の色指定を128/255とし、比較する整数値は128のままとした。
変換規則は[Vulkanの数値表現と変換](https://docs.vulkan.org/spec/latest/chapters/fundamentals.html)を参照。

### 数値確認の条件

- 検証機はWindowsのGeForce RTX 2080 SUPERとMacのApple M1。両方で処理系の同じ判定を使う。GPUによって端のピクセルや8ビット変換時の端数処理が異なり得るため、OS間でシーン全体の画素が等しいことは条件に含めない。
- Windowsの単体Direct3D 9でR16FとG16R16Fの未格納成分、ロック可能な深度面を確認した。サンプラーの未格納成分は[シェーダーのテクスチャ読み出し規則](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/texld---ps-2-0)を参照。
- FXと別画面の件数、出力寸法、ループの回数・深さにホスト独自の固定上限は設けない。別画面には材質用FXを割り当てる。画面用FXの再帰呼び出しには対応していない。
- 画像の寸法やバッファ容量には実際のデバイスの仕様を使う。画像の大きさと形式、シェーダーが同時に参照するリソースの数、空きメモリなどによって実行できる範囲は変わる。
- ループは命令列として保持し、実行時に回数とインデックスを評価する。画面処理では、使用期間が重ならず、最初の操作が全面クリアとなる同じ仕様の中間画像について領域を再利用する。別のFXに渡す画像や前の内容を参照する画像は保持する。
- マウス入力の試験は実際の描画APIに座標とボタンを渡す。画面なしで呼び出すCLIではボタンを押していない状態になる。

### 以前の固定上限を超える試験

通常版のサンプル「きしめん」の30Fを使い、判定用シェーダーの出力をRGBAで照合した。
ここで示す数値は試験に使った入力値。最大値を測ったものではない。

|対象|確認した条件|Windows|Mac|
|---|---|---|---|
|ループ|12階層、定数65回と動的66回。最終反復の内外のインデックスを読む|合格|合格|
|実行時の反復|40階層、65,537回。中止の試験では1億回を指定して最初の命令後に停止要求を出す|合格|合格|
|オフスクリーン|色の出力先と深度面を各65個宣言し、最後の幅4,097の画像を参照|合格|合格|
|変数・参照|25ファイルの連続参照、135個のパラメーター、倍率1,001、不透明度125%|合格|合格|
|テクスチャの値|65個目のサンプラー、1次元と2次元の配列で各514番目を参照|合格|合格|
|画像・動画|DDSの幅16,384と15段目、DIBの色テーブル65,537件、GIFの16,385枚目|合格|合格|
|中間画像|使用期間が重なる画像と履歴は別領域に保ち、3枚目で最初の領域を再利用|合格|合格|
|実機の寸法|幅1,048,576の未使用画像は確保を省き、使用時には名前・寸法・デバイスの上限を返す|上限32,768|上限16,384|
|MCPの編集中のタブへの接続|検証用のローカル通信で8,388,609文字の模擬応答を受け取り、別の要求中に接続を切って中止状態になることを確認|合格|合格|
|Direct3D 9単体|18階層、1,025回目のインデックスを検査|合格|Windows専用|

サンプラーの補正には[WGSLのtextureSampleBias](https://www.w3.org/TR/WGSL/#texturesamplebias)が規定する範囲を使う。
異方性フィルタリングの強さは[WebGPUのサンプラー仕様](https://www.w3.org/TR/webgpu/#sampler-creation)と使用中のwgpu-core 24.0.5の対応範囲に従う。
画像の寸法、同時に使用できるバッファやサンプラーの数は、アダプターが提示して実際のデバイスで利用できる値を参照する。

### 再確認

`mmd-io,mme-runtime` を有効にした実行ファイルとSlangを用意する。`app` からコマンドを実行する。
最後の引数には試験ごとに新しい空フォルダーを指定する。スクリプトは判定用FXと必要な入力だけを書き込み、映像と音声は保存しない。

```text
node scripts/check-mme-api.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-maps.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-order.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-state.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-candidates.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-material.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-texels.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-limits.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-asset-limits.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-stages.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-offscreen.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-dds.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-storage.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-depth.mjs <実行ファイル> <PMM> <空フォルダー>
node scripts/check-mme-float-blend.mjs <実行ファイル> <PMM> <空フォルダー>
cargo test --offline --locked --features mmd-io,mme-runtime --bin M3WE -- mme_portable::
cargo test --offline --locked --features mmd-io,mme-runtime --bin M3WE -- --ignored apng_decodes_frame_beyond_one_gib
cargo test --offline --locked --features mmd-io,mme-runtime --bin M3WE -- isolated_pipe_round_trip_and_shutdown
# M3WE_MME_TEST_SCENE に共通のPMMのパスを指定する。
# Windows の比較用デバッグビルドのみ。配布用の本体には含まれない。
$sdk = & ..\deploy\windows\Prepare-MME.ps1 -WithD3D9Comparison
$env:M3WE_D3DX9 = $sdk.Sdk
cargo test --offline --locked --features mmd-io,mme-d3d9-compare --bin M3WE -- --ignored native_mme_loop_indices
# M3WE_MME_TEST_DIR は既存の作業用フォルダーの下にある未作成のフォルダーを絶対パスで指定する。
node scripts/mme-time.mjs <時計用の未作成フォルダー> --static
# M3WE_MME_CLOCK_DIR は直前に作成した時計用フォルダーの絶対パス。
<実行ファイル> --mme-check <PMM> --fx <時計用フォルダー>/static.fx --frame 7 --trust-fx
cargo test --offline --locked --features mmd-io,mme-runtime --bin M3WE -- --ignored --nocapture pmmspec_
```

試験Bを含む描画命令の試験に絞る場合は、最後のコマンドの `pmmspec_` を `pmmspec_commands` に置き換える。
同じPMMで `roles` の4区画の画素数と `object_ss` の `coverage`、`body`、`matches` を比較する。

EMDの読込では、[材質ごとの割当例](https://detail.chiebukuro.yahoo.co.jp/qa/question_detail/q14245381859)の形式で、Effect節のObjとObj[材質番号]を使う。配布用ひな形のパスは、読み込む前に実在する参照先に変更する。
APNGのフレームは、W3Cの[フレーム制御チャンク](https://www.w3.org/TR/png-3/#fcTL-chunk)の時刻に基づいて選択する。
DDSの面とスライスの順序は、Microsoftの[キューブマップ](https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dds-file-layout-for-cubic-environment-maps)と[ボリュームテクスチャ](https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dds-file-layout-for-volume-textures)に従う。
[Direct3Dの形式名](https://learn.microsoft.com/en-us/windows/win32/direct3d9/d3dformat)とGPU上の出力形式は区別する。
`--mme-check` の結果から、`renderTargets` と `depthTargets` で使用した寸法・形式を確認できる。

## 1. Techniqueの条件とPass

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|2-48|対象版と改訂履歴|同梱版の本文を基準とする。最終改訂欄は0.33。SAS・HLSL全体は別仕様。|目次・履歴|対象外|対象外|対象外|対象範囲|
|50-91|構造とマルチパス|宣言の後に複数のTechniqueを置き、各Passが1回の描画を表す。|[script.rs](../app/src/mme_portable/script.rs) / `build`|確認済み|K 合格、D 実行|K 合格、D 2件実行|空の構造は補足規定を優先|
|94-107|アノテーション|名前の後の山括弧から大小文字を区別せずに取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `annotation`|確認済み|K 合格|K 合格|—|
|109-110|Script|TechniqueとPassで個別に指定できる。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格、K 合格|A 合格、K 合格|—|
|113-123|描画条件の組み合わせ|材質番号・描画対象・使用フラグを照合する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|125-127|複数候補|宣言の先頭から条件に合う1件を使う。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|128-129|該当なし|その役割は標準シェーダーを使う。|[standard.rs](../app/src/mme_portable/standard.rs) / `complete`|確認済み|K 合格|K 合格|標準処理の選択を比較|
|132-138|Subset|材質番号を0から指定する。省略時は全材質を対象とする。|[script.rs](../app/src/mme_portable/script.rs) / `subsets`|確認済み|PM 合格、K 合格|PM 合格、K 合格|—|
|140-144|Subsetの複合指定|カンマ区切りの列挙、閉区間、開始番号だけの開区間を使える。|[script.rs](../app/src/mme_portable/script.rs) / `subsets`|確認済み|PM 合格、U 合格|PM 合格、U 合格|—|
|146-150|MMDPass / object|セルフシャドウを受けない本体を描く。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|B 合格|B 合格|—|
|151|zplot|セルフシャドウの深度を生成する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|B 合格|B 合格|—|
|152|object_ss|セルフシャドウを受ける本体を描く。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|確認済み|B 合格|B 合格|[本体28,288画素と指定色26,705画素の位置が両OSで一致](#セルフシャドウの画素位置)。|
|153|shadow|地面影を描く。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|B 合格|B 合格|—|
|154|edge|モデルの輪郭を描く。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|B 合格|B 合格|—|
|156-158|MMDPass省略|objectとして照合する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|K 合格|K 合格|—|
|160-167|UseTexture|真なら通常画像あり、偽ならなし、省略時は両方に合う。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|169-177|UseSphereMap|真ならスフィアまたはサブテクスチャあり、偽ならなし、省略時は不問。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|179-186|UseToon|真ならモデル、偽ならアクセサリを選ぶ。省略時は不問。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|L 合格|L 合格|—|
|189-213|条件の使用例|影ありで材質0～6と8、7と9以降を振り分け、影なしは共通にする。|[script.rs](../app/src/mme_portable/script.rs) / `build`|確認済み|LI 合格|LI 合格|—|
|215-217|無効なTechnique|妥当性を欠く候補を除く。|[script.rs](../app/src/mme_portable/script.rs) / `build`|確認済み|H 合格|H 合格|候補を除いた理由はCLIの skippedTechniques で確認。|
|218|フラグの適用範囲|objectとobject_ss以外で3フラグは保証外。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `select`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|221-239|パラメーター修飾|型と名前の後でセマンティクスを指定し、任意の注釈を付ける。両名称は大文字小文字を問わない。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|K 合格|K 合格|—|

## 2. 座標変換と行列の48通り

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|242-264|行列の型と積|float4x4を返す。行ベクトルにワールド、ビュー、射影を左からこの順で掛ける。|[mme_portable.rs](../app/src/mme_portable.rs) / `constants`|確認済み|K 合格|K 合格|—|
|266-268|行列の接尾辞|逆行列、転置、逆行列の転置を区別する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|—|
|271-284|視点の指定|Object省略時はCamera。Lightはセルフシャドウの光源を使う。|[mme_portable.rs](../app/src/mme_portable.rs) / `constants`|確認済み|K 合格|K 合格|—|
|286-290|セルフシャドウ完全停止時|光源行列の正しさは仕様上保証されない。|[mme_portable.rs](../app/src/mme_portable.rs) / `constants`|対象外|対象外|対象外|停止時は保証外|
|257|WORLD / Camera|カメラでワールド変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDINVERSE / Camera|カメラでワールド変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDTRANSPOSE / Camera|カメラでワールド変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDINVERSETRANSPOSE / Camera|カメラでワールド変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEW / Camera|カメラで視野変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWINVERSE / Camera|カメラで視野変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWTRANSPOSE / Camera|カメラで視野変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWINVERSETRANSPOSE / Camera|カメラで視野変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTION / Camera|カメラで射影変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONINVERSE / Camera|カメラで射影変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONTRANSPOSE / Camera|カメラで射影変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONINVERSETRANSPOSE / Camera|カメラで射影変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEW / Camera|カメラでワールドと視野の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWINVERSE / Camera|カメラでワールドと視野の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWTRANSPOSE / Camera|カメラでワールドと視野の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWINVERSETRANSPOSE / Camera|カメラでワールドと視野の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTION / Camera|カメラで視野と射影の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONINVERSE / Camera|カメラで視野と射影の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONTRANSPOSE / Camera|カメラで視野と射影の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONINVERSETRANSPOSE / Camera|カメラで視野と射影の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTION / Camera|カメラで3行列の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONINVERSE / Camera|カメラで3行列の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONTRANSPOSE / Camera|カメラで3行列の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONINVERSETRANSPOSE / Camera|カメラで3行列の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLD / Light|光源でワールド変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDINVERSE / Light|光源でワールド変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDTRANSPOSE / Light|光源でワールド変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|257|WORLDINVERSETRANSPOSE / Light|光源でワールド変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEW / Light|光源で視野変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWINVERSE / Light|光源で視野変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWTRANSPOSE / Light|光源で視野変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|258|VIEWINVERSETRANSPOSE / Light|光源で視野変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTION / Light|光源で射影変換を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONINVERSE / Light|光源で射影変換の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONTRANSPOSE / Light|光源で射影変換の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|259|PROJECTIONINVERSETRANSPOSE / Light|光源で射影変換の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEW / Light|光源でワールドと視野の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWINVERSE / Light|光源でワールドと視野の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWTRANSPOSE / Light|光源でワールドと視野の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|260|WORLDVIEWINVERSETRANSPOSE / Light|光源でワールドと視野の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTION / Light|光源で視野と射影の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONINVERSE / Light|光源で視野と射影の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONTRANSPOSE / Light|光源で視野と射影の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|261|VIEWPROJECTIONINVERSETRANSPOSE / Light|光源で視野と射影の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTION / Light|光源で3行列の積を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONINVERSE / Light|光源で3行列の積の逆行列を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONTRANSPOSE / Light|光源で3行列の積の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|
|262|WORLDVIEWPROJECTIONINVERSETRANSPOSE / Light|光源で3行列の積の逆行列の転置を取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|行列の演算関係|

## 3. 材質・ライト・カメラ

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|293-308|DIFFUSE|Geometryで材質の拡散色、Lightで光の拡散色を返す。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|309|AMBIENT|材質またはライトの環境光色を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|310|EMISSIVE|材質の放射光成分を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|311|SPECULAR|材質または光源の鏡面反射色を返す。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|312|SPECULARPOWER|材質の鏡面反射の指数をfloatで返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|313|TOONCOLOR|トゥーンの影色を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PS 合格|PS 合格|—|
|314|EDGECOLOR|輪郭の描画時に輪郭色を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|315-316|GROUNDSHADOWCOLOR|地面影を描く際の色を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|318|トゥーンの参照座標|PMDのトゥーン画像の左下隅を読む。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|確認済み|PS 合格|PS 合格|—|
|320-321|成分数|指数はfloat、色はfloat3でRGB、float4でRGBAを返す。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|324-331|Objectの制約|GeometryとLightを区別する。指数、放射光、トゥーン色にはLightを使えない。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|TR 合格、PS 合格|TR 合格、PS 合格|—|
|333-347|色の使用例|3色の積と加算を使える。例でObjectを省く3色は描画中の材質を使う。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|349-352|描画対象による例外|輪郭色はedge、地面影色はshadowで有効。他の色はzplotとedgeでは保証外。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|対象外|対象外|対象外|保証範囲|
|355-359|POSITIONとDIRECTION|ワールド空間で位置・向きをfloat3またはfloat4として返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `constants`|確認済み|K 合格|K 合格|—|
|362-369|座標のObject|CameraとLightを明示して区別する。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|—|
|371-373|光源の位置|平行光源の逆方向の無限遠点として返す。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|w=0|

## 4. 材質画像・画面サイズ・時刻・入力

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|376-395|MATERIALTEXTURE|材質の通常画像を2Dサンプラーで読み、補間と折り返しを指定できる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `image`|確認済み|LI 合格|LI 合格|—|
|397-398|通常画像の例外|zplotとedgeでは値を保証しない。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|対象外|対象外|対象外|保証範囲|
|400-419|MATERIALSPHEREMAP|スフィアマップを2Dサンプラーで読む。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `image`|確認済み|LI 合格|LI 合格|—|
|421-422|スフィアの例外|zplotとedgeでは値を保証しない。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|対象外|対象外|対象外|保証範囲|
|424-443|MATERIALTOONTEXTURE|材質のトゥーン画像を2Dサンプラーで読み、端を固定できる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `image`|確認済み|PS 合格|PS 合格|—|
|445-447|トゥーンの例外|zplot、edge、トゥーンを使わないアクセサリは保証外。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|対象外|対象外|対象外|保証範囲|
|448|トゥーン未使用のPMD|白一色の画像を割り当てる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|確認済み|PM 合格|PM 合格|—|
|450|ADDINGTEXTURE|テクスチャに対する材質モーフの加算値を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|451|MULTIPLYINGTEXTURE|テクスチャに対する材質モーフの乗算値を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|452|ADDINGSPHERETEXTURE|スフィアに対する材質モーフの加算値を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|453|MULTIPLYINGSPHERETEXTURE|スフィアに対する材質モーフの乗算値を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|455-465|PMX材質モーフ|4種のfloat4を注釈なしで使える。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|467-468|値を参照できる役割|object_ssでの値だけを保証する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|対象外|対象外|対象外|保証範囲|
|469|アクセサリの定数|加算成分は全て0、乗算成分は全て1。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|472-477|VIEWPORTPIXELSIZE|描画領域の幅と高さをピクセル単位のfloat2で返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `constants`|確認済み|K 合格|K 合格|—|
|479-481|画面サイズの基準|オフスクリーンではその画面サイズを使い、内部の描画先を替えても元の大きさを保つ。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|AA 合格|AA 合格|—|
|483-490|ビューポートの寸法|幅、高さの順で指定し、注釈を必要としない。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|—|
|493-502|TIME|0Fからの経過秒をfloatで返す。45Fは1.5秒。|[mme_portable.rs](../app/src/mme_portable.rs) / `encode`|確認済み|C 合格、K 合格|C 合格、K 合格|—|
|504-505|ELAPSEDTIME|前回描画からの秒数を返す。60fpsの連番は1/60秒。|[mme_portable.rs](../app/src/mme_portable.rs) / `encode`|確認済み|U 合格、K 合格|U 合格、K 合格|24、25、30、50、60fpsの計算|
|507-510|SyncInEditMode|省略またはfalseは編集時に実時間、trueは編集時にもフレームを使う。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `tick`|確認済み|U 合格、K 合格|U 合格、K 合格|—|
|512-518|編集停止中の時刻|実時間指定時は再生していない間も経過時間を更新する。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `tick`|確認済み|U 合格|U 合格|停止時の経過秒|
|520-523|時間の使用例|同じFXで異なる同期設定を使える。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|—|
|525-526|前後のフレームへの移動|同期した差分秒は同一フレームで0、逆向きで負になり得る。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `viewer_frame`|確認済み|U 合格|U 合格|同じ時刻と負の差分|
|529-543|MOUSEPOSITION|描画領域中央が原点。左下は両軸−1、右上は両軸+1のfloat2。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `pointer`|確認済み|LI 合格|LI 合格|—|
|546|LEFTMOUSEDOWN|左ボタンの記録を独立に返す。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `pointer`|確認済み|U 合格、K 合格|U 合格、K 合格|—|
|547|MIDDLEMOUSEDOWN|中央ボタンの記録を独立に返す。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `pointer`|確認済み|U 合格、K 合格|U 合格、K 合格|—|
|548|RIGHTMOUSEDOWN|右ボタンの記録を独立に返す。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `pointer`|確認済み|U 合格、K 合格|U 合格、K 合格|—|
|550-558|ボタンの4成分|最後に押した位置2成分、現在の押下状態、最後に押した秒を返す。|[viewer.rs](../app/src/mme_portable/viewer.rs) / `pointer`|確認済み|U 合格、K 合格|U 合格、K 合格|—|
|560-566|マウスの使用例|注釈なしで位置と押下状態を分けて読める。|[effect.rs](../app/src/mme_portable/effect.rs) / `uniform`|確認済み|K 合格|K 合格|CLIは入力なし|

## 5. コントロールオブジェクト

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|569-578|CONTROLOBJECT|型ごとに対象から異なる値を得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|580-581|bool|指定対象が表示中かを返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|582-583|float|対象の拡大率を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|584-585|float3、float4|オブジェクトの移動成分を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|586-587|float4x4|ワールド変換を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|589-594|name|ファイル名だけで参照する。|[mme_portable.rs](../app/src/mme_portable.rs) / `control_target`|確認済み|K 合格、R 合格|K 合格、R 合格|—|
|596-597|(self)|割当先自身を参照する。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|V 合格、K 合格|V 合格、K 合格|—|
|599-602|(OffscreenOwner)|オフスクリーンの宣言元を描画中の参照元と区別する。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|V 合格|V 合格|—|
|604-607|item省略|型に応じた一般の値を使う。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|K 合格|K 合格|—|
|608-609|ボーン名|float3、float4では関節位置、float4x4では関節のワールド行列。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|610|表情名|floatで表情値を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|612|X|親への変換前の位置X。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|613|Y|親への変換前の位置Y。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|614|Z|親への変換前の位置Z。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|615|XYZ|位置3成分をまとめて得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|616|Rx|パネルの回転Xを得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|617|Ry|パネルの回転Yを得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|618|Rz|パネルの回転Zを得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|619|Rxyz|パネルの回転3成分を得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|620|Si|アクセサリのサイズを得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|621|Tr|アクセサリの透明度を得る。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|623|角度の単位|パネルの角度をラジアンで返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|624|サイズの単位|Siをパネルの10倍で返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|626-644|参照例|表示、拡大率、回転と角度換算、ボーン、表情を個別に取得する。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|LI 合格|LI 合格|—|
|646-648|モデルのワールド行列|PMDでは単位行列になる。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|649-650|アクセサリの拡大率|ワールド行列の第1行の長さを使う。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|
|651-653|欠落したXの拡大率|通常の拡大率は10。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|654|欠落したXの位置|原点を返し、4成分目は1。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|TV 合格|TV 合格|—|
|655|欠落したXの行列|3軸とも10倍、同次成分は1。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|656|欠落したXの特殊項目|全て0。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|657-658|欠落したPMDの拡大率|通常の拡大率は1。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|659|欠落したPMDの位置|原点を返し、4成分目は1。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|TV 合格|TV 合格|—|
|660|欠落したPMDの行列|単位行列を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|TV 合格|TV 合格|—|
|661|欠落したPMDのボーン座標|原点を返し、4成分目は1。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|662|欠落したPMDのボーン行列|単位行列を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|663|欠落したPMDの表情|0を返す。|[mme_portable.rs](../app/src/mme_portable.rs) / `sample`|確認済み|K 合格|K 合格|—|
|665-666|後から描く対象|描画順で後にあるオブジェクトにもアクセスできる。|[mme_portable.rs](../app/src/mme_portable.rs) / `control_target`|確認済み|R 合格|R 合格|—|
|668-669|同名の対象の優先順|参照元より前で最も近いものを使う。|[mme_portable.rs](../app/src/mme_portable.rs) / `control_target`|確認済み|R 合格|R 合格|—|
|670|前に同名がない場合|最後に描く同名のものを使う。|[mme_portable.rs](../app/src/mme_portable.rs) / `control_target`|確認済み|R 合格|R 合格|—|
|672-673|頂点がない対象|ボーンの位置を取得できない。|[mme_portable.rs](../app/src/mme_portable.rs) / `actor`|確認済み|R 合格|R 合格|—|

## 6. 画像と描画先の作成

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|676-685|通常テクスチャ|texture、texture2D、texture3D、textureCUBEを作成し、無関係なセマンティクスは無視してサンプラーから読む。|[asset.rs](../app/src/mme_portable/asset.rs) / `load`|確認済み|M 合格|M 合格|—|
|688-690|ResourceType|2D・3D・CUBEを型別の読み込みに振り分ける。|[asset.rs](../app/src/mme_portable/asset.rs) / `read`|確認済み|M 合格|M 合格|—|
|691|型の矛盾|宣言とResourceTypeの衝突を拒否する。|[asset.rs](../app/src/mme_portable/asset.rs) / `read`|確認済み|TR 合格|TR 合格|—|
|693-694|型の省略|textureの既定は2D。3DとCUBEには明示が要る。型付き宣言では省略できる。|[asset.rs](../app/src/mme_portable/asset.rs) / `read`|確認済み|M 合格|M 合格|—|
|696-699|ResourceName|FXの位置を基準に相対パスの画像を読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `load`|確認済み|M 合格|M 合格|許可したフォルダー内|
|698|BMP|ビットマップを読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `decode`|確認済み|TR 合格、TV 合格|TR 合格、TV 合格|24ビット|
|698|DDS|通常面・キューブ6面・ボリュームを格納順に読み込む。|[asset/dds.rs](../app/src/mme_portable/asset/dds.rs) / `Dds::read`|確認済み|M 合格、DDS 合格|M 合格、DDS 合格|D3D9形式とBC1～5などが対象。DX10の配列とBC6H・BC7は対象外。|
|698|DIB|ファイルヘッダーのないビットマップを読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `dib`|確認済み|M 合格|M 合格|24ビット|
|698|JPG|JPEGを読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `decode`|確認済み|TR 合格|TR 合格|—|
|698|PNG|PNGを読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `decode`|確認済み|PNG 合格|PNG 合格|—|
|698|TGA|TGAを読み込む。|[asset.rs](../app/src/mme_portable/asset.rs) / `decode`|確認済み|TR 合格、TV 合格|TR 合格、TV 合格|—|
|701-705|Width・Height・Depth|寸法を個別に指定する。奥行きは3D専用。|[asset.rs](../app/src/mme_portable/asset.rs) / `dimensions`|確認済み|M 合格|M 合格|—|
|707|指定の競合|個別指定、Dimensions、ViewportRatioは排他とする。|[asset.rs](../app/src/mme_portable/asset.rs) / `dimensions`|確認済み|TR 合格|TR 合格|—|
|709-710|通常画像の既定値|空の画像は各軸64ピクセル。|[asset.rs](../app/src/mme_portable/asset.rs) / `size`|確認済み|M 合格|M 合格|—|
|711|元画像の寸法|ファイル指定時は指定のない軸に元の大きさを使う。|[asset.rs](../app/src/mme_portable/asset.rs) / `size`|確認済み|M 合格|M 合格|—|
|713-717|Dimensions|2軸または3軸をまとめて指定する。3成分目は3D専用。|[asset.rs](../app/src/mme_portable/asset.rs) / `dimensions`|確認済み|M 合格|M 合格|—|
|719-724|ViewportRatio|幅と高さの倍率を別々に掛ける。1で等倍、2で倍寸。|[asset.rs](../app/src/mme_portable/asset.rs) / `dimensions`|確認済み|M 合格|M 合格|—|
|726-729|Formatの既定値|指定がなければA8R8G8B8相当を使う。|[channels.rs](../app/src/mme_portable/channels.rs) / `Color::parse`|確認済み|M 合格|M 合格|—|
|730-731|ファイルとFormat|元画像の形式を優先し、Formatは無視する。|[asset.rs](../app/src/mme_portable/asset.rs) / `read`|確認済み|M 合格、DDS 合格|M 合格、DDS 合格|GPUが32ビット浮動小数点のフィルターに非対応の場合、16ビットへ変換する。|
|733-736|形式の別名|接頭辞なし、FMT_付き、D3DFMT_付きの3通りを受け取る。|[asset.rs](../app/src/mme_portable/asset.rs) / `format_name`|確認済み|M 合格、T 合格、FM 合格|M 合格、T 合格、FM 合格|自作FXで3通りの表記を使用。機器固有の形式は保証外。|
|738-740|MipLevelsの省略・0|最小レベルまでの連鎖を生成する。|[asset.rs](../app/src/mme_portable/asset.rs) / `load`|確認済み|M 合格|M 合格|—|
|741|MipLevels=1|元のレベルだけを作る。|[asset.rs](../app/src/mme_portable/asset.rs) / `load`|確認済み|M 合格|M 合格|—|
|743-744|Levels|MipLevelsと同じ指定として扱う。|[asset.rs](../app/src/mme_portable/asset.rs) / `read`|確認済み|M 合格|M 合格|—|
|746-758|通常画像の使用例|sampler_stateの指定と画像サイズ変更を併用する。|[effect.rs](../app/src/mme_portable/effect.rs) / `sampler_code`|確認済み|M 合格|M 合格|—|
|761-768|RENDERCOLORTARGET|textureとtexture2Dを描画先にでき、描画後はサンプラーから読み出せる。|[playback.rs](../app/src/mme_portable/playback.rs) / `new`|確認済み|K 合格、T 合格|K 合格、T 合格|—|
|770-776|色の描画先の寸法|個別寸法、2次元の寸法、比率を選ぶ。省略時は画面と等倍。|[effect.rs](../app/src/mme_portable/effect.rs) / `dimensions`|確認済み|K 合格、T 合格|K 合格、T 合格|—|
|778-780|色の描画先の形式|省略時はA8R8G8B8。指定した形式で生成する。|[playback.rs](../app/src/mme_portable/playback.rs) / `new`|確認済み|T 合格、FM 合格、BL 合格|T 合格、FM 合格、BL 合格|サンプル数、フィルター、ブレンドに必要な条件をGPUが満たさない場合は16ビットで代用。実際の形式はactualに記録。|
|782-787|描画先のMipLevelsとLevels|指定なしと1は単一レベル、0で全レベル。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|FM 合格、T 合格|FM 合格、T 合格|—|
|789-802|描画先の使用例|画面等倍の色テクスチャを0番に設定し、描画結果を参照する。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|K 合格|K 合格|—|
|805-809|RENDERDEPTHSTENCILTARGET|深度ステンシル用に独立した描画先を確保する。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `make`|確認済み|A 合格、T 合格|A 合格、T 合格|—|
|811-812|深度の読み出し禁止|samplerから深度面を直接読ませない。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|TR 合格|TR 合格|—|
|814-816|深度の型|textureまたはtexture2Dに限る。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|A 合格、T 合格|A 合格、T 合格|—|
|818-822|深度面の寸法|通常画像と同じ寸法指定を使い、既定は等倍。|[asset.rs](../app/src/mme_portable/asset.rs) / `depth_dimensions`|確認済み|T 合格、J 合格|T 合格、J 合格|int3は第3成分が1のときに受け付ける。|
|824-826|深度面のFormat|既定はD24S8。深度専用形式ではステンシルを使わない。|[channels.rs](../app/src/mme_portable/channels.rs) / `Depth::parse`|確認済み|T 合格、Z 合格|T 合格、Z 合格|D32はGPUの32ビット浮動小数点面に保存する。|
|828-837|深度面の使用例|拡大した名前付きの深度面を結び付ける。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `make`|確認済み|TR 合格|TR 合格|—|

## 7. アニメーション・別画面・画素の参照

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|840-847|ANIMATEDTEXTURE|textureまたはtexture2Dでフレームか指定変数に合わせて画像を切り替える。|[animation.rs](../app/src/mme_portable/animation.rs) / `update`|確認済み|C 合格|C 合格|シーク位置を0→4→10→15→18→7Fの順で変更。|
|849-853|ResourceName必須|GIFとAPNGを区別し、各フレームの表示時間を使う。|[animation.rs](../app/src/mme_portable/animation.rs) / `decode`|確認済み|C 合格|C 合格|—|
|855-858|Offset|秒単位で開始を遅らせる。既定は0秒。|[animation.rs](../app/src/mme_portable/animation.rs) / `instant`|確認済み|C 合格|C 合格|—|
|860-863|Speed|指定倍率で時間を進める。既定は1倍。|[animation.rs](../app/src/mme_portable/animation.rs) / `instant`|確認済み|C 合格|C 合格|—|
|865-867|SeekVariable|指定パラメーターの変化で表示時刻を選ぶ。|[animation.rs](../app/src/mme_portable/animation.rs) / `instant`|確認済み|J 合格|J 合格|—|
|869|省略時の同期|編集中もフレーム同期のTIMEを使う。|[animation.rs](../app/src/mme_portable/animation.rs) / `instant`|確認済み|C 合格|C 合格|—|
|871-880|使用例|アクセサリの拡大率をSeekVariableにできる。|[animation.rs](../app/src/mme_portable/animation.rs) / `instant`|確認済み|J 合格|J 合格|—|
|882-883|描画頻度の不足|時刻に応じて途中のフレームを飛ばす。|[animation.rs](../app/src/mme_portable/animation.rs) / `index`|確認済み|C 合格|C 合格|—|
|884|大きなAPNG|MMEではGB単位の画像を扱える場合がある。|[apng.rs](../app/src/mme_portable/apng.rs) / `Player`|確認済み|Q 合格|Q 合格|1,073,742,110バイトの仮想入力で2枚目を復号。時刻に応じてフレームを順に読む。|
|887-896|OFFSCREENRENDERTARGET|指定条件で対象を描き、textureまたはtexture2D経由で参照できる。|[playback.rs](../app/src/mme_portable/playback.rs) / `new`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|898-904|別画面の寸法|通常画像と同じ指定で、既定は等倍。|[effect.rs](../app/src/mme_portable/effect.rs) / `dimensions`|確認済み|K 合格|K 合格|—|
|906-908|別画面の形式|既定はA8R8G8B8。|[playback.rs](../app/src/mme_portable/playback.rs) / `new`|確認済み|K 合格|K 合格|—|
|910-915|別画面のMipLevelsとLevels|省略か1で単一レベル、0で全レベルを生成する。|[playback.rs](../app/src/mme_portable/playback.rs) / `new`|確認済み|TR 合格|TR 合格|—|
|917-919|ClearColor|指定した4成分で自動消去する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|K 合格|K 合格|—|
|921-923|ClearDepth|指定した深度で自動消去する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|確認済み|AA 合格|AA 合格|—|
|925-928|AntiAlias|既定は無効。指定時は対応形式で複数サンプルを使い、追加のメモリを確保する。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `new`|確認済み|AA 合格|AA 合格|—|
|930-932|Description|割当画面で説明を読める。|[output.rs](../app/src/mme_portable/output.rs) / `trace`|確認済み|AA 合格|AA 合格|割当画面に渡すDescriptionをAPIで検査。実画面の目視は対象外。|
|934-943|DefaultEffect|ファイル名とFXの組を順に調べ、最初に一致したものを採用する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|945|ワイルドカード|任意長の*と任意の1文字の?を使える。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `matches`|確認済み|K 合格|K 合格|—|
|946-947|self|この別画面を宣言したFXの対象自身に一致させる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|LI 合格|LI 合格|—|
|949-950|相対パス|参照元FXの場所から材質FXを解決する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|AA 合格、BL 合格|AA 合格、BL 合格|許可したフォルダー内|
|952-953|none|対象を非表示にせず標準の材質で描画する。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|K 合格|K 合格|—|
|952-953|hide|対象を描画しない。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|K 合格|K 合格|—|
|954-955|main_default|オブジェクトに対応するFXまたはEMDの自動割当を用いる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|LI 合格|LI 合格|自動選択の対象は許可されたFXフォルダー内にあるファイル。|
|957-970|別画面の使用例|自己と指定アクセサリを除外し、残りを材質FXで描く。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `resolve`|確認済み|AA 合格、LI 合格|AA 合格、LI 合格|—|
|972-978|TEXTUREVALUE|float4配列で画素を取得し、頂点シェーダーからも利用できる。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|TV 合格、TR 合格|TV 合格、TR 合格|—|
|980-982|TextureName|参照先となるテクスチャのパラメーター名を必須とする。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|TV 合格、TR 合格|TV 合格、TR 合格|—|
|984-994|添字の順序|2次元では縦、横の順に、1次元では連番で読む。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|TV 合格、TR 合格|TV 合格、TR 合格|—|
|995-996|レジスタ上限|原本では約200画素が目安。|[texel_values.rs](../app/src/mme_portable/texel_values.rs)|確認済み|TV 合格、TR 合格|TV 合格、TR 合格|1次元514要素と2次元2×257要素の末尾まで実機で確認。|
|997-999|一致しない寸法|配列と画像の寸法が違う場合や環境依存の拡大は保証外。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|対象外|対象外|対象外|保証範囲|
|1000-1001|取得時刻|フレーム開始時の画像を使い、同フレーム中の書換えは次回に反映する。|[playback.rs](../app/src/mme_portable/playback.rs) / `begin_frame`|確認済み|C 合格|C 合格|24Fの書き込みを30F、30Fの書き込みを31Fで取得。|

## 8. FX全体の指定・特殊変数・頂点番号

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|1003-1010|STANDARDSGLOBAL|float Scriptに0.8を指定しFX全体の設定を宣言する。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|K 合格|K 合格|標準の名前はScript。互換性のため別名も受け付ける。|
|1013-1016|ScriptOutput|省略時も指定時もcolorだけを使う。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1018-1023|ScriptClass / object|省略時はobjectで対象形状を描く。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格|K 合格|—|
|1024|scene|スクリーンバッファを描く。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格|K 合格|—|
|1025-1028|sceneorobject|形状描画と画面描画を併用できる。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|A 合格|A 合格|—|
|1030|objectで禁止|Draw=Bufferを受理しない。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|S 合格|S 合格|—|
|1031|sceneで禁止|Draw=Geometryを受理しない。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|S 合格|S 合格|—|
|1032|両方を許可|sceneorobjectは両方を実行する。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|A 合格|A 合格|—|
|1034-1039|ScriptOrder / standard|省略時はstandard。オブジェクト描画で実行する。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格|K 合格|—|
|1040|preprocess|通常描画に先行して処理する。|[mme_portable.rs](../app/src/mme_portable.rs) / `encode`|確認済み|F 合格|F 合格|—|
|1041|postprocess|対象を描いた後に処理する。|[playback.rs](../app/src/mme_portable/playback.rs) / `encode`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1043-1044|前処理の優先関係|ポスト処理の冒頭から外部描画命令までがプリ処理に先行する。|[mme_portable.rs](../app/src/mme_portable.rs) / `encode`|確認済み|F 合格|F 合格|—|
|1046-1049|Scriptの省略|Techniqueの宣言順で検索する。|[script.rs](../app/src/mme_portable/script.rs) / `choose`|確認済み|H 合格|H 合格|—|
|1051-1054|Techniqueのリスト|疑問符の後をコロンで分け、優先順位を指定する。|[script.rs](../app/src/mme_portable/script.rs) / `choose`|確認済み|F 合格|F 合格|—|
|1056-1057|Techniqueの単独指定|1つの名前だけを指定できる。|[script.rs](../app/src/mme_portable/script.rs) / `choose`|確認済み|F 合格|F 合格|—|
|1060-1067|通常の宣言例|objectとstandardの組で形状を描く。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|B 合格、PM 合格|B 合格、PM 合格|—|
|1069-1074|ポスト処理の宣言例|sceneとpostprocessの組でスクリーンを描く。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1077-1079|特殊パラメーター|セマンティクスのない宣言を名前と型で認識する。|[effect.rs](../app/src/mme_portable/effect.rs) / `named_binding`|確認済み|K 合格|K 合格|—|
|1081-1083|parthf|モード1でfalse、2でtrue。|[effect.rs](../app/src/mme_portable/effect.rs) / `named_binding`|確認済み|LI 合格|LI 合格|—|
|1085-1086|spadd|加算スフィアの場合にtrue。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|1088-1090|transp|表示メニューの半透明化が有効ならtrue。|[effect.rs](../app/src/mme_portable/effect.rs) / `named_binding`|確認済み|PS 合格|PS 合格|表示の半透明化はパラメーター transp の0と1で切り替える。|
|1092-1094|use_texture|材質が画像を使用するかを返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|1096-1099|use_spheremap|サブテクスチャを含むスフィアの有無を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|1101-1103|use_subtexture|PMXのサブテクスチャが有効な場合だけtrue。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|1105-1107|use_toon|モデルでtrue、アクセサリでfalse。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|L 合格|L 合格|—|
|1109-1111|opadd|オブジェクトの加算合成設定を返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格|PM 合格|—|
|1113-1114|VertexCount|現在の対象の頂点数を整数で返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|K 合格|K 合格|—|
|1116-1117|SubsetCount|現在の対象の材質数を整数で返す。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `constants`|確認済み|PM 合格、PS 合格|PM 合格、PS 合格|—|
|1119-1123|特殊パラメーター使用例|真偽値と整数値を名前で同時に取得する。|[effect.rs](../app/src/mme_portable/effect.rs) / `named_binding`|確認済み|PS 合格|PS 合格|—|
|1125-1126|特殊パラメーターの例外|object、object_ss以外では保証外。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `render`|対象外|対象外|対象外|保証範囲|
|1129-1134|_INDEX|頂点シェーダーで頂点番号をint入力として受け取る。|[effect.rs](../app/src/mme_portable/effect.rs) / `function`|確認済み|K 合格|K 合格|—|
|1136-1146|_INDEXの例|頂点数で割った値を出力に使える。|[effect.rs](../app/src/mme_portable/effect.rs) / `function`|確認済み|K 合格|K 合格|—|
|1148-1150|番号の精度|MMEのfloat経由で2の24乗を超える値は保証外。|[effect.rs](../app/src/mme_portable/effect.rs) / `function`|対象外|対象外|対象外|整数の頂点IDを使用|
|1153-1168|MME_MIPMAP|ミップ対応時に定義し条件付きのフィルター宣言を有効にする。|[compiler.rs](../app/src/mme_portable/compiler.rs) / `preprocess`|確認済み|PS 合格|PS 合格|—|

## 9. スクリプトの描画命令

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|1171-1183|Scriptの実行順序|TechniqueとPassの命令列を上から順に実行する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格|A 合格|—|
|1185-1186|Techniqueでの省略|記述した順に全Passを実行する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1187|Passでの省略|Draw=Geometryを実行する。|[script.rs](../app/src/mme_portable/script.rs) / `pass`|確認済み|K 合格|K 合格|—|
|1190-1193|RenderColorTargetと0|色の第1出力先を変更する。番号のない指定と0は同義。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|A 合格、T 合格|A 合格、T 合格|—|
|1194|RenderColorTarget1|色の第2出力先を変更する。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|O 合格|O 合格|—|
|1195|RenderColorTarget2|色の第3出力先を変更する。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|O 合格|O 合格|—|
|1196|RenderColorTarget3|色の第4出力先を変更する。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|O 合格|O 合格|—|
|1198-1202|同時出力の条件|追加の色出力先は0番と組にする。深度面も同じ寸法を使う。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `make`|確認済み|O 合格|O 合格|—|
|1204-1205|出力先の指定と解除|色の描画先を名前で指定する。空なら既定面に戻す。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|K 合格、T 合格|K 合格、T 合格|—|
|1207-1208|描画先の保持|再指定までTechnique内で同じ割当を使う。|[script.rs](../app/src/mme_portable/script.rs) / `pass`|確認済み|A 合格|A 合格|—|
|1210-1216|RenderDepthStencilTarget|宣言した深度面を名前で指定し、空なら既定に戻す。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|A 合格、T 合格|A 合格、T 合格|—|
|1218-1223|ClearSetColor|float4の名前で次回の消去色を設定する。設定だけでは消去しない。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|V 合格|V 合格|—|
|1225-1230|ClearSetDepth|floatの名前で次回の深度を設定する。設定だけでは消去しない。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|V 合格|V 合格|—|
|1232-1235|Clear=Color|設定済みの色で現在の描画先を消去する。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `run`|確認済み|A 合格|A 合格|—|
|1237-1240|Clear=Depth|設定済みの値で現在の深度を消去する。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `run`|確認済み|A 合格、T 合格|A 合格、T 合格|—|
|1242-1245|ScriptExternal=Color|Technique内で他のオブジェクトを描く。|[playback.rs](../app/src/mme_portable/playback.rs) / `encode`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1247-1248|外部描画の制約|postprocessの場合だけ許可する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|S 合格|S 合格|—|
|1250-1253|外部描画の入力先|選んだ色の描画先にシーンの結果を渡す。|[playback.rs](../app/src/mme_portable/playback.rs) / `encode`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1255|外部描画の回数|postprocessのTechnique内で1回だけ実行する。|[script.rs](../app/src/mme_portable/script.rs) / `build`|確認済み|S 合格|S 合格|—|
|1257-1260|Pass|Techniqueのスクリプトで名前を指定して実行する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格、K 合格|A 合格、K 合格|—|
|1262-1263|暗黙実行の禁止|Techniqueに命令列がある場合、呼び出していないPassは実行しない。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格|A 合格|—|
|1265-1269|LoopByCount、LoopEnd|Technique内で区間を指定回数繰り返す。|[effect.rs](../app/src/mme_portable/effect.rs) / `commands`|確認済み|A 合格、C 合格|A 合格、C 合格|—|
|1271-1273|繰り返しの型|int、bool、floatの値を回数として使う。|[iteration.rs](../app/src/mme_portable/iteration.rs) / `read`|確認済み|S 合格、L 合格、C 合格、A 合格|S 合格、L 合格、C 合格、A 合格|—|
|1274|ループの入れ子|ループの内側に別のループを置ける。|[iteration.rs](../app/src/mme_portable/iteration.rs) / `next`|確認済み|U 合格、L 合格|U 合格、L 合格|—|
|1276-1288|使用例|繰り返したPassの後、ループ外のPassを実行する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格|A 合格|—|
|1290-1293|LoopGetIndex|ループ内のカウンターを指定したパラメーターに代入する。|[effect.rs](../app/src/mme_portable/effect.rs) / `commands`|確認済み|A 合格、L 合格|A 合格、L 合格|—|
|1295-1298|Draw=Geometry|Pass内の命令で形状を描く。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|A 合格|A 合格|—|
|1300-1302|形状描画の省略と制約|Passでの省略は形状描画。scene指定は形状描画禁止。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|S 合格|S 合格|—|
|1304-1307|Draw=Buffer|Pass内で描画先の全面を覆う矩形を描く。|[attachments.rs](../app/src/mme_portable/attachments.rs) / `quad`|確認済み|A 合格、K 合格|A 合格、K 合格|—|
|1309-1311|画面描画の制約|プリ・ポストで使い、objectでは禁止する。|[script.rs](../app/src/mme_portable/script.rs) / `draw`|確認済み|S 合格|S 合格|—|
|1313-1315|RenderPort|MME自身が未対応と明記。命令の動作を推定しない。|[script.rs](../app/src/mme_portable/script.rs) / `set`|対象外|対象外|対象外|MME未対応|
|1318-1322|連続文字列|空白を挟んだ隣接するリテラルは連結して解釈する。|[effect.rs](../app/src/mme_portable/effect.rs) / `value`|確認済み|T 合格|T 合格|—|
|1323-1335|スクリプトの使用例|色と深度の指定・消去後に外部描画を行い、出力先を戻して矩形を描く。|[playback.rs](../app/src/mme_portable/playback.rs) / `encode`|確認済み|A 合格、D 実行|A 合格、D 2件実行|—|

## 10. 補足の用例と例外

|原本の行|項目|期待する動作|実装箇所|対応状況|Windows|Mac|残りの条件・注記|
|---|---|---|---|---|---|---|---|
|1338-1347|標準シェーダーの選択|指定のない描画対象だけ標準シェーダーを使う。|[standard.rs](../app/src/mme_portable/standard.rs) / `complete`|確認済み|K 合格|K 合格|—|
|1349-1360|本体だけを選ぶ例|object_ssだけがある場合、他は標準の各処理になる。|[standard.rs](../app/src/mme_portable/standard.rs) / `complete`|確認済み|ST 合格|ST 合格|—|
|1362-1373|シェーダー未指定のPass|頂点とピクセルの各段階で未指定なら標準を使う。|[standard.rs](../app/src/mme_portable/standard.rs) / `compile`|確認済み|ST 合格|ST 合格|—|
|1376-1385|空のTechnique|選ばれた役割では描画を行わない。|[script.rs](../app/src/mme_portable/script.rs) / `build`|確認済み|K 合格|K 合格|—|
|1388-1408|表示状態でのPass切替|boolを0回または1回のループとして使う。|[iteration.rs](../app/src/mme_portable/iteration.rs) / `read`|確認済み|R 合格、S 合格、L 合格|R 合格、S 合格、L 合格|—|
|1411-1415|shared|通常はファイルごとに独立し、指定した同名の値を共有する。|[effect.rs](../app/src/mme_portable/effect.rs) / `parse`|確認済み|K 合格、J 合格、TV 合格|K 合格、J 合格、TV 合格|—|
|1417-1419|共有の条件|両宣言にsharedが必要。名前、型、セマンティクスが一致するものだけ共有する。|[playback.rs](../app/src/mme_portable/playback.rs) / `inherit`|確認済み|F 合格、V 合格、TV 合格|F 合格、V 合格、TV 合格|—|
|1421-1435|属性の継承|読み手がサイズ等を省略した共有画像は書き手と同じ画像を参照する。|[playback.rs](../app/src/mme_portable/playback.rs) / `inherit`|確認済み|C 合格|C 合格|—|
|1438-1445|条件分岐|use_textureを使う条件式とTechniqueの振り分けを実装できる。|[geometry.rs](../app/src/mme_portable/geometry.rs) / `group`|確認済み|PS 合格|PS 合格|—|
|1448-1453|uniform|コンパイル時引数から関数の定数を決める。|[effect.rs](../app/src/mme_portable/effect.rs) / `function`|確認済み|H 合格|H 合格|—|
|1455-1480|uniformの使用例|同じ関数を真偽の引数で別々にコンパイルする。|[effect.rs](../app/src/mme_portable/effect.rs) / `function`|確認済み|H 合格|H 合格|—|
|1483-1490|日本語のファイル参照|Shift-JISで書いた画像名、オブジェクト名を認識する。|[compiler.rs](../app/src/mme_portable/compiler.rs) / `preprocess`|確認済み|LI 合格|LI 合格|—|
|1493-1503|ポスト処理の宣言|STANDARDSGLOBAL、color、scene、postprocessを組み合わせる。|[script.rs](../app/src/mme_portable/script.rs) / `standards`|確認済み|K 合格、D 実行|K 合格、D 2件実行|—|
|1506-1516|手順1|色と深度面を選択して消去色と深度を反映する。|[script.rs](../app/src/mme_portable/script.rs) / `set`|確認済み|A 合格、V 合格、D 実行|A 合格、V 合格、D 2件実行|—|
|1518-1522|手順2|前処理・対象・他の後処理を入力先に描画する。|[mme_portable.rs](../app/src/mme_portable.rs) / `encode`|確認済み|F 合格|F 合格|—|
|1524-1530|手順3|既定面を復帰して入力画像を複数のPassで処理する。|[script.rs](../app/src/mme_portable/script.rs) / `technique`|確認済み|A 合格、D 実行|A 合格、D 2件実行|—|
