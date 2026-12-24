# Windows 版の配布手順

本体のインストーラー、更新情報、After Effects 用の配布物を同じ日付で管理します。一般向けの配信開始は、ビルドと署名の完了後に個別に判断します。

## 版を決める

版名は日本時間の日付とその日のビルド番号です。2026 年 12 月 25 日の最初の版を例にすると、表記は次のようになります。

| 用途 | 表記 |
|---|---|
| アプリの表示 | 20261225（ビルド1） |
| 配布物の版名、Git タグ | `20261225.1`、`v20261225.1` |
| 本体のファイル名 | `M3WE_20261225.1_x64-setup.exe` |
| Cargo、npm、Windows、更新情報の内部番号 | `26.1225.1` |

次の版を作るときだけ、リポジトリのルートで `node deploy/calendar.mjs next` を実行します。同日ならビルド番号を 1 つ増やし、翌日以降は 1 に戻します。日付とビルド番号を決めてあるときは `next YYYYMMDD N` で指定できます。1 月 1 日の内部番号の中央は `101` です。

[変更履歴](../CHANGELOG.md)に新しい版名を見出しとして加えます。たとえば `## 20261225.1` の下に利用者向けの変更点を書きます。ここが更新画面と配布ページに使われます。同じ版名の公開ファイルは差し替えず、修正時は番号を上げます。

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

[Windows checks](../.github/workflows/check.yml) は main 向けの PR と main への変更で通常テストを実行します。同じリポジトリ内の PR と main では、別の Windows ランナーが本体をパッケージ化し、インストール、ファイル関連付け、作品の保存・再読込、削除を確認します。成果物の保存期間は 7 日です。テスト用ランナーのインストールスクリプトを普段の PC で実行しないでください。

## 署名付き更新の準備

本体、プラグイン、インストーラーに個人の証明書を付けません。自動更新には、インストーラーとは別の匿名の署名ファイル（`.sig`）を使います。記録するのは時刻、ファイル名、版番号です。M3WE は GitHub Releases の `latest.json` を確認し、取得先、署名、内部番号が一致する Windows x64 用の更新だけを適用します。

配布用ビルドでは `Build-Rust.ps1` が開発環境のパスを置き換えます。パッケージに含める実行ファイル、プラグイン、インストーラーに個人フォルダーのパスや証明書が残っている場合は検査で止まります。MMD Link の補助プログラムも[専用の手順](../plugins/after-effects/mmd-link/README.md)で作成してください。

### ローカルで配布物を作る

- 配信用の鍵を持つ Windows アカウントで `./deploy/windows/Build-Windows.ps1 -Mode Local` を実行し、続いて `node deploy/release.mjs verify` を実行します。
- 鍵は `%LOCALAPPDATA%\M3WE-Release\updater.key.dpapi` に現在のユーザー用として暗号化して保管します。対応する公開鍵と [Windows 設定](../app/tauri.windows.conf.json)の `pubkey` が一致しない場合は署名を中止します。鍵をリポジトリ、ログ、成果物に含めないでください。
- [Initialize-Signing.ps1](../deploy/windows/Initialize-Signing.ps1) は新しい配信元を初めて用意するときだけ使用します。既存の鍵を失った場合、新しい鍵で署名した版は従来のアプリで検証できません。アカウントの廃止や PC 交換の前に復旧方法を確保してください。

### GitHub で下書きを作る

1. `windows-release` 環境のアクセス権と承認方法を確認します。配信を許可する段階で、ローカル版と同じ署名鍵を `TAURI_SIGNING_PRIVATE_KEY`、必要に応じてパスワードを `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` として保護された環境に登録します。DPAPI で保護したファイル自体は署名ツールに渡せません。
2. main の対象コミットで **Windows checks** が成功したことを確認します。PR の実行結果は使えません。成果物が期限切れの場合は、同じコミットで再度確認が必要です。
3. main で [Prepare signed draft](../.github/workflows/release.yml) を手動実行します。`version` には版名、`checks` には上記の実行 ID を指定します。コミットとハッシュの照合後、検証済みのファイルに署名し、未公開のリリースを作成します。
4. インストーラー、`.exe.sig`、`latest.json`、`SHA256SUMS` と変更履歴を照合します。更新情報の URL はタグとファイル名の両方に一致する必要があります。リポジトリが非公開の間や下書きの間は、一般ユーザーには配信されません。

## After Effects 用の配布物

[プラグインの手順](../plugins/after-effects/README.md)に従い、同じ版のソースと各 SDK を用意した環境でビルドします。専用インストーラーのテスト後に M3WE Link と MMD Link を別々に用意します。本体の更新先にはプラグインを指定しません。任意の MediaCore 用ファイルは Adobe 共通フォルダーに影響するため、導入条件を明示します。

GitHub の自動ビルドの対象は本体と単体描画プログラムです。サイトで案内する AE 用のファイルは同じリリースの下書きに別途添付します。`M3WELink_日付.番号_x64-setup.exe`、`MMDLink_日付.番号_x64-setup.exe`、必要に応じて `ImporterM3WE.prm` を確認します。本体の `SHA256SUMS` と混同しないよう、AE 版の一覧には別のファイル名を付けます。配布ページのハッシュとサイズは、実際に配布するファイルから取得してください。

## 更新が止まったとき

- ダウンロード中に中止した場合は、処理が終わるのを待ってから再試行します。通信や署名の確認に失敗した段階では、インストール済みの実行ファイルはそのままです。
- 署名や番号が合わない場合は配布を止め、元のビルド、公開鍵、変更履歴と配布物を再確認します。検証を無効にして配信しないでください。
- すでに更新した版に問題がある場合は、原因を修正した版に新しい番号を付けて再配布します。古い番号への上書きインストールは無効です。作業を再開する前に保存した作品と参照素材を保全してください。
