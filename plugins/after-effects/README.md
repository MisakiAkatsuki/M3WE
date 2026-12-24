# After Effects 用プラグイン

[macOS での導入とビルド](../../docs/macos.md#after-effects-と連携する) を用意しています。Windows では用途に合わせて、必要な方だけをビルドできます。

| フォルダー | 対象 | 実行時に使うもの |
|---|---|---|
| [m3we-link](m3we-link/README.md) | M3WE Importer と M3WE Link | M3WE 本体。標準のフッテージ読み込みには任意の MediaCore プラグインも使います |
| [mmd-link](mmd-link/README.md) | MMD Importer & Exporter と MMD Link | 同じフォルダーに置く MMDFileHost。M3WE 本体は不要です |
| [shared](shared/) | 両製品で共有する読み込み、描画、AE との通信、スクリプト | ビルド時に各製品に組み込まれます |

## ビルドの準備

1. Windows x64 用の Visual C++ ビルドツールと Windows SDK を用意します。
2. [After Effects SDK](https://developer.adobe.com/after-effects/) を別途入手し、Examples フォルダーを環境変数 `AE_SDK_EXAMPLES` に設定します。
3. 描画エフェクトには [CUDA Toolkit](https://developer.nvidia.com/cuda-toolkit) が必要です。環境変数 `CUDA_PATH` を確認します。
4. M3WE の標準フッテージ読み込みも使う場合は、[Premiere Pro SDK](https://developer.adobe.com/premiere/) の Examples を環境変数 `PR_SDK_EXAMPLES` に設定します。
5. 上の表から該当する製品を選び、各 README のビルド手順に従います。共通の [build.ps1](build.ps1) は製品ごとに出力先を分けます。インストール先には書き込みません。

MMDFileHost のエントリーポイントは [app/src/mmd_file_host.rs](../../app/src/mmd_file_host.rs) です。本体のファイル読み込み・描画処理を共有し、`mmd-io` を有効にした場合だけビルドできます。本体の通常ビルドでこのプログラムは生成されません。

SDK、生成した実行ファイル、モデル・モーション、作品データはリポジトリに含めません。SDK と配布物の利用条件は別途確認してください。
