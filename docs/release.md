# Windows・macOS 版の配布手順

本体のインストーラー、更新情報、After Effects 用の配布物を同じ日付で管理します。一般向けの配信開始は、両方の配布物と更新情報の検証後に個別に判断します。

## 版を決める

版名は日本時間の日付とその日のビルド番号です。2026 年 12 月 25 日の最初の版を例にすると、表記は次のようになります。

| 用途 | 表記 |
|---|---|
| アプリの表示 | `2026.12.25.1` |
| 配布物の版名、Git タグ | `20261225.1`、`v20261225.1` |
| 本体のファイル名 | `M3WE_20261225.1_x64-setup.exe` |
| Cargo、npm、Windows、更新情報の内部番号 | `26.1225.1` |

次の版を作るときだけ、リポジトリのルートで `node deploy/calendar.mjs next` を実行します。同日ならビルド番号を 1 つ増やし、翌日以降は 1 に戻します。日付とビルド番号を決めてあるときは `next YYYYMMDD N` で指定できます。1 月 1 日の内部番号の中央は `101` です。

本体やインストーラー、配布用 ZIP を修正するときは版番号を上げ、公開済みのファイルはそのまま残します。

## 変更履歴の書き方

[変更履歴](../CHANGELOG.md)に `## 20261229.5` のような版名の見出しを加え、その版で変更した内容だけを `### 日本語` と `### English` の順で書きます。同じ日に公開した前の版の文章は、配布時に自動で集約されます。

- 画面上の機能名や設定名を使い、どの操作で何が変わるかを簡潔に書きます。
- 箇条書きは一文ごとに行を分け、日本語は句点、英語はピリオドで終えます。
- 日本語・英語ともに、変更のない設定や動作の説明は省きます。補足は、プラグインの更新手順など利用者の操作や判断に必要な内容に絞ります。
- 不具合の修正では、発生条件と利用者が確認できる症状を説明します。複数のモデルに共通する問題を、検証用のモデル名や特定の部位に限定して説明しないようにします。
- 公開前に、日英の各項目で対象や条件が一致し、実際に修正した範囲を正しく伝えているか確認します。

リポジトリのルートで `node deploy/release.mjs notes` を実行し、GitHub Releases に掲載する日英の全文を確認します。過去の版を指定する場合は `node deploy/release.mjs notes 20261229.3` のように実行します。この例では、12 月 29 日のビルド 3、2、1 の順に各版の見出しと変更点が表示されます。

最新版で「ヘルプ」→「更新を確認…」を開くと、「最新のバージョンです。」の下に「最近の更新」が表示されます。取得済みの更新情報から、最新版を先頭に最大 5 版分の変更点を表示します。

更新がある場合は、起動中の版より新しい変更点だけが日付をまたいで新しい順に並びます。「このバージョンをスキップ」で通知を止めた版も、適用するまでは対象です。たとえば 2026.12.28.2 から 2026.12.29.5 に更新する場合は、2026.12.29.5 から 2026.12.28.3 までの 6 版分が表示されます。

更新情報 `latest.json` の `history` には初回公開版以降の変更点を版ごとに収録します。ファイル全体の上限は 256 KiB です。履歴が 224 KiB を超える場合は版の境目で区切り、`historyBefore` に記録した版の更新情報から続きを読み込みます。従来のアプリ用の `notes` には最新の 1 版分を掲載し、日英合わせて 5,000 文字を超える場合はその版の GitHub Releases への案内を掲載します。

## 署名を使わずにビルドを確認する

[ビルド環境](../README.md)を準備し、Node.js 24 と PowerShell 7 で実行します。クリーンな作業場所を使ってください。

```powershell
npm ci --prefix app
node deploy/calendar.mjs test
node deploy/release.mjs label
node deploy/test-transfer.mjs
node deploy/inventory.mjs
./deploy/windows/Build-Windows.ps1 -Mode Candidate
```

インストーラーと `SHA256SUMS` は `app/target/release/bundle/windows` に生成されます。依存先を変えた場合は `node deploy/notices.mjs` で第三者ソフトウェアの表記を更新し、変更内容を確認します。ビルド時は `--check` で差異を検出します。

### MME と Slang の同梱

Windows の配布ビルドは `mme-runtime` を有効にします。`Prepare-MME.ps1` が [Slang 2026.24.2](https://github.com/shader-slang/slang/releases/tag/v2026.24.2) と [Microsoft.DXSDK.D3DX 9.29.952.8](https://www.nuget.org/packages/Microsoft.DXSDK.D3DX/9.29.952.8) を取得し、SHA-256 を照合します。既にある ZIP と NuGet パッケージを使う場合は、ビルド前にそれぞれ `M3WE_SLANG_ARCHIVE` と `M3WE_D3DX_ARCHIVE` に絶対パスを設定します。D3DX はビルド用のヘッダーとインポートライブラリだけを使います。

- Windows の本体と同じ場所に `slangc.exe`、`slang-compiler.dll`、`slang-glsl-module.dll` があり、`Slang/` にライセンスと通知が入っていることを確認します。`./deploy/windows/Prepare-MME.ps1 -VerifyDirectory <展開先>` で全ファイルを公式 ZIP と照合できます。
- Mac は [macOS の手順](macos.md) で Slang を準備します。更新用の書庫に本体・Finder 拡張・コンパイラー・通知がそろっていることも確認します。
- 両 OS とも `M3WE_SLANGC` を外し、分離した配布版で信頼できる検証用作品を確認します。保存済みの FX が許可前に動かないこと、許可後の `--mme-check` で描画が反映されること、実行ファイルと同じ場所にキャッシュが増えないことを確認します。

[Windows checks](../.github/workflows/check.yml) は main 向けの PR と main への変更で通常テストを実行します。同じリポジトリ内の PR と main では、別の Windows ランナーが本体をパッケージ化し、インストール、ファイル関連付け、作品の保存・再読込、削除を確認します。成果物の保存期間は 7 日です。テスト用ランナーのインストールスクリプトを普段の PC で実行しないでください。

## 本体の自動更新を準備する

自動更新では、Windows と Mac の本体にそれぞれ署名ファイル（`.sig`）を付けます。OS のコード署名とは別に、ファイル名、版番号、時刻を含む署名を検証します。M3WE は [GitHub Releases の更新情報](https://github.com/MisakiAkatsuki/M3WE/releases/latest/download/latest.json)から対応する本体を選びます。転送先はこのリポジトリの版別 URL と GitHub の配布用サーバー上の同じリポジトリのファイルに限ります。

配布用ビルドでは `Build-Rust.ps1` が開発環境のパスを置き換えます。パッケージに含める実行ファイル、プラグイン、インストーラーに個人フォルダーのパスや証明書が残っている場合は検査で止まります。MMD Link の補助プログラムも[専用の手順](../plugins/after-effects/mmd-link/README.md)で作成してください。

### ローカルで配布物を作る

- 配信用の鍵を持つ Windows アカウントで `./deploy/windows/Build-Windows.ps1 -Mode Local` を実行し、続いて `node deploy/release.mjs verify` を実行します。
- 鍵は `%LOCALAPPDATA%\M3WE-Release\updater.key.dpapi` に現在のユーザー用として暗号化して保管します。対応する公開鍵と [Windows 設定](../app/tauri.windows.conf.json)の `pubkey` が一致しない場合は署名を中止します。鍵をリポジトリ、ログ、成果物に含めないでください。
- [Initialize-Signing.ps1](../deploy/windows/Initialize-Signing.ps1) は新しい配信元を初めて用意するときだけ使用します。既存の鍵を失った場合、新しい鍵で署名した版は従来のアプリで検証できません。アカウントの廃止や PC 交換の前に復旧方法を確保してください。

### Windows と Mac の更新情報をまとめる

両方の本体を同じソースと版番号でビルドします。更新用ファイルには各 OS の本体とエクスプローラーまたは Finder の拡張を含めます。After Effects プラグインやモデルは含めません。

1. 上の手順で Windows 用の本体と検証用ファイルを用意します。この時点の `latest.json` は Windows 単体の検査にだけ使います。
2. Apple シリコンの Mac で [本体をビルド](macos.md)し、リポジトリのルートで次のコマンドを実行します。空の出力先を指定してください。

```sh
python3 app/scripts/package-update-macos.py app/target/release/bundle/macos/M3WE.app /tmp/m3we-updates
```

3. 出力された `.app.tar.gz` だけを配布担当の Windows に渡します。SHA-256 は別の経路で照合します。Windows 側では Python 3.11 以降、Node.js 24、PowerShell 7.2 以降と本体の npm 依存パッケージが必要です。`py` で Python を起動できない場合は、次の手順で `-Python` に実行ファイルのパスを指定します。
4. Windows でパスと版名を実際の値に置き換え、`$macSha256` に Mac で控えたハッシュを設定して実行します。指定した出力先がすでにある場合は処理を中止します。

```powershell
./deploy/windows/Prepare-Updates.ps1 -WindowsDirectory app/target/release/bundle/windows -MacArchive ./incoming/M3WE_20261226.1_aarch64.app.tar.gz -MacSha256 $macSha256 -Destination ./updates
node deploy/release.mjs verify-stage ./updates
```

Mac のアーカイブは、展開や実行をせずに内容、権限、版番号、アプリと拡張の識別子、SHA-256 を検査します。両方のファイルの署名と版番号が一致すると、版ごとのサブフォルダー、共通の `latest.json` と `SHA256SUMS` ができます。これらのコマンドで配信は始まりません。

### GitHub Releases で公開する

公開するたびに両 OS で同じソースをビルドし、インストーラーと本体の更新を実機で確認します。配信用の秘密鍵と After Effects SDK は手元に置きます。GitHub に渡すのは、完成したインストーラーと署名済みの更新用ファイルです。

1. [統合版と MMD Link 単体版](link-installers.md)を両 OS で作ります。空の `inputs` フォルダーに次の 8 点だけを用意します。以下は `20261227.3` の例です。

| 用途 | ファイル |
|---|---|
| Windows の統合版と単体版 | `M3WE_20261227.3_x64-full-setup.exe`、`MMDLink_20261227.3_x64-setup.exe` |
| Mac の統合版と単体版 | `M3WE_20261227.3_arm64.pkg`、`MMDLink_20261227.3_arm64.pkg` |
| 更新用の本体と署名 | `updates/v20261227.3/` 内の `.exe`、`.app.tar.gz` と、それぞれの `.sig` |

2. 次のコマンドで配布用 ZIP を作ります。出力先に新しいフォルダー名を指定します。各 ZIP のインストーラーと日英の README、両 OS の更新署名、版番号、変更履歴を確認します。最後に表示される `inputs-sha256: …` は、検証した 8 点の名前とハッシュをまとめた照合値です。

```powershell
$label = node deploy/release.mjs label
py -3 deploy/publish.py prepare ./inputs ./candidate
```

3. GitHub CLI で、添付ファイルを受け渡す下書きを 1 件作ります。タグ名には `transfer-` と版名を指定し、この下書きは公開しません。既存の同名の下書きを使う場合は不足分だけを追加します。

```powershell
$repo = 'MisakiAkatsuki/M3WE'
$files = (Get-ChildItem -LiteralPath ./inputs -File).FullName
gh release create "transfer-$label" --repo $repo --draft --title "M3WE $label build inputs" --notes "Build inputs" @files
```

4. 公開を決めたら、検証したソースが main の先端にあることを確認します。`$digest` には手順 2 の 64 桁の値を指定します。**次のタグを push すると一般公開と自動更新の配信が始まります。**

```powershell
git fetch origin main
git tag -a "v$label" origin/main -m "M3WE $label" -m "inputs-sha256: $digest"
git push origin "refs/tags/v$label"
```

5. [Publish Windows and macOS](../.github/workflows/release.yml) がタグと main、下書きの 8 点と照合値を確認し、Linux で ZIP と更新情報を作ります。新しいリリースに 4 本の ZIP、更新用の本体 2 点、`latest.json` がそろい、GitHub のハッシュと一致すると公開します。タグの push で起動しなかった場合は、実行中の処理と公開用の下書きがないことを確認してから、同じタグを指定して `gh workflow run release.yml --repo $repo --ref "v$label"` を実行できます。
6. [最新版](https://github.com/MisakiAkatsuki/M3WE/releases/latest)とサイトから各 ZIP を取得し、更新を確認します。配布物の原本を保管し、受け渡しに使った `transfer-` の下書きだけを削除します。

### 旧版からの移行

20261227.2 以前の本体は公式サイトの `/program/m3we/updates/latest.json` を読みます。ここには GitHub Releases に対応した 20261227.3 の情報を残し、同じ場所の `v20261227.3/` に両 OS の更新用本体を維持します。旧版は転送先を追えないため、どちらも HTTPS で直接配信します。以後の更新先は GitHub Releases です。

移行用の更新情報を復元するときは、20261227.3 のソースと元の署名済みファイル 4 点を使います。`legacy/v20261227.3/` に 4 点を置き、`node deploy/release.mjs legacy ./legacy` と `node deploy/release.mjs verify-legacy ./legacy` を実行します。先に本体 2 点を配信してハッシュを確認し、最後に `latest.json` を配置します。

## 本体と After Effects 用プラグインをまとめて配布する

[統合版と MMD Link 単体版の作成手順](link-installers.md)を参照してください。本体の自動更新には上記の本体専用インストーラーを使い、プラグインの選択画面がある統合版は初回導入用に配布します。

個別の Windows 用インストーラーは[プラグインの手順](../plugins/after-effects/README.md)で作成できます。任意の MediaCore 用ファイル `ImporterM3WE.prm` は別途扱います。配布ページのハッシュとサイズは、実際に配布するファイルから取得してください。

## 更新が止まったとき

- ダウンロード中に中止した場合は、処理が終わるのを待ってから再試行します。通信や署名の確認に失敗した段階では、インストール済みの実行ファイルはそのままです。
- 署名や番号が合わない場合は配布を止め、元のビルド、公開鍵、変更履歴と配布物を再確認します。検証を無効にして配信しないでください。
- すでに更新した版に問題がある場合は、原因を修正した版に新しい番号を付けて再配布します。古い番号への上書きインストールは無効です。作業を再開する前に保存した作品と参照素材を保全してください。
