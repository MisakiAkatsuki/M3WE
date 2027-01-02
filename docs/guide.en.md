# M3WE user guide

Use M3WE to animate a model, add expressions, frame the shot and render a movie. For your first project, make the model turn its head and look forward again. You’ll save the project, reopen it and export a short video.

If you already have an MMD project or motion file, see [File formats and working with other applications](interchange.en.md) for PMM, VMD and VPD import and export. The same chapter covers lip sync from VOICEVOX speech, vocal tracks and MusicXML scores with lyrics.

## Installation and setup

### Windows

Use Windows 11 on an x64 PC with a GPU and driver that support Vulkan or DirectX 12. If the WebView2 Runtime is missing, the installer needs an internet connection to download it.

1. Extract `M3WE_Windows_x64.zip`. If you plan to install the plug-ins, quit After Effects and Premiere Pro first.
2. Run the installer whose name ends in `x64-full-setup.exe`. It installs the editor for your Windows account. With administrator approval, it adds the plug-ins to Adobe’s shared **MediaCore** folder.
3. Open M3WE from the Start menu.

### Mac

M3WE requires a Mac with Apple silicon and macOS 13 or later. It uses Metal for rendering.

1. Extract `M3WE_macOS_arm64.zip`. If you plan to install the plug-ins, quit After Effects and Premiere Pro first.
2. Open the `.pkg` file whose name starts with `M3WE_` and select the components you need.
3. In Finder, open the Applications folder in your home folder and launch M3WE.

### Choose a language and keyboard layout

M3WE initially follows your system language and appearance. To change either, open **View** and choose **Language** or **Appearance**.

Press **F1** to search Quick Help. Select a topic marked with an arrow to open the matching section of the guide in your browser. To browse the table of contents, choose **Help → User Guide**.

To run a command directly, press `Ctrl+P` on Windows or `⌘P` on Mac. Search for “lip sync” to edit mouth movements. Add another keyword, as in “lip sync import”, to narrow the results.

On Windows, choose **Help → System information** to see the active GPU, driver and graphics API. The dialog lists registered MP4 encoders and tests both ProRes profiles with FFmpeg. **Copy results** excludes project names and file paths.

Press **F2** to open **Keyboard shortcuts…** and choose the M3WE or MMD shortcuts. This guide uses the M3WE shortcuts. If a function key controls brightness or volume on your Mac, hold the Globe or `fn` key while pressing it.

### Identify projects by thumbnail

Choose **Edit → Preferences…** (`Ctrl+,`) on Windows or **M3WE → Settings…** (`⌘,`) on Mac. Some versions of macOS call it **Preferences…**. Under **Files & Saving**, turn on **Save a thumbnail in the project file**, select a type, and choose **OK**.

- **Current frame** uses the frame at each manual save. This is the default.
- **Cover frame** uses a scene or sequence frame you choose for each project. Move to the frame and select **Use current frame**. You can also set or clear it under **File → Project thumbnail**. Without a cover, each save uses the current frame.
- **Scene grid** combines the first four scenes in scene list order. A scene appears only once even if several cuts use it. Each scene uses its cover frame, the first custom cut thumbnail for that scene, or its saved position, in that order.

Your choice takes effect on the next manual save. Anyone with the `.m3we` file can see its embedded image. To share a file without an image, turn the switch off and choose **Save** for that project. **Save all** only writes projects with unsaved changes. File Explorer and Finder may briefly display a cached image.

## Animate and save your first scene

On Windows, double-click an associated `.m3we` file to open it in a tab in the running editor. If the project is already open, M3WE switches to its tab. To work in a separate window, right-click the project in File Explorer and choose **Open in a new window**.

### Load a model

1. Locate a `.pmx` or `.pmd` file and its texture images. Keep the original folder structure so the model can find its textures.
2. Choose **Add model…** on the start screen. If you already opened an empty scene, use **Scene → Add model…**.
3. Check the destination and the model preview, then click **Add**. Click the model name in the **Scene** panel on the left to see its bones.

Follow the same steps for a `.pmx` or `.pmd` stage. To load an `.x` stage or prop, or a `.vac` file with placement information, choose **Scene → Add accessory…**.

### Turn the head with three keys

A bone controls a joint or part of the model. A keyframe, or key, stores its position and rotation at a particular time. For this exercise, choose a model with a head bone that can rotate. The letter `F` denotes a frame number. The first frame is 0.

1. Open **Keys** at the bottom and turn off **Timeline → Auto key** so you can decide when to record each pose.
2. Select the head bone on the left. It may be named `頭`. Set the current frame beside the playback controls to 0 and click **Set key** to record the starting pose.
3. Go to frame 15. In **Properties** on the right, note the Y value under **Rotation**, then increase it by about 20 degrees. Confirm the value and click **Set key**.
4. Go to frame 30, restore the original Y value and click **Set key**. You should see diamonds on the head track at frames 0, 15 and 30.
5. Click frame 30 on the time ruler and press `N` to set the end of the playback range. Click frame 0 and press `B` to set the start. Press `Space` to watch the head turn and return to its starting position. Press it again to stop.

While you’re typing a number, `Enter` confirms the value. Once you leave the input field, `Enter` works like **Set key**.

### Frame the shot, save and reopen

1. Choose **Work view** above the preview. Scroll to zoom in on the face and drag with the middle mouse button to position it.
2. At frame 0, choose **Camera** on the left and click **Key view** on the right. Switch to **Output camera** and check that the face stays in the frame throughout the turn.
3. Choose **File → Save as…** and save the project as `.m3we`. The project links to the original models, textures and audio, so keep those files with it.
4. Close the project tab and use **File → Open…** to reopen the saved file. To adjust the turn, change the rotation at frame 15 and set a key at that same frame. Press `Ctrl+S` on Windows or `⌘S` on Mac to save the changes.

### Render a short test movie

Choose **Export → Render…**, then **Movie** and **MP4**. Check that **Source** is the scene you edited and that **Playback range** covers frames 0 to 30. Choose a folder and a filename, then click **Start render**. Open the finished movie to check the motion and framing.

## Review pending changes and set keys

### Choose which changes to keep

With **Auto key** off, you can try changes to bones, morphs and accessories before recording them as keys. A morph controls an expression such as a blink or a smile. Record the changes you want to keep before playing back or switching scenes.

1. Open **Timeline → Review pending changes…**. Compare the model, item and values before and after each change. **Replaces key** means there’s already a key at this frame.
2. Check the rows you want to keep. To select a group, search for a model or bone name and click **Select matches**. Checked rows stay selected even when a new search hides them.
3. Check the count and click **Key selected**. Unchecked changes stay pending. To undo just the changes you don’t want, check those rows and choose **Discard selected…**, then confirm.

Clear the search and click **Key all** to record all pending changes to models and accessories in the scene. From the timeline, press `Ctrl+Enter` on Windows or `⌘Return` on Mac.

When saving, check the frame number and the number of pending changes. Choose **Record keys and save** to include them all. To include only some, choose **Review changes…**, uncheck any changes you want to keep pending, then choose **Confirm selection** and save. Unchecked edits stay in the editor and are omitted from the file. If you were closing the project or quitting, the project stays open so you can continue editing.

### Select edited bones or key several tracks together

- **To select bones you’ve adjusted**, select the model and choose **Select pending bones** from the menu beside **Set key**. Selecting them adds no keys. Check the pose, then click **Set key** for one bone or the button showing the number of bones for a group.
- **To record several tracks at once**, select the first track and check additional tracks in the menu beside **Set key**. For example, select the camera track, check the light and click **Key 2 tracks** to record both current values. Use **Clear selection** to return to a single track.
- **To record adjustments as you make them**, turn on **Auto key**. Check the current frame before moving a bone. Use **Save** to write your edits to the project file.

### Use the MMD shortcuts

With the MMD shortcuts, press `P` to play or stop, `Z` to move, `X` to rotate and `S` to select pending bones. Take care when switching layouts because `S` sets a key with the M3WE shortcuts. With the MMD shortcuts you can overwrite keys at frame 0, but you can’t delete them.

With the MMD shortcuts, select bone keys and press `R` to open **Adjust bones**. Select a model and press `H` to key all its morph weights at the current frame.

## Pose a model and set up a reference in Work view

### Pick overlapping joints

1. Select the model and turn on **Select bones** in **Work view**. Choose **All bones** in the adjacent menu to include helper and end bones. Switching back to **Controls only** removes hidden bones from the selection.
2. Click a joint marker or a line connecting two joints. Squares mark bones you can move, yellow circles mark joints controlled by inverse kinematics (IK), and orange marks your selection.
3. Click repeatedly in the same spot to cycle through overlapping bones. To choose from a list of names, hold `Alt` on Windows or `Option` on Mac and click.
4. Hold `Shift` and click a bone to add or remove it. To select several joints, start in an empty area and drag a box around them.

Select a model and choose **Expressions → Morph thumbnails…** to preview each morph individually in the model’s rest pose. Click a thumbnail and switch between **Original** and **Strength 100%** to compare. For outfits or stages, try **Whole model** or **Current camera** under **View**. Double-click a thumbnail to select that morph for editing. Adjust its strength and record keys in the editor.

To find a bone or morph by name, press `Ctrl+F` on Windows or `⌘F` on Mac. To select a group such as an arm or fingers, choose the model’s display group in the Scene panel and click **Select**.

### Adjust the view and pose

Drag with the right mouse button to orbit and the middle button to pan. If you lose sight of the model, choose **View → Frame model**. Moving around in Work view leaves output camera keys unchanged.

The **X, Y and Z** axes in the lower right of Work view follow the viewing angle. A small ring marks the negative end of each axis. Click either end of X for a side view, Y for the top or bottom, or Z for the front or back. When looking straight down an axis, click its center label to flip to the opposite side.

Select a joint, choose **Move** or **Rotate**, then drag an axis or ring to adjust the pose. Double-click an empty area of the background to switch between bone markers and transform handles while keeping the same selection.

### Match the pose to a reference image or movie

1. Go to the frame where the reference movie should start and choose **View → Work view background…**.
2. Choose **Image or video**, select a file and adjust its position, scale and opacity. For a movie, click **Here** to set its start to the current frame.
3. Check the preview and click **OK**. The project saves the path and settings for each scene. Choose **Match output** to return to the output background.

Reference images and movies stay out of the output camera, copied frames and exports. To include a background in the finished movie, load it with **Scene → Output background → Open background…**.

## Edit timing and motion curves

### Visible range, playback range and last frame

- The **Visible range** bar shows which part of the timeline you’re viewing. Drag its center to scroll or either end to change the zoom. You can also use the slider between − and +. Press `Shift+Home` to see the full timeline.
- Use the bar beneath the time ruler to set the **Playback range**. Drag either end to set the first and last frames or the center to move the range without changing its length. Press `Home` or `End` to jump to either end.
- **Last frame** sets the length of the scene. Drag the number in the playback bar or click to type a value. You can’t shorten a scene past its last key. The cuts in a sequence determine its length automatically.

Scroll the mouse wheel to move through time. Hold `Alt` on Windows or `Option` on Mac while scrolling to zoom. In **Keys**, hold `Shift` while scrolling to move up and down the tracks.

### Select and retime keys

Click the time ruler to move the playhead. In **Keys**, drag a diamond horizontally to change its timing. To move several keys together, drag a box around them starting from an empty area, then drag the selection.

Right-click a track name to select all its keys. Hold `Shift` and right-click another track name to add or remove its keys. Triangles at the top or bottom indicate keys outside the visible rows. Click a triangle to jump to the nearest such track.

**Reverse a motion.** Select all the keys in the part of a track you want to reverse. In **Keys**, choose **Timing → Reverse time**. For consecutive bone or camera keys, M3WE also reverses the interpolation curves. A motion that starts slowly and speeds up will slow to a stop when reversed.

### Change the speed between keys

1. Choose a bone or camera with at least two keys and select the keys for the interval you want to change. Press `F3` to open **Graph**. To keep the key list in view, click the graph button beside the track name.
2. Choose the motion or rotation axis. In **Curves** on the right, try **Linear** or **Ease in/out**. Drag the control points to fine-tune how quickly the motion starts or stops.
3. Play the same interval to compare the motion. From the **Graph** tab, press `F3` again to return to **Keys**.

### Add a motion clip and keep the original keys

In **Keys**, select bone or morph keys and click **Create clip**. A pale blue band marks the interval where the clip takes priority on the affected tracks. Expand a track to edit **Clip** and **Original** separately.

In **Tracks**, move, shorten or disable a clip to reveal the original motion wherever the clip no longer applies. If the transition is abrupt, use **Blend** to set the number of frames for **In** and **Out**, then compare **Linear** and **Smooth**.

## Match expressions to audio

In **Expressions**, choose **Face 10°** or **Full body** and turn on **Front light** to see facial details. Turn it off to check the scene lighting. Choose **Output camera** to check both the framing and the lighting for the final shot.

### Key or reset every morph

Choose a model and select **Expressions → Key all morphs**. M3WE records a key for each morph at the playhead, including morphs with zero weight. This gives you a starting pose for an expression.

Choose **Reset all morphs** to set every weight to zero. Select **Undo morph reset** immediately afterwards to restore the previous expression.

### Add a spoken phrase and animate the mouth

1. Choose **File → Open audio…**, then open **Expressions** at the bottom. In **Dialogue**, select the model that will speak.
2. Use the waveform as a guide and drag across an empty part of the track from the start of the phrase to its end. In **Reading**, enter the pronunciation in hiragana or katakana. Use `、` for a pause and `ー` to extend a sound.
3. Finish composing the Japanese text, then press `Enter`. Once the sounds appear in the phrase, click **Play range** to check the lip sync against the audio.
4. If the whole phrase is early or late, drag its center or change **Start**. Drag its ends or enter **Length** in **Dialogue** to change its duration. If just one sound is out of sync, drag the boundary between sounds.

Edits to phrases appear on the timeline and are saved with the project. To compare with the original expressions, click the eye icon in **Dialogue** to disable a phrase without deleting it.

### Adjust the shape and closing of a single sound

Select a sound, open **Sound** in the **Expression** panel and adjust **Mouth shape** and **Opening**. To close the mouth toward the end of a long `あ`, turn on **Fade after peak** and adjust **Release**. Use **Interpolation** to set separate curves for opening and closing.

- Open **Morph** to find other expressions on the model. Choose the morphs to combine, adjust their individual strengths and click **Apply**.
- Use **Vowels** to assign morphs to `あいうえお`. Set **Scope** to **Current phrase**, **All phrases on model** or **Future phrases**. Choose a vowel, select its morphs and click **Apply**.
- In **Replace**, choose the morph to find, select its replacement and click **Replace**. Check **Include manual overrides** to change sounds you’ve edited individually. Locked sounds keep their settings.
- Click **Morph tracks** to edit overlaps between adjacent sounds for each morph. **Auto blend** overlaps neighboring sounds by up to two frames on each side.

## Set up cameras, lights and physics

### Switch between cameras

1. Choose **Scene → Add camera** and select a camera type. To keep a moving subject centered, choose **Target camera** and set **Target** to a bone on the model.
2. In the camera properties, select the camera to edit. Click **Default** on the camera to use before the first cut.
3. In **Tracks**, move the playhead to the cut and use **Switch camera** to select the next camera. For a gradual transition, select the cut, click **Dissolve** and drag the ends of the crossing lines.
4. Set **Cameras** above the preview to **Follow output** and play the scene. To check framing while posing the model, turn on **View → Output camera display → Camera monitor**.

Open **Camera rig** and turn on **Enable rig** to follow a moving subject, orbit a target or add handheld motion. To make the model look at the camera, select a bone, open **Properties → Gaze tracking**, choose **Output camera** and turn on **Track gaze**. Adjust the strength for the eyes, head and neck separately.

### Adjust lighting and outlines

Choose **Scene → Add light**. A **Directional** light shines from a fixed direction. A **Point** light shines from a position you specify. **Ambient** light brightens the scene as a whole. Select a light in the Scene panel and use its properties to adjust the direction or position and the color.

Select a model and choose **Scene → Outline width and color**. You can also open these controls from the rendering style menu above the preview.

- Choose **Material** to follow the model’s outline settings, **All** to outline every material, or **None** to hide outlines.
- For **Outline width**, use **Model scale** to multiply the original line widths. For the same width at different camera distances, choose **Fixed pixels** and enter the width in output pixels.
- For **Outline color**, choose **Custom** and click the swatch or enter a hex color such as `#28C5D3`. Choose **Material** to restore the original colors.

### Adjust and bake hair and clothing motion

1. In **Physics → Settings and baking**, choose when to run the simulation. If hair or clothing stretches too far, switch the solver from **MMD** to **Reduced stretch**. Start playback at the same frame to compare the results.
2. Set the direction of **Gravity** or **Wind** with the X, Y and Z axes. Check **Excluded models** for models that should be unaffected. Rigid bodies on different models don’t collide with each other.
3. When you’re happy with the motion, review pending changes and specify the start and end frames. Click **Bake range** or, if you selected GPU simulation, **Bake on GPU** to record the simulation for that range.
4. Play the result and save the project. M3WE also uses the baked motion for export. To change it, click **Release**, adjust the settings and bake the range again.

### Select only keys with physics on

Select the model and choose **Physics → Bodies and physics keys**. Open **Batch edit physics keys** and click **Select keys with physics on**. This selects matching keys across the entire scene without changing the physics settings.

## Assemble scenes into a movie

### Switch between a scene and the sequence

The file tabs along the top switch between projects. Use **Scene** and **Sequence** above the preview to switch between editing one scene and arranging cuts within the same project.

1. In **Scene**, click the scene name and add or duplicate a scene. Each scene has its own models, motion, cameras and lights.
2. Switch to **Sequence** and click a scene name in the **Project** panel on the left. Below the list you can check the scene’s model and camera counts, audio status and duration.
3. Drag the scene onto the track. To append it to the end, click the plus sign beside the scene name.
4. Drag the center of a cut to reorder it or drag its ends to trim it. Double-click the cut to open the source scene.
5. The scene timeline shows which frames the sequence uses. Click **Review** to play the cut with the shots before and after it. M3WE returns to the scene when playback ends.

### Arrange cuts using thumbnails

1. In **Sequence**, select **Cut list** to see each cut’s thumbnail and duration in frames (F).
2. Drag a thumbnail and release it at the insertion line. You can also select a cut and use **Earlier** or **Later**.
3. To change a thumbnail, select the cut and enter a frame number from the source scene in **Thumbnail**. If the playhead is inside the cut, you can also choose **Use playhead**. **Reset** restores the first frame of the cut.
4. Double-click a thumbnail to go to the start of that cut in the timeline.

### Use the same scene more than once

Select a cut in the sequence and press `Ctrl+D` on Windows or `⌘D` on Mac to duplicate it. The playhead moves to the start of the duplicate. Both cuts share the same scene, so a pose change in that scene affects every cut that uses it.

- **To change a pose in one cut only**, select the cut in the sequence and click **Make unique**. That cut now refers to its own copy of the scene.
- **To change the scene and keep the timing**, choose **Replace**. The cut keeps its duration, dissolve and effects. If the new scene is too short, M3WE holds the last frame for the remaining time.

## Add text and effects

### Add an MME effect to a scene

1. Open a scene. In the Scene panel, click **+ Add** next to **MME effects**.
2. Choose an `.fx` file from a trusted source, or an `.x` file with a matching `.fx` file in the same folder. The first effect previews automatically. Keep the folder structure so the effect can find its images and other resources.
3. Switch between **Before** and **After**. If you change **Scale** or **Opacity**, click **Preview** to refresh the image. For effects that build up over time, such as flames or trails, open **Sequence preview and export** and preview from the start of the range to the current frame.
4. To layer effects, click **+ Add** under **Effect order** and select another file. Use **Up** and **Down** to change the order.
5. Click **Apply to scene** to use the effect in the editor and in movie exports.

If a trail looks distorted or the frame turns black, check how many earlier frames the effect needs. For example, if it reads positions from four frames earlier, go to frame 30, open **Sequence preview and export**, set **Start** to 26 and click **Preview frames 26–30**.

To apply an effect to a specific model or material, preview it and open **Effect assignments → + Add assignment**.

- To use the selected material FX directly, choose **Main scene (this FX)** as the target. Select the filename under **Model / X**. If the eyes use material 6, for example, enter `6` under **Subsets**. The other materials keep their default shading.
- If the effect's instructions name a separate render target, select that target, then fill in **Model / X** and **Subsets**. Under **Action**, choose **Use FX** and open the supplied material FX. You can also choose **Default material** or **Hide**.

Material numbers start at 0. Leave **Subsets** blank to select all materials on the model, or enter `0,2-4` for materials 0 and 2 through 4. Preview the result again, then click **Apply to scene**.

If an effect expects a different model filename, add the model to the scene, preview the effect and open **Resources and parameters**. Select the **FX reference** and choose the **Scene file** that supplies its morphs or bones. Choose **Match by name** to restore the default. The project saves the mapping for that effect and leaves the original files unchanged.

Once you apply the effects and save the project, M3WE Link uses the same settings in After Effects on this computer. Reload the project in After Effects. To remove the effects, click **Remove from scene** and save.

Saved effects start inactive in the editor when you reopen a project. Open **MME effects**, review the files and click **Apply to scene** to resume. If you switch computers or update the FX or its dependencies, apply the effects again and save.

On Windows and Mac, M3WE automatically uses the same rendering method for previews and video exports. You don't need to change the renderer in older projects or launch MMD or MME. Results may differ from MMD depending on the effect's settings and rendering commands.

### Add titles and subtitles

Text added to a scene appears wherever that scene is used. Open the sequence first if you want a title to span several cuts or a subtitle to appear on just one occurrence of a scene.

1. In **Tracks**, move the playhead to the frame where the text should appear and click **Text**.
2. Enter the text and choose a font in the properties. Drag the text in the preview to position it. Drag the ends of its bar on the track to adjust its duration.
3. Higher tracks appear in front of lower ones. To keep a title’s original color, move the text above the adjustment layer that applies the color correction.

### Compare color adjustments

In **Compositing**, add an **Adjustment layer** and set its target and time range. Under **Effects**, choose **Add → Color correction** to adjust brightness or saturation. Click **Split** and move the divider to compare the original and adjusted image at the same frame.

Pause playback and hover over a preset to preview it. **Clicking a preset replaces the existing adjustment layers.** Text layers stay in place. To keep your current adjustments and add another effect, choose **Add** in the effects list.

Use **Compositing** in a scene to change its color wherever it appears. To change just one cut, select it in the sequence and use **Cut effects**.

### Inspect highlights and shadows

1. Pause on the frame to check. Choose **Compare → Inspect color and clipping…** in the viewer. To compare an export, first choose **View → Output camera**.
2. Move the pointer over the frame to read the original RGB and alpha values. Click to pin the eyedropper. Use the arrow keys to move one pixel or Shift and an arrow key to move ten pixels. Click again to unpin it.
3. Select **Highlights** to mark bright areas in pink or **Shadows** to mark dark areas in cyan. By default all three channels must be at least 250 or at most 5. Choose **255 / 0** to check only pure white and pure black.
4. Choose **Compare PNG…** to open an exported image. Drag the divider to reveal the PNG on the left and the current frame on the right. For images of the same size, the panel shows the number of pixels with different RGBA values and the largest channel difference. Pixels that are fully transparent in both images are ignored. Choose **Show largest difference** to pin the eyedropper on the pixel with the largest difference.

The panel reads 8-bit values before display conversion and previews both images using the same display setting. The histogram and overlays exclude fully transparent pixels and apply only to the current frame. Overlays do not appear in exports or After Effects.

### Blur only the background

In the scene, set the adjustment layer’s **Target** to **Entire image** and add **Blur** or **Depth of field**. Set **Blur area** to **Background only**. For depth-dependent blur, set **Depth map** to **From scene**. A focus value of 0 keeps the camera’s target in focus.

## Export stills, movies and compositing passes

### Copy the current frame or save it as a PNG

In **Expressions**, a capture uses the current framing and **Front light** setting. Switch to **Output camera** first to capture the scene’s camera angle and lighting.

Choose **Export → Copy frame** or press `Shift+F12` to copy an image at the output resolution to the clipboard. Use **Save PNG…** to choose a filename.

For subsequent images, press `F12` or hold `Ctrl` on Windows or `⌘` on Mac and click **Save PNG** above the preview. M3WE saves the image to the last folder without opening a file dialog. If the name already exists, M3WE adds a number. To set a destination before the first save, choose **Export → PNG location and history → Quick save folder…**.

### Check the render range and quality

**Storage** shows the estimated space required, including passes and temporary files, alongside the free space on the destination drive. Compressed sizes depend on the content. If the estimate exceeds the available space, check the destination and frame range.

1. Open **Scene** to render a single scene or **Sequence** to render the assembled cuts. Choose **Export → Render…** or press `Ctrl+M` on Windows or `⌘R` on Mac.
2. Check the **Source**, format, resolution and frame rate. If the movie ends too soon, change **Playback range** to **Entire scene** or **Full sequence**. Check **Audio** to include sound.
3. Use the slider beneath the preview to pick a frame, then click **Full quality**. You can inspect that frame at the output resolution without moving the project playhead or saving a file.
4. If you have pending changes, choose **Review pending changes…**, check the ones to include, and choose **Key selected**. Unchecked edits stay pending in the editor. Choose **Continue without keying** to preview and render only the existing keys.
5. Confirm the destination and name, then click **Start render**. For an image sequence, enter a new folder name.

### Retry an interrupted export

After a cancellation or error, reopen **Render…** in the same project tab. If a different format is shown, choose **Restore previous settings**. **Retry** starts from the first frame of the selected range.

### Make a movie with transparency

Choose **ProRes 4444** and enable **Transparent** to create a MOV file with straight alpha. For an opaque movie, you can also use **ProRes 422 HQ**. Both formats require an even width and height of at least 16 pixels each.

On Mac, M3WE uses the system video encoder. On Windows, select a ProRes format to check which profiles your FFmpeg build supports. If FFmpeg is missing, use **Choose…** to select a trusted local `ffmpeg.exe` with `prores_ks` support. M3WE remembers the choice on this PC. **Recheck** tests both profiles. **Auto** clears your selection and checks `M3WE_FFMPEG` before searching `PATH`.

### Export shadows and depth separately

Open the scene and choose **Mattes and maps** in the render dialog. A matte controls which parts of an image to show or where to apply shadows when compositing.

- Under **Model mattes**, choose **Visible** to exclude areas hidden behind other objects. Choose **Isolated** for the entire model.
- Under **Shadow mattes**, set **Floor and stage** to **Per model** and choose **Cast by** to isolate one model’s shadow. Use **Stage models** to include a PMX or PMD stage. **On models** includes shadows cast by the model’s own hair and clothing. Stronger shadows appear whiter in the matte.
- Under **Compositing maps**, select normals, depth, **Object ID** or **Material ID**. In a grayscale depth map, near objects are white and distant objects are black. Choose **Depth · distance** for an EXR file with numeric depth values.

To reuse the same settings next time, click **Apply pass settings** and save the project after rendering. Click **Back to settings**, check the number of extra passes and start the render.

## Work with After Effects

### Check where the plug-ins are installed

In M3WE, choose **Help → Check After Effects integration** and select the version of After Effects you use. Expand **Files and linked applications** under a plug-in to see its file paths and versions.

- **M3WE Link** renders projects using the installed editor. If you launched another copy, check the path and version of the linked editor.
- **MMD Link** uses its own renderer. If files are missing, reinstall MMD Link with the combined or standalone installer.

M3WE checks Adobe’s shared plug-in folders and the folder for the selected version of After Effects. If there are multiple copies, check which one After Effects loads. Click **Check again** after installation to refresh the list.

### Link an M3WE project

Select **M3WE Link** in the combined installer. Install it once for all supported versions of After Effects. The plug-in uses M3WE on the same computer to render frames. You can close the editor while using the plug-in.

1. In After Effects, choose **File → Import → M3WE Project (.m3we)...** and select a saved project.
2. Set **Import As** to **Footage** to use the selected scene or sequence as one layer. Choose **Composition** to edit the cuts as separate layers.
3. In **Effect Controls** on the footage layer, open **M3WE Link**. Under **Scene Settings → Camera**, choose **M3WE Camera** to use the camera from the project or **Comp Camera** to use the After Effects camera.
4. Edit the source scene in M3WE and save to the same file to refresh the linked footage. For an immediate refresh, click **Linked File → Reload**. The cut order and text in an expanded composition belong to After Effects. Import the project again to rebuild the edit after rearranging cuts in M3WE.

### Work with PMM and VMD files

You can install **MMD Link** with the standalone installer and use it without the M3WE editor. In **File → Import**, choose **MMD Project (.pmm)...** to render from a PMM project. Keep the PMM with its models and textures. Import audio separately.

Choose **File → Import → MMD Motion (.vmd)...** to open a VMD. To animate a model in a PMM, select a single PMM footage layer before importing.

- **Apply motion to the model** starts the motion on the selected model at frame 0 of the PMM. It affects every layer that uses the footage. The original PMM stays unchanged.
- Under **Editable Keyframes**, select bones or morphs to copy their keys to null layers. Ctrl-click on Windows or Command-click on Mac to select multiple items. You can import the keys into a new composition without a PMM.

To save your edits as a VMD, choose **File → Export → MMD Motion (.vmd)...**, select the data to export and enter a new filename.

### Transfer cameras or positions once

Open a scene and choose **Export → Export for After Effects…**. Choose **JSX only** to transfer cameras, lights and null objects that mark model positions. To create a null that tracks a bone, select the bone first and check **Bone null** in the export dialog. **JSX + PNGs** puts the rendered image sequence and any selected mattes or maps in the same folder.

In After Effects, run the exported JSX from **File → Scripts**. For a package with images, run `M3WE.jsx` and keep the folder together if you move it. Later edits to the project don’t change the keys on the imported cameras or nulls.

## Recover a project

### Recover after a crash or return to an earlier save

1. If **Recover unsaved changes** appears at startup, check the project name, save time and frame. If you choose **Later**, you can reopen the list with **File → Save history and recovery…**.
2. Select an autosave or a manual save and click **Open copy**. The recovered copy opens in a separate tab so you can compare it with the original.
3. Check the motion and assets, then use **Save as…** to keep the recovered version under a new name. Autosaves are for recovery. Use **Save** regularly as you work.

### Move a project and its assets to another computer

1. Choose **File → Collect project files…**. This includes models, accessories, textures, audio, backgrounds and tracing references from every scene, even those outside the sequence.
2. Click **Choose folder…** to select the destination. Compare the estimated size with the free space on that drive. To include pending changes, check **Key pending changes in the copy only**. The original project and its assets stay unchanged.
3. Click **Collect**. M3WE creates a folder named after the project and adds a number if that name is taken. Use **Open copy** to check the result. Move the entire folder with the new `.m3we` file inside.

Motion is stored in the project. Each model keeps its relative texture paths. Reconnect any missing textures before collecting files.

### Reconnect assets after a move

If M3WE can’t find assets when it opens a project, choose the common parent folder at their new location. Check the suggested matches, reconnect the assets and save the project again. For missing textures or files with identical names, see [Reconnect moved assets](interchange.en.md).

### Reload textures after editing them

Save the original image in your image editor. In M3WE, choose **Scene → Reload all textures**. If any image fails to load, M3WE keeps the previous textures. Check the file locations and formats before trying again.

**If shadows look different from MMD**, open **View → Preview quality… → Style and shadows** and check **Shared toon textures**. A toon texture sets the shade of a surface based on its angle to the light.

- In **Automatic** mode, M3WE looks for a `Data` folder beside the project or model, or next to MMD’s `UserFile` folder. Click **Rescan** after adding textures.
- To switch to **Manual** when you see “No shared toon textures found”, click **Folder…** and select the MMD `Data` folder containing `toon01.bmp` through `toon10.bmp`. Click **Reload** after editing those files.
- **Off** disables shared toon textures. Choose **Auto-detect** to resume the automatic search.

The model’s own toon textures take priority. Shared textures don’t affect PMX materials with the toon texture set to None. M3WE repeats the automatic search when you open the project. To take the same textures to another computer, collect the project and its assets together.

## Updates and frequently asked questions

### How do I check for a new version?

By default, M3WE checks for updates the first time you launch it at least 24 hours after the last check. A manual check also starts a new 24-hour interval. To check immediately, choose **Help → Check for updates…**. Clear **Check on startup** in this dialog to turn off automatic checks.

If a new version is available, click **Download**. Save all your projects and close other instances of M3WE and any copies of After Effects using it. Then click **Restart and update**. This updates the M3WE editor only. Use the appropriate installer to update the After Effects plug-ins.

### Where are the Motion and Expressions menus?

Switch to **Scene** above the preview. **Sequence** shows commands for editing cuts. If a bone is missing from the key list, change the **Keyed** filter to **All**, then check the model’s display group and the search field.

### Why does the movie use a different camera angle?

Switch to **Output camera**. If you have several cameras, choose **Follow output**. To use the framing in Work view, select the camera and click **Key view** while in Work view. A tracing reference or a model hidden only in Work view won’t affect the export.

### How can I make preview playback smoother?

Check the shadow and outline settings in **View → Preview quality…**. Under **Playback → Preview**, choose **Monitor sync** to match the display’s refresh rate or choose a fixed rate to cap preview playback. Set the frame rate for your exported movie separately in **Render…**.
