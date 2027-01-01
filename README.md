# M3WE

M3WE は、モデルにモーションや表情を付け、複数のシーンをつないで映像を書き出す Windows・macOS 向けの 3D アニメーション編集ソフトです。

| 使いたい機能 | ソースと手順 |
|---|---|
| モーション・表情・カメラの編集、コンポジット、書き出し | [M3WE](app/README.md) |
| シーンに MME エフェクトを追加する | [編集画面での操作](docs/guide.ja.md#mmeエフェクトをシーンに追加する) · [CLI と MCP](docs/mme-runtime.md) |
| After Effects で M3WE の作品を開く | [M3WE Link](plugins/after-effects/m3we-link/README.md) |
| After Effects で PMM を開き、VMD を読み書きする | [MMD Link](plugins/after-effects/mmd-link/README.md) |

[操作ガイド・よくある質問](docs/guide.ja.md) · [User guide and FAQ](docs/guide.en.md) · [変更履歴](CHANGELOG.md)

[Windows 版の導入](docs/windows.md) · [macOS 版の導入](docs/macos.md) · [ファイル形式と他ソフトとの受け渡し](docs/interchange.ja.md)

## 本体をビルドする

Apple シリコンの Mac は [macOS 版のビルドと導入](docs/macos.md) を参照してください。以下は Windows の手順です。

Windows x64、Rust の MSVC ツールチェーン、Visual Studio の C++ ビルドツール、Windows SDK、Node.js と npm が必要です。起動には WebView2 と対応する GPU ドライバーを使います。

```powershell
Set-Location app
npm ci
npm run desktop
```

実行ファイルは `app\target\release\M3WE.exe` に生成されます。素材を用意していないときは空のシーンから始められます。モデル、モーション、音声、作例は同梱していません。

上記の開発用ビルドでは MME は無効です。MME を有効にして Slang を同梱するには、[配布用のビルド手順](docs/release.md#署名を使わずにビルドを確認する)を使います。配布版を使う方が Slang を別途インストールする必要はありません。

[After Effects 用プラグイン](plugins/after-effects/README.md)は任意でビルドできます。本体をビルドするだけなら Adobe SDK や CUDA Toolkit は不要です。

インストーラーの作成、日付とビルド番号の設定、本体の自動更新の準備は [Windows・macOS 版の配布手順](docs/release.md) を参照してください。

## ライセンス

- 自作のソースコードは [MIT ライセンス](LICENSE) です。Copyright (c) 2026 MisakiAkatsuki
- [ロゴとアイコン](app/assets/README.md)は MIT の対象外です。手元でのビルド・実行に利用できます。
- [第三者ソフトウェアの表記とソースの入手先](THIRD_PARTY_NOTICES.txt)を同梱しています。別途入手する SDK や各ファイル形式の仕様書、利用する素材には、それぞれの利用条件が適用されます。
