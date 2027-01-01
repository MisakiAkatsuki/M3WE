# M3WE の変更履歴

## 20270101.1

### 日本語

- MikuMikuEffect（MME）との互換機能を追加し、MMD向けに配布されているエフェクトをWindowsとMacで使えるようにしました。
- 「シーン」パネルからMMEエフェクトを追加し、適用前と適用後の画像を見比べられるようにしました。
- 複数のエフェクトを重ね、適用順や倍率、不透明度などの設定を作品に保存できるようにしました。
- 「参照先とパラメーター」で、エフェクトごとに材質用FXやパラメーターの値を指定できるようにしました。
- シーンに適用する前でも、「MMEエフェクト」でフレーム範囲を指定してPNG連番を書き出せるようにしました。
- シーンに適用したエフェクトを、書き出した動画やM3WE LinkでAfter Effectsに読み込んだ映像にも反映できるようにしました。
- 作品を開き直したときは、「MMEエフェクト」でファイルを確認して実行を許可し、もう一度「シーンに適用」を押してください。
- コマンドラインやMCPから、MMEエフェクトの設定や適用前後の違いを確認できるようにしました。
- 操作ビューの右上に、視点の向きに合わせて回転するX・Y・Z軸を追加しました。
- 軸の端をクリックすると正面・背面・左右・上下の視点に切り替わり、中央に表示された軸名をクリックすると反対側から見られます。
- モデルのプレビューと編集画面への追加にかかる時間を短縮しました。
- モデルの形状を先に表示し、テクスチャの読み込み中でもモデルを追加できるようにしました。
- テクスチャの読み込み状況を、枚数とプログレスバーで確認できるようにしました。
- 大きなステージや平面状のモデルが、読み込み直後に操作ビューに映らないことがある問題を修正しました。
- 「表情」に「モーフのサムネイル」を追加し、変化前と強さ100%の画像を見比べながらモーフを選べるようにしました。
- モーフを名前や種類で絞り込んだり、表示を「顔」「全体」「現在の視点」に切り替えたりできるようにしました。
- VMDを読み込む前に、対象のモデルでモーションを再生したり、スライダーで動きを確認したりできるようにしました。
- PMDモデルのIKで、各関節の回転量を求める計算を修正しました。
- 「MMD標準」でのスフィアマップによる光沢や輪郭線、地面影の描画を調整しました。
- 「MMD標準」で、モデル自身に落ちる影（セルフシャドウ）やトゥーンによる陰影を見直しました。
- 「MMD標準」で、X形式のアクセサリを加算合成したときの表示や、半透明の材質が落とす影を調整しました。
- エフェクトの適用時や透過画像の合成時に、発光などの明るい部分が白飛びする問題を修正しました。
- MMEエフェクトを適用したシーンをEXRで書き出すときに、基準の白より明るい部分の階調を保てるようにしました。
- WindowsとMacで、書き出したMP4の色が再生時にプレビューと異なることがある問題を修正しました。

### English

- Added support for MikuMikuEffect (MME) so you can use effects made for MMD on both Windows and Mac.
- You can now add MME effects from the Scene panel and compare the same frame with and without them.
- You can now combine multiple effects and save their order, scale, opacity and other settings in your project.
- Under Resources and parameters, you can now specify a material FX file and set parameter values for each effect.
- In MME effects, you can now export a selected range of frames as a PNG sequence before applying the effects to the scene.
- You can now include scene effects in exported videos and in footage imported into After Effects through M3WE Link.
- When you reopen a project, go to MME effects, review the files, allow the effects to run and click Apply to scene again.
- You can now check MME settings and compare frames with and without effects from the command line or via MCP.
- The new X, Y and Z axes in the upper right of Work view rotate as you change the viewing angle.
- Click either end of an axis to switch to the front, back, left, right, top or bottom view, or click the label in the center to flip to the opposite side.
- Reduced the time it takes to preview a model and add it to the scene.
- You can now preview a model’s shape and add it while its textures are still loading.
- A counter and a progress bar now show how many textures have loaded.
- Fixed an issue that could leave large stages or flat models outside the visible area in Work view when first loaded.
- In the new Morph thumbnails window under Expressions, you can compare the original model with each morph at 100% strength and select a morph to edit.
- You can now filter morphs by name or category and switch between Face, Whole model and Current camera views.
- You can now play a VMD on the target model or scrub through the motion before importing it.
- Fixed the calculation of joint rotations for IK in PMD models.
- Adjusted sphere map highlights, outlines and ground shadows in “MMD standard”.
- Adjusted self-shadowing and toon shading in “MMD standard”.
- Adjusted additive blending for X accessories and shadows cast by translucent materials in “MMD standard”.
- Fixed an issue that caused bright areas such as glowing objects to turn white when applying effects or compositing transparent images.
- EXR exports with MME effects now preserve highlight detail above reference white.
- Fixed an issue on Windows and Mac where colors in exported MP4 files could differ from the preview during playback.

## 20261231.1

### 日本語

- 環境設定を追加し、外観や操作、プレビュー、保存などの設定をまとめて変更できるようにしました。
- 作品ファイルに保存するサムネイルを、保存時のフレーム、代表フレーム、シーン一覧から選べるようにしました。
- サムネイルを保存しない設定を追加しました。

### English

- Added Preferences to manage appearance, controls, preview and saving settings in one place.
- You can now choose the current frame, a cover frame or a scene grid as the project thumbnail.
- Added an option to save projects without thumbnails.

## 20261230.2

### 日本語

- VOICEVOXのLABファイルを使って、発音のタイミングに合わせた口パクを自動で作成できるようにしました。
- 同名のテキストファイル（TXT）から字幕も追加できるようにしました。
- VOICEVOXのプロジェクト（.vvproj）から、トーク全体、個別のセリフ、歌唱トラックを選んで口パクを作成できるようにしました。
- UTAU（.ust）とOpenUtau（.ustx）の歌唱データを読み込み、歌詞や音符の長さ、休符、テンポの変化に合わせて口パクを作成できるようにしました。
- OpenUtauの歌唱データでは、口パクに使うトラックを選べるようにしました。
- Synthesizer Vのプロジェクト（.svp）から、グループの配置を反映して口パクを作成できるようにしました。
- 歌詞付きのMusicXML（.musicxml、.xml、.mxl）から口パクを作成できるようにしました。
- シーン内のカメラの切り替えや追従を、1本のカメラVMDにまとめて書き出せるようにしました。
- シーケンスに「カット一覧」を追加し、各カットのサムネイルと長さを確認できるようにしました。
- サムネイルをドラッグしてカットを並べ替えたり、ダブルクリックしてタイムライン上のカットの先頭に移動したりできるようにしました。
- サムネイルに使うフレームをカットごとに指定できるようにしました。
- シーケンスの編集単位を表す「区間」を「カット」に統一しました。

### English

- You can now automatically generate lip sync using the phoneme timings in a VOICEVOX LAB file.
- You can also add subtitles from a text file (TXT) with the same base name.
- You can now create lip sync from all talk lines, a single line or a vocal track in a VOICEVOX project (.vvproj).
- You can now import UTAU (.ust) and OpenUtau (.ustx) projects to create lip sync based on lyrics, note lengths, rests and tempo changes.
- You can choose which vocal track to use for lip sync in an OpenUtau project.
- You can now create lip sync from Synthesizer V projects (.svp), with notes timed according to their group positions.
- You can now create lip sync from MusicXML scores with lyrics (.musicxml, .xml and .mxl).
- You can now export camera switches and tracking in a scene as a single camera VMD file.
- The new Cut list in Sequence shows each cut’s thumbnail and duration.
- Drag a thumbnail to reorder cuts or double-click it to jump to the start of that cut in the timeline.
- You can choose a thumbnail frame for each cut.
- The Japanese interface now uses 「カット」 consistently in place of 「区間」 for cuts in a sequence.

## 20261230.1

### 日本語

- 更新画面で、前日以前の分も含め、未適用の変更点をバージョンごとに確認できるようにしました。
- 更新内容が長い場合に、文章が途中で切れる問題を修正しました。
- 最新版でも「ヘルプ」→「更新を確認…」から直近5版分の更新内容を確認できるようにしました。

### English

- The update window now lists changes by version for all updates you haven’t installed, including those released on earlier days.
- Fixed an issue that cut off long release notes.
- You can now review the last five releases under Help → Check for updates… even when M3WE is up to date.

## 20261229.5

### 日本語

- 「MMD標準」で、モデルのエッジの太さを地面影の形状に反映し、MMDの表示に近づけました。
- 「MMD標準」で、完全に透明な材質でも、地面影の設定とエッジ色の不透明度に応じて影が表示されるようにしました。

### English

- In “MMD standard”, ground shadows now reflect the model’s outline width to match MMD more closely.
- In “MMD standard”, fully transparent materials can now cast ground shadows depending on the ground shadow setting and the opacity of the outline color.

## 20261229.4

### 日本語

- 「MMD標準」で、半透明の材質に地面影が表示されない問題を修正しました。
- 「MMD標準」で、モデルの高さによって輪郭線の太さがMMDと異なる問題を修正しました。
- カメラの距離と画角に合わせて、MMDに近い太さで描画するようにしました。
- 透視をオフにしたときの構図をMMDに合わせ、カメラの距離で画面に収まる横幅を調整できるようにしました。
- M3WEで作成した作品をPMMに書き出したときに、MMDで輪郭線や地面影が見える状態で開くようにしました。
- PMMへの書き出しでエッジの太さや色が変わる場合に、どのモデルの設定がどう変わるかを保存前に表示するようにしました。
- Windows版のM3WE LinkとMMD Linkで、半透明の部分が暗くなる問題を修正しました。
- After Effectsを終了し、最新版のインストーラーでお使いのプラグインを更新してください。

### English

- Fixed missing ground shadows for translucent materials in “MMD standard”.
- Fixed a difference in outline width that depended on model height in “MMD standard”.
- Outlines now scale with camera distance and field of view to match MMD more closely.
- With perspective off, camera distance now sets the width of the view, as in MMD.
- PMMs exported from projects created in M3WE now open in MMD with outlines and ground shadows visible.
- Before exporting a PMM, M3WE now shows which models will have different outline widths or colors and how those settings will change.
- Fixed darkened translucent areas in M3WE Link and MMD Link on Windows.
- Quit After Effects and use the latest installer to update your plug-ins.

## 20261229.3

### 日本語

- 「シーン」メニューとプレビュー上部の描画スタイルに「エッジの太さと色」を追加しました。
- モデルごとにエッジの太さを設定しやすくしました。
- 「モデル基準」では元の太さに対する倍率を、「太さ固定」では出力時のピクセル数を指定できます。
- エッジの色を色見本やカラーコードで指定できるようにしました。
- 特定のPMXモデルを近くから見たときに、鼻や口元に余分な輪郭線が表示される問題を修正しました。
- エッジの太さを固定したときに、あごと首の境目で輪郭線が途切れる問題を修正しました。

### English

- Added “Outline width and color” to the Scene menu and the rendering style menu above the preview.
- Made it easier to set the outline width for each model.
- Use “Model scale” to scale the original width or “Fixed pixels” to set the width in output pixels.
- You can now choose an outline color with the color picker or enter a hex code.
- Fixed extra outlines around the nose and mouth in close-ups of certain PMX models.
- Fixed gaps in the outline where the chin overlaps the neck when using a fixed outline width.

## 20261229.2

### 日本語

- 高解像度のテクスチャを多く使う作品で、髪や衣装の一部が白く表示される問題を修正しました。
- 画像を展開した後の合計が512 MiBを超える場合は、描画用のテクスチャを必要に応じて縮小するようにしました。
- モデルが個別に指定したトゥーン画像が見つからないときに、顔や衣装に不自然な影が出る問題を修正しました。
- ボーンの表示先が未定義のPMXモデルや、材質モーフの一部に無効な参照があるPMXモデルを開けるようにしました。
- 存在しない材質番号を参照している場合は、PMMの書き出しを中止し、理由を表示するようにしました。
- 「MMD標準」で材質モーフを使うと、色が二重に反映されて暗い部分が黒くつぶれる問題を修正しました。
- X形式のアクセサリで、テクスチャとスフィアマップを同時に指定したときに色が抜ける問題を修正しました。
- 「MMD標準」での面の表裏と光沢の描画も見直しました。
- Windowsで、半透明のX形式アクセサリが床の映り込みから消えたり、スフィアマップの色が反映されなかったりする問題を修正しました。
- 床や側板などの平面モデルを単独で開いたときに、面が見える角度にカメラの初期位置を調整するようにしました。
- Macで、フォルダー名の末尾に半角スペースがあるとモデルを読み込めない問題を修正しました。

### English

- Fixed missing textures that made parts of hair and clothing appear white in projects with many high-resolution textures.
- When decoded textures exceed 512 MiB in total, M3WE now scales down the copies used for rendering as needed.
- Fixed unwanted shading on faces and clothing when a model's custom toon texture was missing.
- M3WE can now open PMX models with undefined bone display endpoints or invalid references in material morphs.
- If a model references a material index that does not exist, M3WE explains why the project cannot be exported to PMM.
- Fixed an issue in “MMD standard” that applied material morph colors twice, turning dark areas black.
- Fixed missing colors on X accessories that use both a texture and a sphere map.
- Also adjusted how “MMD standard” renders front and back faces and specular highlights.
- On Windows, fixed translucent X accessories disappearing from floor reflections and sphere map colors missing from reflections.
- When you open a flat model such as a floor or side panel on its own, the initial camera now shows the surface at an angle.
- Fixed an issue on Mac that prevented models from loading when a folder name ended in a space.

## 20261229.1

### 日本語

- PMD・PMXモデルで共通トゥーンの画像が見つからないときに、顔や衣装に不自然な灰色の影が出る問題を修正しました。
- PMD・PMXモデルを単独で開いたときや空のシーンに追加したときに、カメラの初期位置を自動調整し、頭や装備まで画面に収まるようにしました。

### English

- Fixed unnatural gray shadows on faces and clothing when M3WE could not find the shared toon textures for a PMD or PMX model.
- When you open a PMD or PMX model on its own or add the first model to an empty scene, the camera now adjusts to fit the entire model, including headwear and equipment.

## 20261228.3

### 日本語

- PMXモデルで、トゥーンを「なし」に設定した材質に意図しない灰色の影が出る問題を修正しました。

### English

- Fixed an issue that caused unwanted gray shading on PMX materials with the toon texture set to None.

## 20261228.2

### 日本語

- シーケンス編集のシーン一覧で、選択したシーンのモデル数、カメラ台数、音声の有無を確認できるようになりました。
- シーケンスで区間の複製を取り消してからやり直すと、再生位置が複製先に戻らない問題を修正しました。
- 連続するキーを選んで「時間を反転」したとき、キーの間の加速と減速も逆になるように補間カーブを修正しました。

### English

- The scene list in the sequence editor now shows how many models and cameras the selected scene contains and whether it has audio.
- Fixed a playback position issue when redoing a duplicated clip.
- The playhead now returns to the duplicate.
- Reverse time now reverses the interpolation curves between consecutive selected keys, so acceleration and deceleration swap as well.

## 20261228.1

### 日本語

- デプス、ノーマル、モデルID、材質IDの各マップで、画面に表示されている面の一部が正しく書き出されない問題を修正しました。
- 輪郭線を「全材質」に設定した際に、一部の面が黒く塗りつぶされる問題を修正しました。

### English

- Fixed an issue where parts of visible surfaces were missing from exported depth, normal, object ID and material ID maps.
- Fixed an issue where setting outlines to All could turn some surfaces solid black.

## 20261227.3

### 日本語

- 「ヘルプ」に公式サイト、GitHub、操作ガイドへのリンクを追加しました。
- F1 でクイックヘルプを開き、項目名を選ぶと操作ガイドの該当箇所を開けます。

### English

- The Help menu now links to the website, GitHub and the User Guide.
- Press F1 and select a linked heading in Quick Help to open the corresponding section of the guide.

## 20261227.2

### 日本語

- 作品やモデルを開いたときに、MMDの共通トゥーンを自動検出するようにしました。
- モデル固有の画像を優先します。
- 「プレビューの画質」→「スタイルと影」で検出先を確認したり、別のフォルダーを指定したりできます。
- 「MMD互換」モードの物理演算で、関節のばねと回転の計算を改善しました。

### English

- M3WE now automatically detects shared MMD toon textures when you open a project or model.
- Model-specific textures take priority.
- You can check the detected folder or choose another under Preview quality → Style and shadows.
- Improved how MMD-compatible physics calculates joint spring forces and rotation.

## 20261227.1

### 日本語

- 表情エディターの正面ライトを調整し、顔の陰影を見やすくしました。

### English

- Adjusted the front light in the expression editor to make facial shading easier to see.

## 20261226.4

### 日本語

- After Effects で VMD を読み込むときに、ボーンやモーフを複数選ぶ方法を表示します。
- Windows では Ctrl キー、Mac では ⌘ キーを押しながらクリックします。
- 配布用 ZIP の「M3WE-Guide.html」に、パネルの画面写真と操作手順の図を追加しました。
- 日本語と英語を切り替えられ、オフラインでも検索や画像の拡大ができます。

### English

- The VMD import dialog in After Effects now shows how to select multiple bones or morphs.
- Use Ctrl-click on Windows or Command-click on Mac.
- The illustrated guide in the distribution ZIP includes panel screenshots and step-by-step diagrams.
- Open M3WE-Guide.html to switch languages, search or enlarge images offline.

## 20261226.2

### 日本語

- 保存やレンダリングの前に未登録の変更を確認し、必要なキーだけを登録できます。
- 「すべて保存」では、別のタブの作品にもそれぞれのサムネイルが付きます。
- 「素材をまとめて複製」で、全シーンの素材と作品を一緒に持ち運べます。
- 素材の複製とレンダリングでは、必要な容量の目安と保存先の空き容量を確認できます。
- レンダリング画面で、編集画面と出力の違いを確認できます。
- 中止やエラーの後も、同じタブで設定を引き継いで再試行できます。
- WindowsではProResの書き出しに使うFFmpegを選べます。
- 4444と422 HQに対応しているか、短い試験映像で確認できます。
- Windowsで作品をダブルクリックすると、起動中のM3WEで開きます。
- すでに開いている作品は、そのタブに切り替わります。
- 「ヘルプ」でAfter Effectsの連携状況を確認できます。
- WindowsではGPUやドライバー、動画出力の対応状況も確認できます。
- トラックパッドの操作と感度を変更できます。
- 「比較」では、書き出したPNGと現在の画像を並べ、画素の色や白飛びを確認できます。

### English

- Review pending edits before saving or rendering and record just the keys you want.
- Save All now generates a thumbnail for each project, including background tabs.
- Collect files from all scenes into a portable project folder.
- Check estimated storage and available space before collecting files or rendering.
- Review differences between the preview and export settings.
- After a cancellation or an error, retry in the same tab with your previous settings.
- On Windows, select FFmpeg and test its support for ProRes 4444 and 422 HQ.
- Double-click a project in File Explorer to open it in the running editor or switch to its existing tab.
- Check After Effects integration in Help.
- Windows also shows the active GPU, driver and video encoder support.
- Customize trackpad gestures and sensitivity.
- Compare the current image with an exported PNG, sample colors and check for clipping.

## 20261226.1

### 日本語

- キーに登録する前に、ボーン、モーフ、アクセサリの変更を一覧で比較できます。
- 必要な行だけを登録したり、元の値に戻したりできます。
- 選択中のモデルの全表情をまとめて登録・リセットできます。
- MMD のキー設定では H で全表情を登録し、R でボーンの一括補正を開けます。
- 物理演算がオンのキーだけを選べます。
- 外部で編集したテクスチャは、作品を開いたまま再読み込みできます。
- モデルの VMD に視線の動きを記録できます。
- PMM に保存できないカメラやライトの設定は、書き出す前に確認できます。
- Mac でも起動時に新しいバージョンを確認できます。
- Windows、Mac ともに、更新をインストールするタイミングを選べます。

### English

- Review pending bone, morph and accessory changes.
- Choose which ones to key and which to discard.
- Key or reset all morphs on the active model.
- With MMD shortcuts, press H to key all morphs or R to open Adjust bones.
- Select only keys with physics enabled.
- Reload edited textures without reopening your project.
- Export gaze motion as model VMD keys.
- Check which camera and light settings prevent PMM export before writing a file.
- M3WE can now check for updates at startup on Mac.
- On both Windows and Mac, you choose when to install an update.

## 20261225.1

- PMM、PMD、PMX、VMD に対応。
- ボーンや表情のキーを一覧とグラフで編集できます。
- 表情エディターでは、かな入力から口の動きを作り、音ごとに長さと開き方を調整できます。
- 複数のシーンをシーケンスでつなぎ、文字や調整レイヤーを追加できます。
- 画像、動画に加え、モデル別のマットや影、深度、法線、ID を書き出せます。
- Windows 版にユーザー単位のインストーラーと署名付き更新の確認を追加しました。
- After Effects 用の M3WE Link と MMD Link は別途導入できます。
- 作例やモデルの付属を終了しました。
- 旧作品の内蔵モデルは、手元のモデルに差し替えて別名で保存してください。
