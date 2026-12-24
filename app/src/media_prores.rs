//! Optional Windows ProRes writer. Only raw frames and PCM leave this process.
//! The project, asset paths and rendering instructions stay in M3WE.
use super::{Format, Job, Pending, media_audio::Pcm};
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Component, Path, PathBuf, Prefix},
    process::{Child, Command, Stdio},
    thread::JoinHandle,
};

fn local_exe(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && path.is_file()
}

fn encoder() -> Result<PathBuf> {
    // Never search the project directory, implicit current directory or a
    // relative entry in PATH. Use a configured binary without a shell.
    if let Some(value) = env::var_os("M3WE_FFMPEG") {
        let explicit = PathBuf::from(value);
        ensure!(
            local_exe(&explicit),
            "M3WE_FFMPEG に FFmpeg の実行ファイルの絶対パスを指定してください"
        );
        return Ok(explicit);
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|dir|dir.join("ffmpeg.exe"))
        .find(|file|local_exe(file))
        .context("Windows での ProRes 出力には FFmpeg が必要です。ffmpeg.exe を PATH に追加するか、M3WE_FFMPEG に絶対パスを指定してください")
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000) // CREATE_NO_WINDOW
        .current_dir(exe.parent().expect("absolute encoder path"))
        .env_remove("FFREPORT")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-n",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd
}

struct Temp {
    path: PathBuf,
    file: Option<File>,
}
impl Drop for Temp {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}
struct Audio {
    raw: Temp,
    format: &'static str,
    rate: u32,
    channels: u32,
    remaining: u64,
}

pub(super) struct ProRes {
    process: Option<Child>,
    log: Option<JoinHandle<String>>,
    exe: PathBuf,
    raw_video: Option<Temp>,
    audio: Option<Audio>,
    pending: Option<Pending>,
    bytes: usize,
    next: u32,
    count: u32,
}
impl ProRes {
    pub(super) fn new(path: &Path, job: &Job, pcm: Option<&Pcm>) -> Result<Self> {
        let exe = encoder()?;
        let (profile, pix_fmt, alpha_bits) = match job.format {
            Format::Prores4444 => ("4444", "yuva444p10le", "16"),
            Format::Prores422Hq => {
                ensure!(
                    job.width.is_multiple_of(2),
                    "ProRes 422 HQ の幅は偶数にしてください"
                );
                ("hq", "yuv422p10le", "0")
            }
            _ => bail!("ProRes の形式を選択してください"),
        };
        ensure!(
            job.fps > 0 && job.width > 0 && job.height > 0 && job.count() > 0,
            "フレームレートと出力サイズを確認してください"
        );
        let bytes = (job.width as usize)
            .checked_mul(job.height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("出力サイズが大きすぎます")?;
        let pending = Pending::new(path, "mov")?;
        let audio = if let Some(pcm) = pcm {
            let raw_path = pending.path.with_file_name("audio.pcm");
            let format = match pcm.bits {
                8 => "u8",
                16 => "s16le",
                _ => bail!("対応していない音声ビット深度です"),
            };
            Some(Audio {
                raw: Temp {
                    file: Some(File::create_new(&raw_path)?),
                    path: raw_path,
                },
                format,
                rate: pcm.rate,
                channels: pcm.channels,
                remaining: u64::from(pcm.samples(0, job.count())) * u64::from(pcm.align()),
            })
        } else {
            None
        };
        // One video encode. With sound, remux the encoded packets at the end
        // so no second live pipe can block rendering or cancellation.
        let raw_video = audio.as_ref().map(|_| Temp {
            path: pending.path.with_file_name("video.mov"),
            file: None,
        });
        let dest = raw_video.as_ref().map_or(&pending.path, |v| &v.path);
        let mut process = command(&exe)
            .args([
                "-f",
                "rawvideo",
                "-pixel_format",
                "bgra",
                "-video_size",
                &format!("{}x{}", job.width, job.height),
                "-framerate",
                &job.fps.to_string(),
                "-i",
                "pipe:0",
                "-map",
                "0:v:0",
                "-an",
                "-vf",
                "scale=out_color_matrix=bt709:out_range=tv",
                "-c:v",
                "prores_ks",
                "-profile:v",
                profile,
                "-pix_fmt",
                pix_fmt,
                "-alpha_bits",
                alpha_bits,
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-colorspace",
                "bt709",
                "-map_metadata",
                "-1",
                "-f",
                "mov",
            ])
            .arg(dest)
            .stdin(Stdio::piped())
            .spawn()
            .context("FFmpeg を起動できません")?;
        let mut stderr = process
            .stderr
            .take()
            .context("FFmpeg の出力を受け取れません")?;
        let mut writer = Self {
            process: Some(process),
            log: None,
            exe,
            raw_video,
            audio,
            pending: Some(pending),
            bytes,
            next: 0,
            count: job.count(),
        };
        writer.log = Some(
            std::thread::Builder::new()
                .name("ProRes".into())
                .spawn(move || {
                    let mut bytes = Vec::new();
                    let _ = Read::by_ref(&mut stderr).take(4096).read_to_end(&mut bytes);
                    let _ = std::io::copy(&mut stderr, &mut std::io::sink());
                    String::from_utf8_lossy(&bytes).trim().to_owned()
                })?,
        );
        Ok(writer)
    }
    pub(super) fn push(&mut self, frame: u32, pixels: &[u8], sound: Option<&[u8]>) -> Result<()> {
        ensure!(
            self.next == frame && frame < self.count && pixels.len() == self.bytes,
            "映像のフレーム番号かサイズが一致しません"
        );
        match (&mut self.audio, sound) {
            (Some(a), Some(data)) => {
                a.remaining = a
                    .remaining
                    .checked_sub(data.len() as u64)
                    .context("音声が映像の長さを超えています")?;
                a.raw
                    .file
                    .as_mut()
                    .context("音声の保存先がありません")?
                    .write_all(data)?;
            }
            (None, None) => {}
            _ => bail!("音声の有無が出力設定と一致しません"),
        }
        let input = self
            .process
            .as_mut()
            .and_then(|p| p.stdin.as_mut())
            .context("FFmpeg の入力が閉じています")?;
        if let Err(e) = input.write_all(pixels) {
            self.wait()?;
            return Err(e.into());
        }
        self.next += 1;
        Ok(())
    }
    fn wait(&mut self) -> Result<()> {
        let p = self.process.as_mut().context("FFmpeg は終了しました")?;
        drop(p.stdin.take());
        let status = p.wait()?;
        self.process.take();
        let message = self
            .log
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default();
        ensure!(
            status.success(),
            "ProRes のエンコードに失敗しました。FFmpeg の prores_ks が必要です。 {message}"
        );
        Ok(())
    }
    pub(super) fn finish(mut self) -> Result<()> {
        ensure!(self.next == self.count, "出力するフレームが不足しています");
        self.wait()?;
        let pending = self.pending.as_ref().context("映像の保存先がありません")?;
        if let (Some(audio), Some(video)) = (&mut self.audio, &self.raw_video) {
            ensure!(audio.remaining == 0, "音声データが不足しています");
            drop(audio.raw.file.take());
            let result = command(&self.exe)
                .args(["-f", "mov", "-i"])
                .arg(&video.path)
                .args([
                    "-f",
                    audio.format,
                    "-ar",
                    &audio.rate.to_string(),
                    "-ac",
                    &audio.channels.to_string(),
                    "-i",
                ])
                .arg(&audio.raw.path)
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a:0",
                    "-c:v",
                    "copy",
                    "-c:a",
                    "pcm_s16le",
                    "-map_metadata",
                    "-1",
                    "-f",
                    "mov",
                ])
                .arg(&pending.path)
                .output()?;
            ensure!(
                result.status.success(),
                "ProRes に音声を追加できません。 {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        self.raw_video.take();
        self.audio.take();
        ensure!(pending.path.metadata()?.len() > 0, "空の映像ファイルです");
        self.pending
            .take()
            .context("映像の保存先がありません")?
            .publish()
    }
}
impl Drop for ProRes {
    fn drop(&mut self) {
        if let Some(mut p) = self.process.take() {
            let _ = p.kill();
            drop(p.stdin.take());
            let _ = p.wait();
        }
        if let Some(log) = self.log.take() {
            let _ = log.join();
        }
        // The media temporaries must go before Pending releases their folder.
        self.audio.take();
        self.raw_video.take();
    }
}
