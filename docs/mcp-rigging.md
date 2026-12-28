# MCP でカメラ、ライト、物理演算を編集する

`list_projects` で選択中の `projectId` を取得し、編集するシーンを開きます。すべての呼び出しに `projectId`、編集には直前の応答の `revision` も渡してください。カメラを選び直したり、フレームを移動したりした場合も最新の値を使います。以下の例はこの2項目を省いています。

## カメラを追加し、30 F で切り替える

カメラとライトの番号は画面と同じく1から始まります。カメラが1台で、現在位置が0 F、シーンの長さが60 F以上の場合の例です。

| ツール | 引数 | 結果 |
|---|---|---|
| `get_rig` | `{}` | 編集中の `camera`、基本の `baseCamera`、現在の出力に使う `outputCamera` を確認 |
| `edit_camera` | `{"op":"add"}` | 現在の構図からカメラ2を作成し、選択 |
| `set_camera_projection` | `{"camera":2,"frame":0,"perspective":false}` | カメラ2の現在位置を平行投影に変更。透視投影は `true` |
| `set_camera_motion` | `{"op":"motion","camera":2,"orbit":30}` | 毎秒30度で周回 |
| `edit_camera_cut` | `{"op":"insert","frame":30,"camera":2,"dissolve":8}` | 30 Fを中心に8フレームかけてカメラ2に切り替え |
| `edit_camera_cut` | `{"op":"change","frame":30,"to":40}` | 切り替えを40 Fに移動し、長さは維持 |

切り替えを挿入すると、現在の出力カメラが選択されます。挿入先が既存の切り替えと重なった場合は変更を受け付けません。`change` ではカメラと長さも変更できます。削除には `{"op":"remove","frame":40}` を使います。`cuts` の `dissolve` は設定値、`effectiveDissolve` は前後の切り替えとシーンの長さを考慮した実際の長さです。

`get_rig` はカメラと切り替えを各50件ずつ返します。`limit` は1～200です。続きは `nextCameraOffset` を `cameraOffset` に、`nextCutOffset` を `cutOffset` に指定します。

### カメラの選択と動き

- `edit_camera` の `select` は編集対象を変更し、`view` はそのカメラの映像も表示します。どちらも `camera` に番号を指定します。選択中の番号で `base` を実行すると基本カメラが変わります。`remove` で削除できるのは、最初のカメラと出力に使用中のカメラを除いたカメラです。
- `set_camera_motion` は選択中の `camera` に適用します。`op` を `motion` にして、`list_tracks` で得たボーンまたはアクセサリの `trackId` と `amount`（追従率0～100）を指定します。`detach:true` で追従だけを外し、`rebase:true` で現在フレームを基準にします。周回の `orbit` は毎秒−360～360度、揺れは `shake`（0～100）、`speed`（0.1～6）、`seed`（0～65535）で調整できます。
- `edit_camera` の `addTarget` で注視カメラを追加できます。`set_camera_motion` の `target` は既存のカメラでも使えます。注視先は `trackId` または `point`（XYZ座標）、位置の調整は `offset`（XYZ）で指定します。`motion` と `target` はそれぞれ `enabled:false` で一時停止し、`clearMotion` と `clearTarget` で個別に解除できます。

### ライト

`edit_light` で `{"op":"add","kind":"point"}` を指定すると点光源を追加して選択します。種類は `directional`（平行光源）、`point`（点光源）、`ambient`（環境光）で、合計8灯まで追加できます。既存のライトは `{"op":"select","light":2}` で選択し、同じ番号で `enable`、`disable`、`remove` を実行できます。メインライトはオフにできます。

`get_rig` の `lights` で色と状態を確認します。平行光源には `direction`、点光源には `position` があります。キーは選択中の `camera` または `light` トラックを `get_keys` で取得し、`set_keys` で編集します。

## 物理演算

`get_physics` で設定と、選択中のモデルの物理ボーンを確認します。`bones` の `hasKey` は現在フレームのキーの有無、`enabled` は現在位置でのキーによるオン・オフです。次のページは `nextOffset` を `offset` に指定します。

| ツール | 引数の例 | 動作 |
|---|---|---|
| `set_physics` | `{"mode":"playback","solver":"mmd","hz":60,"floor":true}` | 再生時にMMD互換の計算を60 Hzで実行し、床との衝突を有効化 |
| `set_physics` | `{"gravity":{"frame":0,"direction":[0,-1,0],"acceleration":9.8}}` | 0 Fで重力を変更 |
| `set_physics` | `{"wind":{"frame":0,"direction":[1,0,0],"strength":25}}` | 0 Fで風を変更 |
| `set_physics_key` | `{"trackId":"取得したボーンのID","frames":[0,8],"enabled":false}` | 指定した2個の既存キーの物理演算をオフにする |

`mode` は `off`、`playback`、`always`、`trace`、`solver` は `mmd` と `xpbd`、`hz` は30・60・120から選べます。`seed`、`playWithPhysicsKeys`、風の変動幅 `windVariation` と広がり `windSpread` も計算設定です。計算設定、重力、風は別々に指定します。重力と風の `frame` には現在フレームを指定します。既にキーがあればそのフレームに登録し、なければシーン全体の値を変更します。

`set_physics_key` は1回で最大300個のキーを編集できます。重複や未登録のフレームがあれば、どのキーも変更しません。変更はまとめて1回の `undo` で戻せます。

### 計算結果の固定

1. `bake_physics` に `{"op":"cpu","from":0,"to":60}` を渡します。両端を含む61フレームが対象です。`gpu` を使う場合は、あらかじめアプリでGPU物理演算を有効にしてください。
2. `get_physics` の `lastBake` で `taskId` と `state` を確認します。`running` は計算中、`complete` は完了、`cancelled` は中止、`failed` は失敗です。失敗時の理由は `error` に入ります。完了後に `frozen` が `[0,60]` と一致することを確認してください。`range` は設定した範囲です。中止できるのは現在の編集許可でMCPから開始した物理演算だけです。`pendingTask.canCancel` が `true` の場合に `pendingTask.id` を `{"op":"cancel","taskId":"取得したID"}` に指定します。
3. 固定を解除するには `{"op":"thaw","from":0,"to":60}` のように現在の固定範囲を正確に指定します。固定と解除は `undo` で戻せません。別の範囲を固定する場合も先に解除してください。
