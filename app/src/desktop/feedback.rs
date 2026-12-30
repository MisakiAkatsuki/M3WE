//! User-facing wording for diagnostics shared by the editor, file workers and CLI.
//! Only exact messages are translated. Keep filenames, error chains and other details intact.
pub(super) fn display(text: String, english: bool) -> String {
    let (ja, en) = match text.as_str() {
        "Windows での ProRes 出力には FFmpeg が必要です。レンダリング画面で ffmpeg.exe を選択してください。" =>
            ("レンダリング画面で ffmpeg.exe を選択してください。",
             "Select ffmpeg.exe in the Render dialog to export ProRes."),
        "選択した形式で書き出せません。FFmpeg の場所と prores_ks への対応を確認してください。" =>
            ("選択した形式には対応していません。別のFFmpegを選択してください。",
             "Select another FFmpeg build with prores_ks support for this format."),
        // Project and file operations
        "操作した作品のタブを選択し直してください" =>
            ("操作する作品のタブを選び直してください。",
             "Select the project tab again."),
        "作品は既に閉じられています" =>
            ("この作品は閉じています。もう一度開いてください。",
             "This project is closed. Open it again to continue."),
        "読み込み先の作品は既に閉じられています"
        | "背景の読み込み先が閉じられています"
        | "追加先の作品は閉じられています"
        | "取り込み先が閉じられました" =>
            ("読み込み先の作品が閉じています。作品を開き直してから、もう一度読み込んでください。",
             "The destination project is closed. Reopen it and import the files again."),
        "この作品は保存中です" =>
            ("この作品の保存が終わるまでお待ちください。",
             "Wait for this project to finish saving."),
        "保存先の拡張子を .m3we にしてください" =>
            ("ファイル名の末尾に .m3we を付けてください。",
             "Use the .m3we extension for the project file."),
        "別のタブで使用中の作品です" =>
            ("そのファイルは別のタブで開いているか、保存中です。別の名前を指定してください。",
             "This file is open in another tab or is being saved. Choose a different name."),
        "保存の確認画面で操作を選択してください" =>
            ("開いている保存の確認画面で、変更を保存するかどうか選んでください。",
             "Choose whether to save your changes in the open dialog."),
        "登録できなかった変更があります。対象を確認してください" =>
            ("キーに登録できなかった変更があります。「未登録」を開き、内容を確認してから保存してください。",
             "Some changes could not be recorded as keys. Open Pending, review the changes, then save again."),
        "読み込み、保存、計算が終わってから操作してください" =>
            ("読み込み、保存、計算がすべて終わるまでお待ちください。",
             "Wait for the current import, save or calculation to finish."),
        "読み込みを中止しました" =>
            ("読み込みを中止しました。",
             "Import cancelled."),
        "素材の読み込みが終わるまでお待ちください"
        | "読み込みの完了をお待ちください"
        | "読み込み中です" =>
            ("素材の読み込みが終わるまでお待ちください。",
             "Wait for the assets to finish loading."),
        "先に設定画面を閉じてください。" =>
            ("設定画面を閉じてから、もう一度お試しください。",
             "Close the settings dialog and try again."),
        "保存履歴を利用できません" =>
            ("保存履歴を開けません。編集中の作品は手動で保存してください。",
             "Save history is unavailable. Save the current project manually."),
        "開く履歴を選択してください" =>
            ("保存履歴から開きたい版を選択してください。",
             "Select a version in the save history."),
        "ファイルを1～64件選んでください" =>
            ("一度に選択できるファイルは 1～64 件です。",
             "Select between 1 and 64 files at a time."),
        "PMXまたはPMDファイルを選択してください" =>
            ("追加するモデルの PMX ファイルまたは PMD ファイルを選択してください。",
             "Select a PMX or PMD model file."),
        "M3WEまたはPMMを選んでください" =>
            ("シーンを取り込むには、M3WE ファイルまたは PMM ファイルを選択してください。",
             "Select an M3WE or PMM file to import a scene."),
        "モデルやモーション、背景は「シーン」に切り替えてから追加してください" =>
            ("モデル、モーション、背景を追加するには、シーケンスからシーンを開いてください。",
             "Open a scene to add a model, motion or background."),
        "表示できる頂点がありません" =>
            ("このモデルには表示できる頂点がありません。",
             "The model has no visible vertices."),
        "モデルの読み込みが完了していません" =>
            ("モデルの読み込みが終わるまでお待ちください。",
             "Wait for the model to finish loading."),
        "モデルの候補が変わりました。選び直してください" =>
            ("モデルの一覧が変わりました。追加するモデルを選び直してください。",
             "The model list changed. Select the model to add again."),
        "モーションの読み込みを確定するか、取り消してください" =>
            ("読み込み中のモーションを適用するか、読み込みをキャンセルしてください。",
             "Apply the motion or cancel the import."),
        "モデルが多すぎます" =>
            ("シーンのモデルとアクセサリの合計数が上限を超えています。",
             "The scene exceeds the combined limit for models and accessories."),
        "PMD モデルを選択してください"
        | "PMDモデルを選んでください" =>
            ("編集する PMD モデルを選択してください。",
             "Select the PMD model to edit."),
        "PMDと同じフォルダーか、その中にあるファイルを選んでください" =>
            ("PMD ファイルと同じフォルダーか、その下のフォルダーにある画像を選択してください。",
             "Choose an image in the PMD file’s folder or one of its subfolders."),
        "編集するPMDが変わりました。編集画面を開き直してください"
        | "編集中のPMDが変わりました" =>
            ("編集する PMD モデルが変わりました。PMD の編集画面を開き直してください。",
             "The PMD model changed. Reopen the PMD editor."),
        "PMDの編集を完了してください" =>
            ("PMD の編集を終えてから、もう一度お試しください。",
             "Finish editing the PMD model and try again."),
        "複製保存を完了してから操作してください" =>
            ("PMD のコピーを保存しています。保存が終わるまでお待ちください。",
             "Wait for the PMD copy to finish saving."),
        "モデルが変更されたため保存を中止しました" =>
            ("編集を始めた後に元のモデルが変更されたため、保存を中止しました。モデルを開き直してください。",
             "The original model changed during editing. Saving stopped. Reopen the model."),

        // Pending changes and target selection
        "未登録の編集を先に登録するか、取り消してください"
        | "未登録の編集を先に登録するか取り消してください"
        | "未登録の変更を登録または取り消してください"
        | "未登録の変更を登録するか元に戻してください"
        | "未登録の変更を登録または破棄してください"
        | "未登録の変更を登録するか取り消してください"
        | "未登録のポーズを登録するか破棄してください"
        | "未登録のポーズを登録または破棄してください"
        | "未登録のポーズを登録または取り消してください"
        | "未登録のポーズをキーに登録するか、編集を取り消してください"
        | "未登録のポーズ・表情を先に登録または破棄してください"
        | "対象の未登録のポーズや表情を登録または破棄してください"
        | "キーを登録するか変更を取り消してください"
        | "未登録の変更をキーに登録するか、取り消してから切り替えてください"
        | "未登録の変更をキーに登録するか、取り消してから使用箇所を移動してください"
        | "書き出す前に、未登録の編集をキーに登録するか取り消してください"
        | "未登録の編集を登録するか破棄してください" =>
            ("「未登録」を開き、残す変更をキーに登録し、不要な変更を破棄してください。",
             "Open Pending. Record the changes you want to keep as keys and discard the rest."),
        "未登録の内容が変わりました" =>
            ("未登録の内容が変わりました。「未登録」を開き直してください。",
             "The pending edits changed. Reopen Pending."),
        "このフレームに未登録のボーンがありません" =>
            ("このフレームには、未登録の変更があるボーンはありません。",
             "No bones have pending changes at this frame."),
        "このモデルに未登録のボーンがありません" =>
            ("このモデルには、未登録の変更があるボーンはありません。",
             "No bones in this model have pending changes."),
        "未登録の表情を登録するか、破棄してから切り替えてください" =>
            ("切り替える前に、変更したモーフのキーを登録するか、変更を破棄してください。",
             "Record or discard the pending morph changes before switching."),
        "別のフレームに未登録の変更があります"
        | "未登録キーのあるフレームに戻ってください" =>
            ("未登録の変更があるフレームに戻り、変更をキーに登録するか、破棄してください。",
             "Return to the frame with pending changes and record or discard them."),
        "現在のクリップを更新するか「戻す」で変更を取り消してください"
        | "編集中のクリップを反映するか「戻す」で取り消してください"
        | "編集中のクリップを反映するか、元に戻してから更新してください" =>
            ("編集中のクリップに変更を反映するか、変更を取り消してください。",
             "Apply or revert the changes to the current clip."),
        "クリップの配置を確定または取り消してください"
        | "クリップの配置を確定するか、取り消してください"
        | "前のクリップの配置を確認してください" =>
            ("先にクリップの配置を確定するか、キャンセルしてください。",
             "Confirm or cancel the current clip placement."),
        "モデルを選択してください"
        | "モデルを選んでください"
        | "対象モデルを選択してください"
        | "操作するモデルを選び直してください" =>
            ("操作するモデルを選択してください。",
             "Select the model you want to edit."),
        "モデルがありません" =>
            ("選択したモデルが見つかりません。モデルを選び直してください。",
             "The selected model is unavailable. Select a model again."),
        "先にモデルを開いてください" =>
            ("先にシーンにモデルを追加してください。",
             "Add a model to the scene first."),
        "アクセサリを選択してください" =>
            ("操作するアクセサリを選択してください。",
             "Select the accessory you want to edit."),
        "ボーンを選択してください"
        | "ボーンを選んでください" =>
            ("操作するボーンを選択してください。",
             "Select the bone you want to edit."),
        "キー一覧でボーンを選んでください" =>
            ("「キー一覧」でボーンを選択してください。",
             "Select a bone in the key list."),
        "モデルまたはボーンを選択してください" =>
            ("モデルまたはボーンを選択してください。",
             "Select a model or bone."),
        "モデルを操作ビューに表示してください" =>
            ("操作ビューでモデルを表示してから選択してください。",
             "Show the model in the work view before selecting it."),
        "このボーンは位置が固定されています。移動できるボーンを選択してください" =>
            ("このボーンは位置が固定されています。移動できるボーンを選択してください。",
             "This bone has a fixed position. Select a movable bone."),
        "対象が変わりました。選び直してください"
        | "操作対象が変わりました。もう一度選択してください"
        | "対象の状態が変わりました。もう一度選択してください"
        | "編集対象を選び直してください" =>
            ("編集対象が変わりました。操作する項目を選び直してください。",
             "The selection changed. Select the item you want to edit again."),
        "選択中のモデルが変わりました"
        | "操作先のモデルが変わりました"
        | "対象のモデルが変わりました。内容を確認してください" =>
            ("選択中のモデルが変わりました。編集するモデルを確認してください。",
             "The selected model changed. Check which model you are editing."),
        "この方向にキーがありません" =>
            ("この方向にはキーがありません。",
             "There are no more keys in this direction."),
        "キーを選択してください"
        | "選択したキーを確認してください" =>
            ("編集するキーを選択してください。",
             "Select the keys to edit."),
        "制御キーを選択してください" =>
            ("編集する制御キーを選択してください。",
             "Select the control key to edit."),
        "異なる時刻のキーを選択してください" =>
            ("異なるフレームにあるキーを選択してください。",
             "Select keys at different frames."),
        "移動先は0〜1000000 Fで指定してください" =>
            ("移動先を 0～1,000,000 F の範囲で指定してください。",
             "Choose a destination between frames 0 and 1,000,000."),
        "先にキーをコピーしてください" =>
            ("貼り付けるキーを先にコピーしてください。",
             "Copy the keys you want to paste first."),
        "同じトラックのクリップと元の動きは別々に選択してください" =>
            ("同じトラックでは、クリップのキーと元の動きのキーを別々に選択してください。",
             "Select clip keys and original motion keys separately on the same track."),
        "補間する区間を選択してください"
        | "補間する区間には2つ以上のキーが必要です" =>
            ("同じトラックで 2 つのキーに挟まれた区間を選択してください。",
             "Choose an interval between two keys on the same track."),
        "補間するキーを選択してください" =>
            ("補間を調整するキーを選択してください。",
             "Select the key whose interpolation you want to edit."),
        "補間を調整できる軸を選択してください"
        | "補間の軸を選択してください" =>
            ("補間を調整する軸を選択してください。",
             "Select the axis whose interpolation you want to edit."),
        "制御点の座標は0〜127で指定してください" =>
            ("制御点の座標は 0～127 の範囲で指定してください。",
             "Enter control point coordinates between 0 and 127."),
        "再生範囲が作品の長さを超えています"
        | "作品の長さに収まる開始と終了を指定してください" =>
            ("開始フレームから終了フレームまでが作品の長さに収まるように指定してください。",
             "Choose a start and end frame within the project’s duration."),
        "このフレームにはすでにマーカーがあります" =>
            ("このフレームにはすでにマーカーがあります。別のフレームを選択してください。",
             "This frame already has a marker. Choose a different frame."),
        "クリップを選択してください"
        | "クリップを選んでください"
        | "編集するクリップを選択してください" =>
            ("編集するクリップを選択してください。",
             "Select the clip to edit."),
        "クリップの対象が変わりました"
        | "クリップの行が見つかりません" =>
            ("クリップを選び直してください。",
             "Select the clip again."),
        "一時ポーズを選択してください" =>
            ("使いたい一時ポーズを選択してください。",
             "Select a temporary pose."),
        "一時保存したポーズがありません" =>
            ("このモデルには一時保存したポーズがありません。",
             "This model has no temporary poses."),
        "同じ名前のポーズがあります" =>
            ("同じ名前のポーズがあります。別の名前を入力してください。",
             "A pose with that name already exists. Enter a different name."),
        "ポーズ名を120文字以内で入力してください" =>
            ("ポーズ名は 120 文字以内で入力してください。",
             "Enter a pose name of up to 120 characters."),

        // Timeline, sequence and camera
        "シーケンスを開いてください" =>
            ("シーケンスを開いてから操作してください。",
             "Open the sequence to use this command."),
        "シーケンスにシーンを配置してください" =>
            ("シーケンスにシーンを 1 つ以上配置してください。",
             "Place at least one scene in the sequence."),
        "シーンが見つかりません"
        | "元シーンがありません"
        | "元シーンが変わりました" =>
            ("元のシーンを確認できません。シーンを選び直してください。",
             "The source scene is unavailable. Select a scene again."),
        "同じ名前のシーンがあります" =>
            ("同じ名前のシーンがあります。別の名前を入力してください。",
             "A scene with this name already exists. Enter a different name."),
        "このシーンを使うカットを選んでください" =>
            ("このシーンを使っているカットをシーケンスで選択してください。",
             "Select a cut that uses this scene in the sequence."),
        "ディゾルブを除いたカットの途中に再生位置を移してください" =>
            ("カットを分割するには、再生位置をカット内のディゾルブと重ならない位置に移動してください。",
             "To split the cut, move the playhead inside the cut and outside the dissolve."),
        "隣のカットに収まる長さを指定してください" =>
            ("ディゾルブが前後のカットに収まるように、長さを短くしてください。",
             "Shorten the dissolve so it fits both cuts."),
        "カットには全体用のエフェクトを選んでください" =>
            ("シーケンスのカットには、画面全体にかかるエフェクトを選択してください。",
             "For a cut in the sequence, choose an effect that applies to the entire image."),
        "カットを選び直してください" =>
            ("シーケンスで編集するカットを選び直してください。",
             "Select the cut to edit in the sequence again."),
        "マップとマットは元シーンから書き出してください" =>
            ("マップやマットを書き出すには、シーケンスから元のシーンを開いてください。",
             "Open the source scene to export maps or mattes."),
        "カメラを選択してください" =>
            ("操作するカメラを選択してください。",
             "Select a camera to edit."),
        "切り替え位置を選び直してください" =>
            ("カメラを切り替える位置を選び直してください。",
             "Select the camera switch again."),
        "切り替えるカメラと位置を確認してください" =>
            ("切り替え先のカメラと、切り替えるフレームを確認してください。",
             "Check the destination camera and the frame where it should become active."),
        "構図を登録するには操作ビューに切り替えてください" =>
            ("現在の構図をカメラに登録するには、操作ビューに切り替えてください。",
             "Switch to the work view to record its framing on the camera."),
        "出力に使っているカメラです。基本カメラと切り替え位置を確認してください" =>
            ("このカメラは出力に使われています。基本カメラや切り替え先から外してから削除してください。",
             "This camera is in use. Remove it from the default camera setting or any camera switches before deleting it."),

        // Expressions and singing data
        "表情編集を閉じてから操作してください" =>
            ("「表情編集」を閉じてから、もう一度お試しください。",
             "Leave the expression editor and try again."),
        "表情編集中は表示枠を変更できません" =>
            ("表示枠を変更するには「表情編集」を閉じてください。",
             "Leave the expression editor to change the display group."),
        "読みを入力してください" =>
            ("セリフの読みを入力してください。",
             "Enter the phonetic reading of the line."),
        "読みが長すぎます。区間を分けてください" =>
            ("読みが長すぎます。セリフを複数の区間に分けてください。",
             "The reading is too long. Split the line into shorter segments."),
        "読みの区切りを確認してください。入力欄で間を削除できます" =>
            ("読みの区切りを確認してください。不要な間は読みの入力欄で削除できます。",
             "Check the syllable breaks. Remove unwanted pauses in the reading field."),
        "口を閉じる音は、開きを変更できません" =>
            ("口を閉じる音では、口の開きを調整できません。",
             "You cannot adjust the mouth opening for a closed-mouth sound."),
        "この音は固定されています" =>
            ("この音は固定されています。編集するには固定を解除してください。",
             "This sound is locked. Unlock it to edit it."),
        "セリフを選択してください"
        | "再生するセリフを選んでください" =>
            ("対象のセリフを選択してください。",
             "Select a line of dialogue."),
        "対象が変わりました。選択中のセリフを確認してください" =>
            ("編集対象が変わりました。セリフを選び直してください。",
             "The selection changed. Select the line again."),
        "既存の口パクと重なります。区間を開いて編集してください" =>
            ("すでに口パクがある位置です。編集するには、その区間を開いてください。",
             "There is already lip sync at this position. Open the existing segment to edit it."),
        "既存の口パクと重なります。配置位置を変更してください"
        | "ほかのセリフと重なっています。区間を調整してください" =>
            ("別のセリフと重なっています。位置または長さを調整してください。",
             "This overlaps another line. Adjust the start time or duration."),
        "目のモーフを選んでください"
        | "目のモーフを選択してください" =>
            ("目のモーフを選択してください。",
             "Select an eye morph."),
        "まばたきのモーフを選択してください" =>
            ("まばたきに使うモーフを選択してください。",
             "Select the morph for blinking."),
        "歌唱データを選んでください" =>
            ("VOCALOID、UTAU、OpenUtau、Synthesizer V、VOICEVOX または MusicXML のファイルを選択してください。",
             "Select a VOCALOID, UTAU, OpenUtau, Synthesizer V, VOICEVOX or MusicXML file."),
        "MusicXML を読み取れません" =>
            ("MusicXML を読み取れません。歌詞のある楽譜を MusicXML または圧縮 MusicXML で保存してください。",
             "Could not read the score. Save a score with lyrics as MusicXML or compressed MusicXML."),
        "MusicXML に歌詞のある音符がありません" =>
            ("楽譜に歌詞がありません。音符に歌詞を付けてから読み込んでください。",
             "This score has no lyrics. Add lyrics to the notes before importing it."),
        "VVPROJ を読み取れません" =>
            ("VOICEVOX のプロジェクトを読み取れません。発音時間やテンポを確認してください。",
             "Could not read this VOICEVOX project. Check speech timing and tempo."),
        "VVPROJ に発音時間や歌詞のある音符がありません" =>
            ("VOICEVOX でセリフの発音時間を確定するか、音符に歌詞を付けてプロジェクトを保存してください。",
             "Save the VOICEVOX project with timed speech or notes with lyrics."),
        "SVP を読み取れません" =>
            ("SVP を読み取れません。音符とグループの参照先を確認してください。",
             "Could not read the SVP file. Check the notes and group references."),
        "UST を読み取れません" =>
            ("UST を読み取れません。文字コードが Windows-31J または UTF-8 で、音符の長さと歌詞があることを確認してください。",
             "Check that the UST file uses Windows-31J or UTF-8 and contains note lengths and lyrics."),
        "USTX を読み取れません" =>
            ("USTX を読み取れません。歌唱パートを含む OpenUtau のプロジェクトを選択してください。",
             "Choose an OpenUtau project that contains vocal parts."),
        "歌唱データのテンポが不正です" =>
            ("テンポに正の数値を指定した歌唱データを選択してください。",
             "The tempo in the vocal track must be a positive number."),
        "32 MB 以内の歌唱データを選んでください" =>
            ("歌唱データのファイルは 32 MB 以下のものを選択してください。",
             "Choose a vocal track file of 32 MB or less."),
        "歌唱データ部分が 32 MB を超えています" =>
            ("歌唱データのサイズが上限を超えています。曲を分割し、展開後のデータを 32 MB 以内にしてください。",
             "The vocal track is too large. Split the song into parts of up to 32 MB each when uncompressed."),
        "10万音符以内のファイルを選んでください"
        | "VSQ 全体で10万音符以内にしてください" =>
            ("歌唱データの音符が 10 万個を超えています。曲を分割してから読み込んでください。",
             "The file contains more than 100,000 notes. Split the song before importing it."),
        "VOCALOID3 または 4 の VSQX を選んでください" =>
            ("VOCALOID3 または VOCALOID4 で保存した VSQX ファイルを選択してください。",
             "Choose a VSQX file saved in VOCALOID3 or VOCALOID4."),
        "VSQ に歌詞と発音を含む音符がありません" =>
            ("歌詞と発音記号の両方を含む音符が VSQ ファイルにありません。",
             "No notes in this VSQ file contain both lyrics and phonetic symbols."),
        "歌唱トラックに読み込める音符がありません" =>
            ("歌唱トラックに読み込める音符がありません。音符のあるトラックを確認してください。",
             "No notes could be imported. Check that a vocal track contains notes."),
        "VPR または VPRX を開けません"
        | "通常の VPR または VPRX を選んでください" =>
            ("歌唱データを開けません。VPR または VPRX ファイルを選び直してください。",
             "The vocal track could not be opened. Select a VPR or VPRX file again."),
        "音符がシーンの範囲外です。開始位置を確認してください" =>
            ("すべての音符が 0～1,000,000 F の範囲に収まるよう、配置位置を調整してください。",
             "Adjust the start position so all notes fall between frames 0 and 1,000,000."),

        // Preview and output
        "この起動中に保存したPNGはありません" =>
            ("M3WE を起動してから、まだ PNG 画像を保存していません。",
             "No PNG images have been saved since M3WE started."),
        "プレビューを準備中です"
        | "プレビューの準備が必要です"
        | "プレビューの準備をお待ちください"
        | "表示の準備が終わるまでお待ちください"
        | "描画の準備中です"
        | "この作品のプレビューを準備中です"
        | "プレビューの表示を待ってください" =>
            ("プレビューが表示されるまでお待ちください。",
             "Wait for the preview to appear."),
        "表示を更新しています。描画後にもう一度取得してください" =>
            ("表示を更新しています。プレビューが切り替わってから、もう一度お試しください。",
             "The view is updating. Try again when the new preview appears."),
        "描画装置が切り替わりました"
        | "表示中の作品が変わりました。もう一度お試しください"
        | "描画設定が変更されました" =>
            ("プレビューが切り替わりました。現在の表示を確認してから、もう一度お試しください。",
             "The preview changed. Check the current view and try again."),
        "前の描画設定を反映中です" =>
            ("直前の画質設定が反映されるまでお待ちください。",
             "Wait for the previous quality settings to take effect."),
        "この作品の影や反射を画像に含めるには、DirectX 12 に切り替えるか「書き出し」から画像を保存してください" =>
            ("影や反射を含めるには、描画方式を DirectX 12 に切り替えるか、「書き出し」から画像を保存してください。",
             "To include shadows and reflections, switch to DirectX 12 or save the image from the Export menu."),
        "処理中にクリップボードが更新されたため、画像のコピーを中止しました" =>
            ("ほかの内容がクリップボードにコピーされたため、画像のコピーを中止しました。",
             "The clipboard contents changed. M3WE cancelled the image copy to keep the new contents."),
        "クリップボードを開けません" =>
            ("クリップボードを開けません。少し待ってからもう一度コピーしてください。",
             "The clipboard is unavailable. Wait a moment and copy the image again."),
        "コピーする画像が大きすぎます" =>
            ("画像が大きすぎてコピーできません。出力サイズを小さくしてください。",
             "The image is too large to copy. Reduce the output size."),
        "PNGのファイル名を確認してください" =>
            ("ファイル名の末尾に .png を付けてください。",
             "Use the .png extension for the image."),
        "PNGの保存先を選んでください" =>
            ("PNG 画像の保存先フォルダーを選択してください。",
             "Choose a destination folder for PNG images."),
        "PNG の空き番号がありません" =>
            ("PNG 画像の連番を使い切りました。別の名前か保存先を指定してください。",
             "All numbered PNG filenames are in use. Choose a different name or folder."),
        "画像の保存が終わるまでお待ちください" =>
            ("画像の保存が終わるまでお待ちください。",
             "Wait for the images to finish saving."),
        "現在の書き出しが終わるまでお待ちください"
        | "書き出し中です" =>
            ("現在の書き出しが終わるまでお待ちください。",
             "Wait for the current export to finish."),
        "書き出しを中止しました" =>
            ("書き出しを中止しました。",
             "Export cancelled."),
        "プレビューを中止しました" =>
            ("プレビューの作成を中止しました。",
             "Preview cancelled."),
        "先にプレビューを作成してください" =>
            ("先にレンダリングのプレビューを作成してください。",
             "Generate a render preview first."),
        "JSXのみの書き出しに画像プレビューはありません" =>
            ("JSX ファイルだけを書き出す場合は、画像をプレビューできません。",
             "Image previews are unavailable when exporting only a JSX file."),
        "トラックが変わりました。書き出しを開き直してください"
        | "書き出し形式が変わりました" =>
            ("書き出しの設定が変わりました。書き出し画面を開き直してください。",
             "The export settings changed. Reopen the export dialog."),
        "保存先のフォルダーを選択してください"
        | "出力先が不正です"
        | "映像の保存先がありません" =>
            ("書き出し先のフォルダーを選択してください。",
             "Choose a destination folder for the export."),

        // Physics and layout
        "この作品は処理中です" =>
            ("この作品の計算が終わるまでお待ちください。",
             "Wait for the calculation for this project to finish."),
        "GPU物理演算を有効にしてから固定してください" =>
            ("GPU で計算した動きを固定するには、先に GPU 物理演算を有効にしてください。",
             "Enable GPU physics before baking motion on the GPU."),
        "物理演算で動くボーンがありません"
        | "物理演算の対象ボーンがありません" =>
            ("物理演算で動くボーンがありません。モデルの剛体とボーンの設定を確認してください。",
             "No bones are driven by physics. Check the model’s rigid bodies and bone settings."),
        "計算中に内容または範囲が変わったため、結果を適用しませんでした" =>
            ("計算中に作品の内容または対象範囲が変わりました。範囲を確認してからもう一度計算してください。",
             "The project or range changed during the calculation. Check the range and run the calculation again."),
        "カメラまたは物理演算の変更があるため、計算結果を適用しませんでした" =>
            ("カメラまたは物理演算の設定が変わったため、計算結果を適用しませんでした。もう一度計算してください。",
             "The camera or physics settings changed. The result was not applied. Run the calculation again."),
        "固定データが 28 MB を超えます。固定範囲を短くしてください" =>
            ("固定するデータが 28 MB を超えます。固定する範囲を短くしてください。",
             "The baked data exceeds 28 MB. Shorten the bake range."),
        "0 F からの計算量が上限を超えます。終了フレームか演算頻度を下げてください" =>
            ("0 F からの計算量が上限を超えます。終了フレームを早めるか、計算頻度を下げてください。",
             "The calculation from frame 0 exceeds the limit. Choose an earlier end frame or a lower simulation rate."),
        "XYZは−1000〜1000の間で入力してください" =>
            ("X、Y、Z の値はそれぞれ −1,000～1,000 の範囲で入力してください。",
             "Enter each X, Y and Z value between −1,000 and 1,000."),
        "レイアウト名は改行を含めず30文字以内で入力してください" =>
            ("レイアウト名は 30 文字以内で入力してください。改行は使えません。",
             "Use up to 30 characters for the layout name, with no line breaks."),
        "同じレイアウト名が使われています" =>
            ("同じ名前のレイアウトがあります。別の名前を入力してください。",
             "A layout with this name already exists. Enter a different name."),
        "レイアウト一覧が変更されました。開き直してください"
        | "レイアウト一覧を開き直してください" =>
            ("レイアウトの一覧が変わりました。一覧を開き直してください。",
             "The layout list changed. Reopen the list."),
        "同じパネルを複数の場所に配置できません" =>
            ("同じパネルを複数の場所に配置することはできません。",
             "Each panel can appear in only one place."),
        "メインウィンドウにパネルを1つ残してください" =>
            ("メインウィンドウにはパネルを 1 つ以上残してください。",
             "Keep at least one panel in the main window."),
        _ => return text,
    };
    if english { en } else { ja }.to_owned()
}
