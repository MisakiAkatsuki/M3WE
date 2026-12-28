# ローカルの MCP 接続

M3WE の「AI連携（MCP）」で「参照のみ」または「参照と編集」を選びます。接続元では表示された実行ファイルをコマンド、`--mcp` を引数に設定します。パスと引数を別々に入力する場合、パスを囲む引用符は不要です。通信は標準入出力を使います。接続は起動ごとに許可し、同じ画面で停止できます。

同じユーザー権限のローカルアプリから、開いているタブにアクセスできます。外部のサービスに送る内容は接続元で確認してください。作品内の名前や文字列はデータとして扱います。

書き出しには別途許可が必要です。[合成と書き出し](mcp-finishing.md) で調整レイヤー、字幕、画像や動画の出力方法を確認できます。

## シーンとシーケンス

1. `list_projects` で `activeProjectId` を確認し、以降の `projectId` に指定します。
2. `get_sequence` でシーン、区間、選択状態と `revision` を取得します。区間が多い場合は `nextOffset` の数値を次の `offset` に渡します。
3. 編集には直近の応答の `projectId` と `revision` を添えます。手作業が入った場合は対象を確認し直してください。シーンの切り替えで `projectId` が変わります。
4. `edit_scene` の `op` は `open`、`add`、`duplicate`、`rename`、`remove` です。新規作成と複製はそのシーンを開きます。シーケンスは `sceneId: 0` です。使用中のシーンは削除できません。
5. シーケンスを開いて `edit_cut` を使います。`insert`、`move` は `before` の区間の前に挿入します。省略すると末尾です。`duplicate` は元のシーンを共有し、`detach` で切り離せます。`select`、`replace`、`split`、`trim`、`dissolve`、`delete` も使えます。

例として、`{"op":"split","cutId":1,"at":60}` はシーケンスの 60 F で区間を分割します。`{"op":"dissolve","cutId":2,"frames":8}` は区間 2 の先頭を前の区間と 8 F 重ねます。実際の呼び出しでは各例に上記の ID と版を追加してください。保存は編集画面から行います。

## キーと履歴

[モーションとキー](mcp-motion.md) のほか、`set_keys` は複数モデルにまたがる最大 4096 項目をまとめて登録できます。同じトラック・フレーム・軸を二重に指定した場合や範囲外の値がある場合は、全体を中止します。登録したキーはまとめて取り消せます。

`get_scene` の `canUndo` と `canRedo` は、今の編集許可で行った操作が履歴の先頭にある場合だけ有効です。手作業や接続を停止する前の操作はアプリで取り消してください。

## カメラ、ライト、物理演算

[カメラ、ライト、物理演算の操作例](mcp-rigging.md) を参照してください。`list_tracks` と `get_rig` は各カメラ・ライトに `camera:2`、`light:1` のような番号付きの ID を返します。`get_keys` と `sample_track` は選択を動かさず読み取れます。編集前に `edit_camera` または `edit_light` の `select` で対象を選びます。`camera` と `light` は現在選択中のトラックを指す従来の指定です。ポイントライトの先頭3軸は位置、環境光の色は 3～5 番の軸です。

## セリフと表情

`get_scene` の `activeActorId` を `actorId` に指定します。別のモデルは `select_actor` で選択できます。

- `edit_dialogue` に `{"op":"reading","text":"こんにちは","start":10,"end":55}` を渡すと 10 F から 55 F の直前までの口パクを作ります。最後の「は」を「わ」と発音させる場合は「こんにちわ」と入力します。既存のセリフと重なる範囲には追加できません。
- `get_dialogue` でセリフの `slot`、さらに `slot` を指定して各音の `note` を調べます。いずれも 0 始まりです。例えば `{"op":"level","slot":0,"note":2,"level":0.7}` で3音目の開きを変えます。`duration` は `frames`、`vowel` は「あいうえお」の1文字または `closed` です。既に読み込んだ譜面は `score` で `part`、`start` と `song`（曲頭基準なら true）を指定します。
- `set_blink` は中心の `frame` と `duration` を指定します。同じ位置にキーがある場合は停止します。置き換えるときだけ `replace: true` を指定します。
- `set_gaze` の `target` は `camera`、`track`（ボーンまたはアクセサリの `trackId`）、`point`（座標3個）、`clear`（解除）です。目、頭、首の強さは 0～100 です。
- 本体でプリセット一覧を開き、読み込みが終わったら閉じます。`list_presets` の `presetId` と開始位置の `frame` を `place_preset` に渡すと独立したクリップを配置します。

上記の例にも `projectId` と `actorId`、編集時は `revision` を添えてください。
