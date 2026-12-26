# M3WE と MMD Link のインストーラー

Windows x64 と Apple シリコン搭載 Mac が対象です。インストーラーは日本語と英語に対応しています。

| 配布物 | 内容 |
|---|---|
| M3WE 統合版 | 本体と、選択した After Effects 用プラグイン。M3WE Link は初期選択、MMD Link は任意です。 |
| MMD Link 単体版 | PMM の読み込み、VMD の読み書きに使うプラグインと描画プログラム。M3WE 本体のインストールは不要です。 |

Windows では登録済みの After Effects 25 以降を検出します。本体は現在のユーザーに導入します。プラグインは管理者の許可を得て、PC 内の各バージョンで共用する `C:\Program Files\Adobe\Common\Plug-ins\7.0\MediaCore` に導入します。Mac では本体を `~/Applications`、プラグインをホーム内の Adobe MediaCore に入れます。統合版のプラグイン選択は標準の場所にある After Effects 2025～2030 を対象にします。

## 1. 各 OS でプラグインをビルドする

Windows 版と Mac 版のビルド手順がそろった同じ main のコミットを使います。Python 3.10 以降と Node.js 24 が必要です。SDK は Git 管理の外に置き、環境変数 `AE_SDK_EXAMPLES` にその OS 用の Examples ディレクトリを指定します。

- Windows は [開発環境](../plugins/after-effects/README.md)と PowerShell 7.5 以降を用意し、`./deploy/windows/Build-Rust.ps1 -Product MMDFileHost` の後に `python deploy/ae_payload.py build` を実行します。
- Mac は `npm ci --prefix app`、`bash app/scripts/build-macos.sh`、`python3 deploy/ae_payload.py build` の順に実行します。

出力先は `app/target/release/ae-input` です。表示された SHA-256 を控えます。同じ出力を残して再作成するには、`build` の後に新しい保存先を指定します。

受け渡し用 ZIP に入るのは 4 本分のモジュールと版・コミット情報だけです。Mac のモジュールには Info.plist とリソースも含みます。SDK、ビルド用ツール、サンプル、任意の Premiere Pro 用ファイルは送信しません。MMDFileHost は Actions で同じコミットから生成します。

## 2. インストーラーを作成する

1. 配布に使うリリースとは別に、同じリポジトリに受け渡し専用の非公開の下書きを用意します。中身を確認した ZIP だけを添付し、各ファイルのアセット ID を確認します。下書きは公開しません。
2. Actions で **M3WE and MMD Link installers** を選び、main から手動実行します。対象 OS の欄に `アセットID:SHA-256` を入力します。両方を指定すると並列で実行します。空欄の OS はスキップします。
3. Actions は受け取ったファイルのハッシュ、コミット、版、OS、収録ファイルと製品名を確認します。異なる版の入力は使えません。
4. 成果物は 7 日間保存されます。各 OS の統合版と単体版を `SHA256SUMS` に照らして確認します。配布時は本体更新用の一覧と重複しないよう、確認用ファイル名を OS ごとに分けます。

公開前に両言語での表示、導入と削除、本体がない環境での MMD Link の起動、[Adobe の権利表記](ae-notices.md)と手元の SDK の条件を確認してください。ワークフローはインストーラーを自動公開せず、本体の更新情報も変更しません。
