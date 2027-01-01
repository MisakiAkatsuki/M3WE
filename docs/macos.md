# macOS 版の使い方

Apple シリコンを搭載した Mac と macOS 13 以降を対象にしています。本体は Metal で描画します。Windows の DXR は使えません。編集画面のキャプチャー機能は macOS 14.4 以降で利用でき、画面収録の許可が必要な場合があります。

## MME の利用

シーンに追加した MME エフェクトのシェーダー変換には、本体に同梱の Slang を使います。利用者が SDK をインストールしたり、環境変数を設定したりする必要はありません。信頼できる FX のみ実行してください。Windows 専用の Direct3D 9 モードは Mac では使えません。

## 本体をビルドする

Xcode とコマンドラインツール、Rust（バージョンは [rust-toolchain.toml](../app/rust-toolchain.toml) を参照）、Node.js 24、npm、Python 3.10 以降、CMake（確認版 3.31.6）、Ninja（確認版 1.11.1）を用意します。リポジトリのルートから次のコマンドを実行します。

```sh
cd app
npm ci
python3 scripts/slang_macos.py --fetch
./scripts/build-macos.sh
```

初回のみ `--fetch` で [Slang 2026.24.2](https://github.com/shader-slang/slang/releases/tag/v2026.24.2) と固定した依存ソースを取得し、SHA-256 を照合します。公式 SDK の実行ファイルは macOS 26 以降向けなので、SDK からはライセンスと通知だけを使います。シェーダー変換に必要な `slangc` は macOS 13 向けに静的リンクしてビルドします。ビルドの並列数は CMake と Ninja の設定に従います。必要に応じて `CMAKE_BUILD_PARALLEL_LEVEL` で指定できます。

M3WE は HLSL を入力に使います。アプリ内へのキャッシュ書き込みを防ぐため、展開した一時ソースの `source/slangc/main.cpp` で GLSL 入力の初期化を無効にします。変更内容はアプリ内の `Contents/Resources/Slang/M3WE-build.txt` に記載します。

同じ入力で再ビルドする場合は `target/slang/archives` を残し、`--fetch` を外すとオフラインで準備できます。準備済みのコンパイラーは `build-macos.sh` が再利用します。本体と更新用アーカイブのどちらにも `Contents/MacOS/slangc` と `Contents/Resources/Slang/` の通知が必要です。配布前に `M3WE_SLANGC` を設定していない状態で、信頼できる検証用作品に対する `--mme-check` を実行し、アプリ内にファイルが増えていないことも確認してください。

`app/target/release/bundle/macos/M3WE.app` が生成されます。本体と一緒に、MMD Link 用の `app/target/release/MMDFileHost` もビルドします。本体の起動にこの補助プログラムは不要です。本体、補助プログラム、AE プラグインには Apple シリコンのリンカーが自動で生成する匿名の署名だけを使います。Finder の拡張 2 本だけはサンドボックスのために Xcode の「ローカル実行用」の匿名の自動署名を使います。このビルドに開発者証明書や公証は使用しません。

1. `M3WE.app` をホームの「アプリケーション」またはシステムの「アプリケーション」に置きます。更新前に本体と After Effects を終了してください。
2. アプリをダブルクリックして起動します。作品は「ファイル」から開くか、Finder で `.m3we` を開きます。複数の版がある場合は「このアプリケーションで開く」で選択してください。
3. 編集操作は[本体の使い方](../app/README.md)を参照してください。保存は ⌘S、取り消しは ⌘Z、やり直しは ⇧⌘Z です。タブの移動は ⌃Tab と ⌃⇧Tab です。

## トラックパッドで操作する

「表示」→「トラックパッドの設定」を開きます。初期設定では、2本指で平行移動、Option を押しながら2本指で視点を回転、ピンチでズームします。スクロール操作が「自動判定」のときは、2本指とマウスホイールを別々に扱います。ホイールの回転でズーム、Shift を押しながらの回転で平行移動します。

2本指の操作と Option 併用時の操作には、平行移動・視点の回転・ズームを割り当てられます。速さや向きは動作ごとに変えられます。画面下の試し操作欄で反応を確かめてから「OK」を押してください。設定はこの Mac に保存されます。「初期設定に戻す」を押した後でも、キャンセルすれば変更前の設定を保てます。

## M3WE を更新する

「ヘルプ」→「更新を確認…」で、インストールしている版と新しい版の有無を確認できます。初期設定では、前回の確認から 24 時間以上たった後に初めて起動したときにも確認します。

「ダウンロード」を選ぶと、M3WE がファイルを取得し、署名と版番号を確認します。作業中の作品をすべて保存し、ほかの M3WE と M3WE Link を使用中の After Effects を閉じてから「再起動して更新」を選んでください。After Effects 用プラグインは別途インストーラーで更新します。

ディスクイメージ内や書き込み権限のない場所では更新できません。自分のアカウントで書き込める「アプリケーション」フォルダーに本体を置いてください。更新用アーカイブの作成方法は[配布手順](release.md)にあります。

## Finder で作品を確認する

「M3WE」→「設定…」（`⌘,`）を開きます。macOS のバージョンによっては「環境設定…」と表示されます。「ファイルと保存」で、保存時のフレーム、代表フレーム、シーン一覧から画像を選べます。初期設定では、手動で保存すると長辺 640 ピクセル以下の画像が `.m3we` に入ります。「すべて保存」では、変更のある作品ごとに画像を作ります。画像を外すには「作品ファイルにサムネイルを保存する」をオフにしてから保存し直します。

Finder のアイコンプレビューを有効にするとサムネイルが表示されます。ファイルを選び、スペースキーを押すと Quick Look で確認できます。拡張を無効にしている場合は「システム設定」の Quick Look の項目で M3WE の拡張を確認してください。

アプリを移動したあとも書類のアイコンしか表示されない場合は、アプリを置いた場所を確認し、次の手順で拡張を再登録できます。システム側に置いた場合は、先頭の行を `app="/Applications/M3WE.app"` に置き換えてください。

```sh
app="$HOME/Applications/M3WE.app"
pluginkit -a "$app/Contents/PlugIns/M3WEThumbnail.appex"
pluginkit -a "$app/Contents/PlugIns/M3WEPreview.appex"
```

画像は作品の一部として保存されるため、作品を渡した相手にも見えます。Finder は作品の先頭にある画像だけを使います。外付けドライブのモデルやテクスチャは読み込みません。背面のタブや描画中の作品では、保存するキーとベイク済みの動きを使い、出力カメラから画像を作ります。物理演算の再計算は行いません。画像の生成に失敗した場合も作品の保存は続きます。以前の作品や画像のない作品には、再保存すると画像を付けられます。コマンドラインで画像付きの複製を作る場合は `M3WE --save-as SCENE NEW_FILE.m3we --thumbnail` を使います。通常の `--save-as` では画像を付けません。

## After Effects と連携する

Apple シリコン用の After Effects と Mac 版 After Effects SDK を用意します。SDK の `Examples` フォルダーを環境変数 `AE_SDK_EXAMPLES` に設定します。上記の本体ビルド後、同じ `app` フォルダーで実行してください。

```sh
export AE_SDK_EXAMPLES="/path/to/AfterEffectsSDK/Examples"
../plugins/after-effects/build-macos.sh
```

`app/target/release/AfterEffects` に次の 2 フォルダーが生成されます。After Effects を終了し、使うフォルダーをそのまま `~/Library/Application Support/Adobe/Common/Plug-ins/7.0/MediaCore/` に配置してください。同じプラグインを複数の場所に置かないでください。

| フォルダー | 使える機能 | 必要なもの |
|---|---|---|
| `M3WE Importer` | [M3WE の読み込みとリンク](../plugins/after-effects/m3we-link/README.md) | `M3WE.app` を `~/Applications` または `/Applications` に配置 |
| `MMD Importer & Exporter` | [PMM の読み込み、VMD の読み書き](../plugins/after-effects/mmd-link/README.md) | 補助プログラムを内蔵した 2 つのプラグインのみ |

After Effects を起動し、「ファイル → 読み込み」から対象のプロジェクトまたはモーションを選びます。M3WE と PMM はプロジェクト用のメニューから読み込みます。Windows 用の Premiere Pro インポーターは含まれません。Metal を使用できる環境ではフレームを GPU に直接転送します。直接転送が使えない場合は CPU 経由で受け渡します。

取り外すときは After Effects を終了し、配置したフォルダーだけを移動します。リンク先の作品と素材は別に保存してください。

## Windows との作品の受け渡し

モデル、テクスチャ、モーション、音声は同梱しません。作品と参照素材の位置関係を保ってフォルダーごとコピーしてください。別のドライブにしかない素材や見つからない素材は移動先で再指定します。同じ表示にするには両方の環境に同じ書体を用意してください。動画は macOS の AVFoundation で読み込みます。本体から出力した無圧縮 AVI など、標準機能で開けない 24 ビット・32 ビットの非圧縮 RGB 動画にも対応します（単一 RIFF の AVI）。
