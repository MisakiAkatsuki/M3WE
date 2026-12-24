# MMD Importer & Exporter

[macOS 版の導入方法](../../../docs/macos.md#after-effects-と連携する) を参照してください。このページのインストールとビルドの手順は Windows 用です。

After Effects で PMM を開き、VMD のモーションを読み書きできます。M3WE 本体や M3WE Importer は不要です。

## 導入

After Effects を終了し、`MMD Importer & Exporter` フォルダーを、使用する After Effects の `Support Files\Plug-ins` にコピーします。以下の 3 ファイルは同じフォルダーに置いてください。すでに読み込まれている場合は、重複して配置しないでください。

| ファイル | 役割 |
|---|---|
| `MMD Importer & Exporter.aex` | 「ファイル」メニューで PMM と VMD を読み込み、VMD を書き出す |
| `MMD Importer - Render.aex` | **MMD Link** で PMM の映像をコンポジションに表示する |
| `MMDFileHost.exe` | PMM と VMD の解析、描画、VMD の生成。プラグインから自動的に起動 |

取り外すときは After Effects を終了し、自分で配置したフォルダーだけを取り外します。別の PC でプロジェクトを開く場合も、この 3 ファイルと元の素材が必要です。`MMDFileHost.exe` は Windows x64 用の Microsoft Visual C++ ランタイム（`MSVCP140.dll`）を使用します。

## PMM の映像を使う

1. **ファイル → 読み込み → MMD Project (.pmm)...** から PMM を選びます。PMM が参照するモデル、テクスチャ、ステージも読み込める場所に置いてください。
2. 映像レイヤーを選んで F3 キーを押し、**MMD Link** を開きます。**Scene Settings → Camera** で **MMD Camera** を選ぶと PMM のカメラ、**Comp Camera** を選ぶとコンポジションのカメラで描画します。ライトは **Lights** で個別に指定できます。
3. **ファイル → 保存** で AEP に保存します。リンク先は平面素材のコメント欄に記録されます。この欄を消さないでください。音声は AE に別途読み込みます。

**Render Settings → Render Pass** で映像やマット、深度などを切り替えられます。特定のモデルだけを表示する場合は **Models → Choose...** でモデルを選び、**Visibility** を **Selected Only** にします。番号を直接指定する場合は **Source Indices** を開きます。

PMM の変更は保存後に反映されます。すぐに確認したいときは **Linked File → Reload** を押します。**Open Folder** で元の PMM があるフォルダーを開けます。映像を複製するときは、エフェクトを付けたレイヤーを複製します。

## マルチフレームレンダリングと GPU

MMD Link は AE のマルチフレームレンダリングに対応しています。必要に応じて最大 2 つの `MMDFileHost.exe` で別々のフレームを描画します。AE のプロジェクト設定で **GPU アクセラレーション（CUDA）** を選ぶと、AE と MMDFileHost が同じ NVIDIA GPU 上で画像を共有できる場合に、フレームを直接受け渡します。M3WE 本体は不要です。[色深度と動作環境の詳細](../m3we-link/README.md#マルチフレームレンダリングと-gpu)

## VMD の使い方

**ファイル → 読み込み → MMD Motion (.vmd)...** で VMD を選びます。「読み込み先」で現在のコンポジション名を確認するか、新規コンポジションを選んでください。コンポジションを開いていないときは新規に作成します。ファイルに含まれる項目だけが表示されます。

読み込み画面は After Effects の表示言語が日本語のときは日本語、それ以外のときは英語です。英語の画面では **Import Into** で読み込み先を選びます。エフェクトの項目名はどちらの環境でも英語です。

- **モデルを動かす**　先に PMM の映像レイヤーを 1 つ選び、「モデルにモーションを適用」をオンにして対象モデルを指定します。VMD は PMM の 0 F から適用され、同じ素材を使うレイヤーにも反映されます。元の PMM は変更しません。
- **AE でボーンや表情のキーを編集する**　「AE で編集するキー」で必要な項目を選びます。Ctrl キーを押しながら複数選択できます。ボーンは 3D ヌルの位置と X・Y・Z 回転、モーフはヌルのスライダーにコピーします。移動量は MMD の 1 単位を 100 ピクセル、モーフは 1 を 100% として扱います。
- **AE のカメラやライトを作る**　カメラやライトを含む VMD を選びます。AE のカメラレイヤーと平行ライトに 30 fps でキーを作成します。PMM を開いていなくても新規コンポジションを作れます。

ヌルにコピーしたキーは、リンク先と独立して編集できます。変更をモデルに反映するには、下記の手順で新しい VMD を書き出し、対象の PMM に適用します。ボーンの値は元のポーズからの移動量と回転です。ワールド座標で位置を追いかけたいときは、PMM レイヤーの **Models** でモデルを選び、**Extract to AE → Layer Type** を **Bone Null** にします。**Choose...** でボーンを選び、**Create Layers** を押します。

## VMD に書き出す

**ファイル → 書き出し → MMD Motion (.vmd)...** で種類を選び、新しいファイル名を指定します。既存のファイルには書き込みません。

| 種類 | 出力するデータ |
|---|---|
| カメラ・ライト | ワークエリアかコンポジション全体。先頭を 0 F として 30 fps で記録します。平行ライトが複数ある場合は、その時点で有効な最上段の 1 灯を使います。 |
| 選択したボーン・モーフ | 同じ VMD から作成したヌルを選びます。選択した項目のキーを更新し、それ以外の項目は元の VMD から引き継ぎます。元の VMD とヌルのコメント欄が必要です。 |

カメラとライトは、書き出す全区間で選んだ種類のレイヤーが有効になるようにしてください。VMD の画角は 1 度単位です。平行投影は読み込み時に長い焦点距離のカメラで近似し、書き出し時は透視投影になります。

ボーンの位置は次元を分割せず、回転は X・Y・Z 回転を使います。AE の親子関係やエクスプレッションをボーンの動きとして書き出す機能はありません。AE の補間カーブは変換しません。元と同じ時刻のボーンキーには元の補間を使い、新しい時刻にはリニア補間を使います。VMD は標準形式で書き出すため、独自の拡張データは引き継ぎません。

## ソースからビルドする

Windows x64 の開発環境で、リポジトリのルートから次を実行します。Visual C++ の x64 ビルドツールと After Effects SDK の Examples が必要です。

描画用の `.aex` をビルドするには NVIDIA CUDA Toolkit が必要です。環境変数 `CUDA_PATH` または `-Cuda` で Toolkit のフォルダーを指定します。確認した環境は CUDA Toolkit 12.9 と Visual Studio 2022 です。CUDA のカーネルは `.aex` に含まれます。読み込み用の `.aex` だけを作る場合は `-Target Import` で CUDA のコンパイルを省けます。

```powershell
Push-Location app
cargo build --release --locked --features mmd-io --bin MMDFileHost
Pop-Location
.\plugins\after-effects\build.ps1 -Product MMD -Sdk $env:AE_SDK_EXAMPLES
```

出力先は `app\target\release\AfterEffects\MMD Importer & Exporter` です。
