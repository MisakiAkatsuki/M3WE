# M3WE の変更履歴

## 20261228.1

### 日本語

- 袖口の内側に髪や背景のデータが入る問題を修正しました。デプス、ノーマル、モデルID、材質IDなどのマップに、画面に見えている内側の面が反映されます。
- 輪郭線を「全材質」にしたとき、一部のモデルで目元などに黒い三角形が出る問題を修正しました。

### English

- Depth, normal, object ID and material ID maps now show the visible inside of open surfaces such as cuffs. Previously, hair or scenery behind the opening could appear in these maps.
- Fixed black triangles that could appear around the eyes on some models when outlines were set to All.

## 20261227.3

### 日本語

- 「ヘルプ」に公式サイト、GitHub、操作ガイドへのリンクを追加しました。F1 でクイックヘルプを開き、項目名を選ぶと操作ガイドの該当箇所を開けます。

### English

- The Help menu now links to the website, GitHub and the User Guide. Press F1 and select a linked heading in Quick Help to open the corresponding section of the guide.

## 20261227.2

### 日本語

- 作品やモデルを開くと、近くの `Data` フォルダーからMMDの共通トゥーンを自動で探します。モデル固有の画像を優先します。「プレビューの画質」→「スタイルと影」で検出先を確認したり、別のフォルダーを指定したりできます。
- 「MMD互換」の物理演算で、髪などの揺れを決める関節のばねと回転の計算を見直しました。固定済みの動きはそのまま再生できます。

### English

- M3WE now looks for shared MMD toon textures in nearby `Data` folders when you open a project or model. Model-specific textures take priority. You can check the detected folder or choose another under Preview quality → Style and shadows.
- MMD-compatible physics now accounts for joint spring forces and angular velocity when simulating hair and other moving parts. Previously baked motion plays back unchanged.

## 20261227.1

### 日本語

- 表情エディターの正面ライトを弱め、斜め上から顔を照らすようにしました。頬の陰影を残しながら、目や口の動きを確認できます。シーンの照明や通常のレンダリング結果は変わりません。

### English

- The front light in the expression editor is softer and angled from above, giving the cheeks more definition while keeping the eyes and mouth easy to see. Scene lighting and rendered output are unchanged.

## 20261226.4

### 日本語

- After Effects で VMD を読み込むときに、ボーンやモーフを複数選ぶ方法を表示します。Windows では Ctrl キー、Mac では ⌘ キーを押しながらクリックします。
- 配布用 ZIP の「M3WE-Guide.html」に、パネルの画面写真と操作手順の図を追加しました。日本語と英語を切り替えられ、オフラインでも検索や画像の拡大ができます。

### English

- The VMD import dialog in After Effects now shows how to select multiple bones or morphs. Use Ctrl-click on Windows or Command-click on Mac.
- The illustrated guide in the distribution ZIP includes panel screenshots and step-by-step diagrams. Open M3WE-Guide.html to switch languages, search or enlarge images offline.

## 20261226.2

### 日本語

- 保存やレンダリングの前に未登録の変更を確認し、必要なキーだけを登録できます。「すべて保存」では、別のタブの作品にもそれぞれのサムネイルが付きます。
- 「素材をまとめて複製」で、全シーンの素材と作品を一緒に持ち運べます。素材の複製とレンダリングでは、必要な容量の目安と保存先の空き容量を確認できます。
- レンダリング画面で、編集画面と出力の違いを確認できます。中止やエラーの後も、同じタブで設定を引き継いで再試行できます。
- WindowsではProResの書き出しに使うFFmpegを選べます。4444と422 HQに対応しているか、短い試験映像で確認できます。
- Windowsで作品をダブルクリックすると、起動中のM3WEで開きます。すでに開いている作品は、そのタブに切り替わります。
- 「ヘルプ」でAfter Effectsの連携状況を確認できます。WindowsではGPUやドライバー、動画出力の対応状況も確認できます。
- トラックパッドの操作と感度を変更できます。「比較」では、書き出したPNGと現在の画像を並べ、画素の色や白飛びを確認できます。

### English

- Review pending edits before saving or rendering and record just the keys you want. Save All now generates a thumbnail for each project, including background tabs.
- Collect files from all scenes into a portable project folder. Check estimated storage and available space before collecting files or rendering.
- Review differences between the preview and export settings. After a cancellation or an error, retry in the same tab with your previous settings.
- On Windows, select FFmpeg and test its support for ProRes 4444 and 422 HQ.
- Double-click a project in File Explorer to open it in the running editor or switch to its existing tab.
- Check After Effects integration in Help. Windows also shows the active GPU, driver and video encoder support.
- Customize trackpad gestures and sensitivity. Compare the current image with an exported PNG, sample colors and check for clipping.

## 20261226.1

### 日本語

- キーに登録する前に、ボーン、モーフ、アクセサリの変更を一覧で比較できます。必要な行だけを登録したり、元の値に戻したりできます。
- 選択中のモデルの全表情をまとめて登録・リセットできます。MMD のキー設定では H で全表情を登録し、R でボーンの一括補正を開けます。
- 物理演算がオンのキーだけを選べます。外部で編集したテクスチャは、作品を開いたまま再読み込みできます。
- モデルの VMD に視線の動きを記録できます。PMM に保存できないカメラやライトの設定は、書き出す前に確認できます。
- Mac でも起動時に新しいバージョンを確認できます。Windows、Mac ともに、更新をインストールするタイミングを選べます。

### English

- Review pending bone, morph and accessory changes. Choose which ones to key and which to discard.
- Key or reset all morphs on the active model. With MMD shortcuts, press H to key all morphs or R to open Adjust bones.
- Select only keys with physics enabled. Reload edited textures without reopening your project.
- Export gaze motion as model VMD keys. Check which camera and light settings prevent PMM export before writing a file.
- M3WE can now check for updates at startup on Mac. On both Windows and Mac, you choose when to install an update.

## 20261225.1

- PMM、PMD、PMX、VMD に対応。ボーンや表情のキーを一覧とグラフで編集できます。
- 表情エディターでは、かな入力から口の動きを作り、音ごとに長さと開き方を調整できます。
- 複数のシーンをシーケンスでつなぎ、文字や調整レイヤーを追加できます。
- 画像、動画に加え、モデル別のマットや影、深度、法線、ID を書き出せます。
- Windows 版にユーザー単位のインストーラーと署名付き更新の確認を追加しました。
- After Effects 用の M3WE Link と MMD Link は別途導入できます。
- 作例やモデルの付属を終了しました。旧作品の内蔵モデルは、手元のモデルに差し替えて別名で保存してください。
