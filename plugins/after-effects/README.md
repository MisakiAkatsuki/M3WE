# After Effects 用プラグイン

[macOS での導入とビルド](../../docs/macos.md#after-effects-と連携する) を用意しています。Windows では用途に合わせて、必要な方だけをビルドできます。

| フォルダー | 対象 | 実行時に使うもの |
|---|---|---|
| [m3we-link](m3we-link/README.md) | M3WE Importer と M3WE Link | M3WE 本体。標準のフッテージ読み込みには任意の MediaCore プラグインも使います |
| [mmd-link](mmd-link/README.md) | MMD Importer & Exporter と MMD Link | 同じフォルダーに置く MMDFileHost。M3WE 本体は不要です |
| [shared](shared/) | 両製品で共有する読み込み、描画、AE との通信、スクリプト | ビルド時に各製品に組み込まれます |

## Windows で導入する

After Effects と Premiere Pro を終了してインストーラーを実行します。プラグインは管理者の許可を得て `C:\Program Files\Adobe\Common\Plug-ins\7.0\MediaCore` に導入します。一度のインストールで、この PC の対応するすべての After Effects から利用できます。

- **M3WE Link** には、同じユーザーでインストールした M3WE 本体が必要です。
- **MMD Link** は、必要な描画プログラムを同梱しています。M3WE 本体を導入せずに使えます。
- 更新は各製品の新しいインストーラーから行います。本体の更新で AE 用ファイルは置き換わりません。手動配置したコピーが残っている場合は、いったん Plug-ins の外に移してください。
- 削除は Windows の「設定」→「アプリ」から、削除するプラグインを選びます。更新や削除はすべてのバージョンに反映されます。

## ビルドの準備

1. Windows x64 用の Visual C++ ビルドツールと Windows SDK を用意します。
2. [After Effects SDK](https://developer.adobe.com/after-effects/) を別途入手し、Examples フォルダーを環境変数 `AE_SDK_EXAMPLES` に設定します。
3. 描画エフェクトには [CUDA Toolkit](https://developer.nvidia.com/cuda-toolkit) が必要です。環境変数 `CUDA_PATH` を確認します。
4. M3WE の標準フッテージ読み込みも使う場合は、[Premiere Pro SDK](https://developer.adobe.com/premiere/) の Examples を環境変数 `PR_SDK_EXAMPLES` に設定します。
5. 上の表から該当する製品を選び、各 README のビルド手順に従います。共通の [build.ps1](build.ps1) は製品ごとに出力先を分けます。インストール先には書き込みません。

MMDFileHost のエントリーポイントは [app/src/mmd_file_host.rs](../../app/src/mmd_file_host.rs) です。本体のファイル読み込み・描画処理を共有し、`mmd-io` を有効にした場合だけビルドできます。本体の通常ビルドでこのプログラムは生成されません。

## Windows 用インストーラーの作成

本体のパッケージ作成で導入した NSIS を使います。別の場所にある場合は `-MakeNsis` で makensis.exe を指定します。本体と各プラグインをビルドした後、リポジトリのルートから実行します。

```powershell
./deploy/windows/Build-LinkInstallers.ps1 -Test
./deploy/windows/Build-LinkInstallers.ps1
```

`-Product M3WE` または `-Product MMD` を指定すると片方だけ作成できます。`-Test` は一時フォルダーのみにファイルを置き、更新・使用中のファイル保護・削除を確認します。通常の出力先は `app/target/release/bundle/after-effects` です。標準読み込み用の `ImporterM3WE.prm` はビルド済みの場合に単体で出力します。

SDK、生成した実行ファイル、モデル・モーション、作品データはリポジトリに含めません。SDK と配布物の利用条件は別途確認してください。
