# Using M3WE on Windows

[日本語](windows.md) · [After Effects plug-ins](../plugins/after-effects/README.md) · [Release notes](../CHANGELOG.md)

## Install the editor

Use Windows 11 x64 with a graphics adapter and driver that support Vulkan or DirectX 12. A display of at least 1920 × 1080 is recommended. Setup needs an internet connection if it has to install the WebView2 Runtime.

1. Get the Windows x64 installer. To add After Effects plug-ins during setup, use the combined installer.
2. Run the installer under the Windows account you use for editing.
3. Open M3WE from the Start menu. Use **View** to change the language or theme. Both follow your system settings by default.

## Preview projects in File Explorer

Use large icons or press Alt+P to open the preview pane. Explorer reads the image embedded in each `.m3we` file without loading external models or audio. Projects saved without an embedded image have no preview.

## Make a first cut

| Task | How to do it |
|---|---|
| Open a project | Press Ctrl+O and choose a PMM or `.m3we` file. To start a project, open a PMD or PMX model or start with an empty scene. |
| Add motion | In a scene, select your model and press Ctrl+I to open a VMD file. Check which model will receive the motion. |
| Adjust timing | Move keys in **Keys** and adjust easing in **Graph**. Click the ruler to move the playhead. Press Space to play or stop. |
| Animate speech | In **Expressions**, drag a range on the dialogue track and type the reading in Japanese kana. Finish any input method conversion, then press Enter. Drag the dividers to adjust syllable timing. |
| Assemble shots | Set the camera and action in each scene. Arrange and trim the scenes in the sequence. Keep the sequence open to render the full edit. |
| Save a project | Press Ctrl+Shift+S to save a new `.m3we` file. Keep the models, textures, audio and other referenced assets with it. |
| Render | Press Ctrl+M and check the source, frame range, dimensions and destination. For one frame, use the viewer’s image copy or PNG save button. |

To see project thumbnails in File Explorer, open **Edit → Preferences…** (`Ctrl+,`) and select **Files & Saving**. Choose **Current frame**, **Cover frame**, or **Scene grid**, then save the project. To remove its image, turn off **Save a thumbnail in the project file** and save again.

Check the terms for each asset you use. Press F1 for basic controls, F2 for keyboard shortcuts or Ctrl+P to find a command.

## Work with After Effects

Close After Effects and Premiere Pro, then select the plug-ins you need. With administrator approval, the installer adds each plug-in to `C:\Program Files\Adobe\Common\Plug-ins\7.0\MediaCore`. Install it once for all supported versions of After Effects on this PC.

If you previously installed a Link plug-in for a single version of After Effects, uninstall that copy in **Settings → Apps → Installed apps** first. Move any manually installed copies outside the Plug-ins folder.

- [M3WE Link](../plugins/after-effects/m3we-link/README.md) uses the editor installed under the same Windows account. In **File → Import → M3WE Project (.m3we)...**, choose **Composition** to edit individual cuts or **Footage** to use one layer.
- [MMD Link](../plugins/after-effects/mmd-link/README.md) runs independently. In **File → Import**, choose **MMD Project** for PMM files or **MMD Motion** to bring in VMD keys. You can edit camera and light keys and export them to VMD.

## Update or uninstall

Open **Help → Check for updates…** to see the installed version. **20261225 (build 2)** means the second build numbered on December 25, 2026, Japan time. Windows may show it as `26.1225.2`.

- M3WE checks for updates when it starts if at least 24 hours have passed since the last check. Clear **Check on startup** to turn them off. **Later** dismisses a notice. **Skip this version** stops automatic notifications for that build.
- Select **Download**. After M3WE verifies the update signature, save every project and close other copies of M3WE and any linked After Effects sessions. Choose **Restart and update**.
- Update each plug-in with its own installer. To uninstall, select the editor or the appropriate plug-in in **Settings → Apps → Installed apps**. Keep separate copies of your projects and source assets.

## Troubleshooting

**Assets are missing after a move.** Restore the original folder structure or reconnect the files and save a new copy. If an older project refers to a built-in model, choose a replacement PMD or PMX. Different bone or morph names may affect the animation.

**Hair moves differently in the render.** Starting a simulation mid-shot can change the result. Bake the motion and save the project before rendering. Contact between hair and clothing, as well as shadows, can vary across solvers, GPUs and applications.

**The update did not install.** Updates require a published release. After cancelling a download, select **Download** to retry. If verification fails, keep using your current build and discard the unverified file. If the app no longer starts, reinstall the same or a newer build from the M3WE download page.

When [reporting a problem](https://github.com/MisakiAkatsuki/M3WE/issues/new/choose), include the build, Windows version, GPU and steps to reproduce it. Remove personal details, local paths and any assets you do not have permission to share.
