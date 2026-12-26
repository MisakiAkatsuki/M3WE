# M3WE の分散レンダリング

保存した作品のフレームを複数のマシンに割り振り、1つの PNG 連番にまとめられます。`--dispatch` でジョブと描画素材を用意し、各マシンでは `--render-task` で担当区間を描画します。M3WE からキューへの投入やアップロードは行いません。

## 1台で試す

分散レンダリングに対応した M3WE のあるフォルダーで PowerShell を開きます。`cut.m3we` は自分の作品のパスに、`shot01` はまだ存在しないフォルダー名に置き換えてください。保存先の親フォルダーはあらかじめ作成しておきます。

```powershell
.\M3WE.exe --dispatch .\cut.m3we .\shot01 3 13 --chunk-size 4 | Out-Host
```

開始と終了の両方を含むため、3〜13 F は計11枚です。次の3行はそれぞれ独立して実行できます。

| タスク | 担当区間 | `frames` にできる画像 |
|---|---|---|
| 1 | 3〜6 F | `000003.png` 〜 `000006.png` |
| 2 | 7〜10 F | `000007.png` 〜 `000010.png` |
| 3 | 11〜13 F | `000011.png` 〜 `000013.png` |

```powershell
.\M3WE.exe --render-task .\shot01\scene.m3job .\shot01\frames 3 6 | Out-Host
.\M3WE.exe --render-task .\shot01\scene.m3job .\shot01\frames 7 10 | Out-Host
.\M3WE.exe --render-task .\shot01\scene.m3job .\shot01\frames 11 13 | Out-Host
```

連番の欠けた部分だけを描き直すときは、開始と終了の両方を指定します。8 F だけなら `8 8` です。終了を省いた場合は、タスクの先頭（例では 3・7・11）からそのタスクの最後までを描画します。

## ジョブの設定

```text
M3WE --dispatch SCENE NEW_DIR FIRST LAST [--chunk-size N] [--executable FILE] [--worker-root DIR]
M3WE --render-task SCENE.m3job OUTPUT_DIR FIRST [LAST]
```

| 指定 | 用途 |
|---|---|
| `SCENE` | 保存済みの `.m3we` または `.pmm`。シーケンス全体を描く場合はシーケンスを開いた状態で保存します。 |
| `FIRST LAST` | 作品上のフレーム番号。0 F から作品の最終フレームまでの範囲を指定できます。 |
| `--chunk-size` | 1タスクの枚数。初期値は10枚で、末尾の余りも1タスクになります。 |
| `--executable` | ワーカーから見た M3WE 実行ファイルの絶対パス。省略するとジョブを作った実行ファイルのパスを使います。 |
| `--worker-root` | Deadline 10 と `job.json` で使うジョブフォルダーの絶対パス。省略すると `NEW_DIR` の絶対パスを使います。 |
| `OUTPUT_DIR` | 全タスクで共有する画像の出力先。直接実行する場合は任意のフォルダーを指定できます。 |

画像サイズは作品の幅と高さ、時間の基準は 30 fps です。動画の書き出し設定を変えてもフレーム番号は変わりません。出力対象は本体映像の PNG 連番です。動画の結合、音声、マット、マップ、After Effects 用データの出力は別途行ってください。

`scene.m3job` には描画用の作品データ、モデル、テクスチャ、出力用の背景などが入ります。シーケンスの場合はカットに使うシーンを収録します。操作ビュー専用の背景、音声トラック、クレジット欄とメモは収録しません。**素材そのものが入るため、共有や外部への転送が許可された作品で利用してください。** 作品や素材を修正した場合は新しいフォルダーにジョブを作り直してください。

## ワーカーへの割り振り

各マシンに同じ開発版の M3WE を配置します。描画に使える GPU、必要なフォントと動画デコーダー、素材を展開する一時領域を用意してください。髪や衣装の動きを固定したい場合は、作品側で物理演算の結果を固定して保存しておくと、区間ごとに同じ動きを参照できます。

### Deadline 10

たとえば、作業用 PC の `Z:\jobs` がワーカーから `\\render\jobs` に見えるときは、次のように指定します。

```powershell
.\M3WE.exe --dispatch .\cut.m3we Z:\jobs\shot02 0 299 --chunk-size 10 --executable 'C:\Render\M3WE.exe' --worker-root '\\render\jobs\shot02' | Out-Host
```

`deadline10\job_info.job` にフレーム範囲と1タスクの枚数、`deadline10\plugin_info.job` に CommandLine プラグイン用の引数が入ります。`deadlinecommand` に渡す順番はこの順です。初期状態は `Suspended` です。再開前にワーカーの実行権限、`scene.m3job` の読み取り、`frames` への書き込みを確認します。[Deadline 10 のジョブファイルと手動投入](https://docs.thinkboxsoftware.com/products/deadline/latest/1_User%20Manual/manual/manual-submission.html)

### AWS Deadline Cloud

`deadline-cloud` フォルダーが1つのジョブバンドルです。`template.json` に描画手順、`parameter_values.json` に入力と出力のパス、`asset_references.json` に転送対象を記録します。送信元 PC のパスを使うため、`--worker-root` はこの3ファイルに影響しません。作成後にフォルダーを移動した場合は、移動先でジョブを作り直してください。[AWS のジョブバンドルの構成](https://docs.aws.amazon.com/deadline-cloud/latest/developerguide/build-job-bundle.html)

添付対象は `scene.m3job` の1点です。ワーカーには `--executable` で指定した場所に実行ファイルを用意してください。Windows 向けのテンプレートは x86_64 と GPU 1基以上を指定します。Apple シリコン向けには実行ファイルとジョブフォルダーの両方に macOS の絶対パスを指定します。

[OpenJD CLI](https://github.com/OpenJobDescription/openjd-cli) がある場合は `openjd check .\shot01\deadline-cloud\template.json` でテンプレートを手元で確認できます。キューへの投入は別の操作です。初期状態が `SUSPENDED` でも、投入時には素材の転送や保管の費用が発生する場合があります。

### ほかのディスパッチャー

`job.json` の `render.first` から `render.last` までを `render.chunk` 枚ずつに分けます。`arguments` 配列の `{start}` と `{end}` を両端の番号に置き換え、`executable` に配列の各要素を別々の引数として渡します。ファイル名の桁数は `padding` で、最小6桁です。

## 再試行とエラー

- **成功**　出力先への反映後に `Progress: 100%` と `openjd_progress: 100` を表示し、終了コード 0 を返します。
- **中断・失敗**　失敗時の終了コードは 0 以外です。対象区間だけ再実行できます。既存の画像とバイト単位で一致すれば、ファイルをそのまま残します。
- **`Conflicting output`**　同じ名前で内容の違う画像があるため、上書きを止めました。作品を変更した場合や、マシン間で描画条件が異なる場合は、条件をそろえて新しい出力先を使います。
- **`Task starts outside the job`**　開始フレームがジョブの範囲外です。`job.json` の `render.first` と `render.last` を確認します。
