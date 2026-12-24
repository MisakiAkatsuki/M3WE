# macOS 版の使い方

Apple シリコンを搭載した Mac と macOS 13 以降を対象にしています。本体は Metal で描画します。Windows の DXR は使えません。編集画面のキャプチャー機能は macOS 14.4 以降で利用でき、画面収録の許可が必要な場合があります。

## 本体をビルドする

Xcode とコマンドラインツール、Rust（バージョンは [rust-toolchain.toml](../app/rust-toolchain.toml) を参照）、Node.js 24、npm、Python 3 を用意します。リポジトリのルートから次のコマンドを実行します。

```sh
cd app
npm ci
./scripts/build-macos.sh
```

`app/target/release/bundle/macos/M3WE.app` が生成されます。本体と一緒に、MMD Link 用の `app/target/release/MMDFileHost` もビルドします。本体の起動にこの補助プログラムは不要です。ビルド時には Apple シリコンのリンカーが自動で生成する匿名の署名だけを使います。開発者証明書、公証、インストーラーは使いません。

1. `M3WE.app` をホームの「アプリケーション」またはシステムの「アプリケーション」に置きます。更新前に本体と After Effects を終了してください。
2. アプリをダブルクリックして起動します。作品は「ファイル」から開くか、Finder で `.m3we` を開きます。複数の版がある場合は「このアプリケーションで開く」で選択してください。
3. 編集操作は[本体の使い方](../app/README.md)を参照してください。保存は ⌘S、取り消しは ⌘Z、やり直しは ⇧⌘Z です。タブの移動は ⌃Tab と ⌃⇧Tab です。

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
