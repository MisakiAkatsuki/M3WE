## File formats and working with other applications

Keep an editable copy of your project by choosing **File → Save as…** and saving it as `.m3we`. To return to MMD, choose a format based on what you want to transfer. If you are editing a sequence, open the scene you want to export first.

- **PMM** transfers a scene with links to its models and backgrounds. Copy the model and image files separately.
- **VMD** lets you reuse a model’s motion and expressions or a camera move in another project.
- **VPD** captures a model’s pose and expression at a single frame.

### Open a PMM project and take it back to MMD

1. Choose **File → Open…** and select the `.pmm` file. PMM 0001 requires the original PMD model. Check the motion carefully because this format identifies bones and morphs by their order in the model.
2. Use WAV audio and AVI background video, both starting at frame 0. You can use one background video and one still image.
3. Choose **Export → MMD files → Project PMM…**. Review the list of items that will be omitted, then choose a new filename. M3WE writes just the current scene in PMM 0002 format.
4. Open the new PMM in MMD and check the motion, background and audio.

To apply your edits to a copy of the original PMM 0002, choose **Export → MMD files → Updated copy of source PMM…**. You need the original file, unchanged since you opened it. Save the copy under a different name in the same folder. If you added, removed or replaced a model or accessory, use **Project PMM…** instead.

- **PMM omits** sequence edits, text layers, adjustment layers, credits and baked physics. Lip sync and motion clips lose their editable ranges. Record pending changes as keys before exporting.
- **If export is blocked**, check that there is one camera and one light and that the light is enabled. PMM export also excludes scenes with camera cuts, target cameras, camera rigs or gaze tracking. To transfer gaze motion, export a model VMD.

### Import motion or a pose

1. Select the model in your scene and choose **Motion → Import motion (VMD)…** or **Motion → Import pose (VPD)…**.
2. Check the target models and start frame. Choose **Overwrite** to replace keys at matching frames or **Keep existing** to preserve those keys.
3. For a VMD with model motion, click **Play** or drag the slider to preview it on the target model. Click **Cancel** to skip this VMD without changing the project.
4. Review the frame range and the number of overlaps. Click **Import** for a VMD or **Apply** for a VPD. Unmatched bone and morph keys stay in the `.m3we` project. Choose **Motion → Assign motion…** to map them to the model.

The preview plays the VMD on one model without existing keys or physics. If you choose several targets, the preview uses the model selected in the scene when it is one of those targets. A VMD containing only camera or light keys has no model motion to preview.

For VMD files, **Replace tracks** replaces the existing keys on the incoming tracks, including keys before and after the imported range. It uses the frame numbers in the file. To add motion partway through a scene, choose **Overwrite** or **Keep existing**.

### Export model motion, cameras and poses separately

Choose a command from **Export → MMD files**. For a VMD, record any pending edits as keys first.

- **Motion VMD…** exports the selected model. Clips, lip sync and corrections become keys. With gaze tracking enabled, M3WE writes rotation keys for the affected eyes, head and neck at every frame from frame 0 through the end of the scene. Gaze conversion supports scenes ending at frame 180,000 or earlier.
- **Selected keys VMD…** exports only the selected keys. It adds no model rotation keys for gaze tracking. Choose **Start at frame zero** to move the first exported key to frame 0.
- **Camera and lights VMD…** exports the camera and light you are editing, along with self-shadow keys. Use it to export cameras individually. Select a **Directional** light to transfer light keys.
- **Combined camera VMD…** combines camera switches and tracking in one scene into a single camera track. It records the output camera at every frame from 0 to the last frame of the scene (up to frame 180,000). Dissolves become cuts at the camera switch frames. VMD rounds the field of view to whole degrees. The file contains no light or self-shadow keys.
- **Current pose VPD…** saves bone positions, rotations and morph values, including pending edits at the current frame. Physics simulation and gaze tracking settings are omitted.

If **Motion VMD…** shows a list of unmatched tracks, check the ones you want to include and click **Save as…**.

In MMD, load the same model and select it before importing the motion or pose. Switch to camera and lighting controls to load the camera and light VMD. VMD files omit external parent assignments and cannot distinguish bones or morphs with identical names.

### Create lip sync from VOICEVOX audio

1. Prepare a LAB file exported from VOICEVOX. To include audio or a subtitle, put the WAV or TXT file in the same folder with the same base name.
2. In the scene, select the speaking model and move the playhead to where the phrase should start.
3. Choose **Expressions → Create lip sync from VOICEVOX…** and select a file. If a matching TXT is present, choose whether to add a subtitle.
   - Select **LAB** for lip sync only. The scene audio and its start frame stay in place even if there is a matching WAV.
   - Select **WAV** to place audio and lip sync together using the matching LAB file. M3WE asks before replacing the scene audio.
4. Play the phrase and adjust the opening and duration of each sound in the expression editor. The mouth closes during pauses. If the phrase overlaps another phrase on the same model, move the playhead and try again.

The subtitle is a text layer spanning the imported line. Edit its text and timing in Compositing. A single Undo removes the entire import.

To use the result in MMD, export the model motion as VMD and load the audio separately. Save the project as `.m3we` to keep editing individual sounds.

### Open a VOICEVOX project

Choose **Expressions → Create lip sync from VOICEVOX…** and open a `.vvproj` file. In Dialogue, select all talk lines, an individual line or a vocal track.
Check the model and playhead position, then click **Insert lip sync**.
Talk lines use saved phoneme durations, speech speed, pauses and leading and trailing silence. When you select all lines, M3WE places them in VOICEVOX order.
If a line has no saved timing, that line and the combined option are unavailable. Check its pronunciation in VOICEVOX and save the project again.
Load audio separately for playback. You can also use the matching LAB file for exported speech.

### Create lip sync from a vocal track or score

M3WE derives mouth shapes primarily from Japanese kana and phonetic symbols. It follows notes, rests, gaps between parts and tempo changes. You do not need a voicebank.

| Format | Import behavior |
|---|---|
| VOCALOID | Open `.vsq`, `.vsqx` from versions 3 and 4, `.vpr` from versions 5 and 6, or `.vprx` from version 7 (experimental). |
| UTAU and OpenUtau | M3WE reads Windows-31J and UTF-8 `.ust` files. In `.ustx` projects, vocal parts on the same track are combined at their positions in the song. |
| Synthesizer V | M3WE reads notes in the main track and placed groups in an `.svp` file. |
| VOICEVOX | M3WE uses notes with lyrics in a `.vvproj` file. |
| MusicXML | Open a score with lyrics in `.musicxml`, `.xml` or compressed `.mxl` format. You can select voices and verses with lyrics. M3WE reads measures in written order without expanding repeats. |

1. Choose **Expressions → Import vocal track…** and open the file. In **Dialogue**, choose the model and vocal track.
2. Choose **First note** to align the first sung note with the playhead or **Song start** to include the intro. For example, if your audio starts at frame 0 and includes the intro, move the playhead to frame 0 and choose **Song start**.
3. Check the displayed range and click **Insert lip sync**. M3WE uses lyrics, phonemes, note lengths and tempo to animate the mouth.
4. To hear the vocal track, load the audio file separately with **File → Open audio…**. If the scene already has audio, use **Replace audio…** to change it.

### Reconnect moved assets

1. Open the `.m3we` or PMM 0002 project. In **Locate missing assets**, click **Choose folder…**. If Windows shows a Yes/No prompt, choose **Yes**.
2. Select the common parent folder of the moved models, audio and backgrounds. Review the number of matches and the proposed paths, then click **Relink** or **OK**.
3. If any assets are still missing, choose another folder. You can locate textures separately after the models load. Check the scene and playback, then save as `.m3we` to keep the new paths.

If several files share a name, choose a folder that preserves the original subfolder structure. M3WE keeps working links intact and leaves the original PMM unchanged.
