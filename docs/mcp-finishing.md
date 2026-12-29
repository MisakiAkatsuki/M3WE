# 合成と書き出し

すべての操作に現在の `projectId` を付け、編集と書き出しには直前の応答の `revision` も指定してください。以下の例ではこの2つを省いています。

## 字幕を追加する

1. `get_composite` で `start` と `end`、既存のレイヤーを確認します。
2. `edit_layer` でテキストを作ります。`{"op":"title","name":"あいさつ","start":15,"end":75,"fadeIn":5,"fadeOut":5,"text":{"body":"こんにちは","size":56,"fill":[255,255,255]}}`
3. 返された `layerId` を使います。ID が 1 の例では `{"op":"update","layerId":1,"text":{"y":460},"frame":30}` で、30 F の縦位置にキーを追加します。

不透明度は `opacity`（0〜100）、テキストの変形は `text` 内の `x`、`y`、`rotation`、`scale` です。キーがある値を編集するときは `frame` を指定します。`move` は `before` に移動先レイヤーの ID を指定し、末尾に置く場合は省きます。`remove` は対象のレイヤーを削除します。

## 色やピントを調整する

| 操作 | 引数の例 |
|---|---|
| `edit_layer` で調整レイヤーを作る | `{"op":"add","name":"色とピント"}` |
| 返された ID が 2 の場合に `edit_effect` で露出を上げる | `{"op":"add","layerId":2,"kind":"color","params":[{"name":"ev","value":0.5}]}` |
| `edit_effect` で被写界深度を追加する | `{"op":"add","layerId":2,"kind":"focus","depthMap":true,"params":[{"name":"radius","value":8},{"name":"falloff","value":14}]}` |
| `get_composite` で 30 F の値を確認する | `{"layerId":2,"frame":30}` |
| `edit_effect` で露出にキーを追加する | `{"op":"update","layerId":2,"effectId":3,"params":[{"name":"ev","value":0.5,"frame":30},{"name":"ev","value":0,"frame":60}]}` |
| `edit_effect` でエフェクトを削除する | `{"op":"remove","layerId":2,"effectId":3}` |

`kind` には `color`、`curve`、`grade`、`lut`、`glow`、`blur`、`focus`、`vignette`、`grain`、`noise` を指定できます。対象は `target` でシーン全体（`scene`）、背景（`stage`）、モデル（`actorId` の値）を選びます。被写界深度の `focus` は `stage` またはモデルの ID です。設定できる項目は `get_composite` の `params` で確認できます。`nextOffset` がある場合は次の `offset` に指定します。

シーケンス上で特定のカットだけに効果を付ける場合、一覧と各操作に同じ `cutId` を付けます。カットの調整レイヤーは全体用で、時刻は元シーンのフレームです。元シーンと同じシーンを使うほかのカットは変化しません。字幕やシーケンス全体の補正には `cutId` を省きます。

## 画像や動画を書き出す

M3WE の「AI連携（MCP）」で「参照と編集」を選び、「画像・動画の書き出しも許可」にチェックを入れます。表示された書き出し先を確認して「編集と書き出しを許可」を押してください。既定ではホームフォルダーに `M3WE Exports` を作成します。別の場所を使うときは「変更…」でローカルのフォルダーを選びます。「既定に戻す」で元の場所に戻せます。許可した後に変更するときは「保存先を適用」を押してください。

接続元から保存先やファイル名は指定できません。書き出しごとに新しい名前を付け、既存のファイルを保護します。この許可は同じユーザー権限で動く接続元で共有されます。接続の停止やアプリの終了で解除されます。作品の保存は手動で行います。

1. `get_render_status` の `allowed` が `true` であることを確認します。
2. `start_render` に次のように指定します。時刻は 30 fps 基準で、終了フレームを含みます。
   - 0 F の静止画とマップを作る場合は `{"mode":"still","format":"png","start":0,"maps":{"passes":["depth","normal","objectId"]}}`
   - 透過 PNG 連番の場合は `{"mode":"sequence","format":"png","start":0,"end":59,"transparent":true}`
   - 音声付き MP4 の場合は `{"mode":"movie","format":"mp4","width":1280,"height":720,"start":0,"end":59,"fps":30,"audio":true}`
3. `get_render_status` で同じ作品への直近の出力の `jobId`、`state`、`percent`、`file` を確認します。`complete` は完了、`failed` は失敗、`cancelled` は中止です。失敗時は `error` を確認してください。書き出しを開始できなかった場合は `start_render` がエラーを返します。MCP の操作で保存先の選択画面や完了通知は開きません。
4. `canCancel` が `true` の間は `cancel_render` に `jobId` を指定して中止できます。手動で開始した出力はアプリで操作してください。

`maps.passes` は `normal`、`worldNormal`、`depth`、`depthExr`、`albedo`、`objectId`、`materialId`、`uv`、`position` に対応します。奥行きの範囲は `maps.near` と `maps.far` で指定できます。モデル別マットは `mattes` に `actorId` と `mode`（`isolated` または `visible`）の組を配列で指定します。影は例として `{"shadowMattes":{"models":"separate","ground":true}}` を出力設定に追加します。マップとマットは元のシーンから書き出します。
