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

fn automatic() -> Result<PathBuf> {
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

fn profile_path() -> Result<PathBuf> {
    Ok(crate::locations::profile()?.join("ffmpeg.json"))
}

// A project must never be able to nominate an executable. Only the local
// application preference and explicit environment paths are consulted.
fn configured() -> Result<Option<PathBuf>> {
    match fs::read(profile_path()?) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn allowed_choice(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("ffmpeg"))
        && local_exe(path)
        && path
            .canonicalize()
            .is_ok_and(|resolved| local_exe(&resolved))
}

pub(crate) fn choose(path: Option<&Path>) -> Result<()> {
    let dest = profile_path()?;
    if let Some(path) = path {
        ensure!(
            allowed_choice(path),
            "ローカルの ffmpeg.exe を選択してください。"
        );
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, serde_json::to_vec(path)?)?;
    } else if dest.try_exists()? {
        fs::remove_file(dest)?;
    }
    Ok(())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Support {
    pub source: &'static str,
    path: Option<PathBuf>,
    prores4444: bool,
    prores422hq: bool,
    state: &'static str,
}

#[derive(PartialEq)]
struct Stamp(PathBuf, u64, std::time::SystemTime);
static LAST: std::sync::Mutex<Option<(Stamp, Support)>> = std::sync::Mutex::new(None);

fn probe(path: &Path, fmt: Format) -> std::io::Result<bool> {
    use std::time::{Duration, Instant};
    // Test the same BGRA input, conversion, profile, alpha and MOV muxer
    // as the writer. A pipe discards the single frame without touching disk.
    let mut child = video_command(path, fmt, 16, 16, 30)
        .args(["-movflags", "frag_keyframe+empty_moov", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    let output = child.stdout.take().unwrap();
    let (send, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let valid = output.take(65536).read_to_end(&mut bytes).is_ok()
            && bytes.get(4..8) == Some(b"ftyp")
            && bytes.windows(4).any(|v| v == b"mdat")
            && bytes.windows(4).any(|v| {
                v == if fmt == Format::Prores4444 {
                    b"ap4h"
                } else {
                    b"apch"
                }
            });
        let _ = send.send(valid);
    });
    let sent = child.stdin.take().unwrap().write_all(&[128; 16 * 16 * 4]);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(sent.is_ok()
                    && status.success()
                    && read.recv_timeout(Duration::from_secs(1)).unwrap_or(false));
            }
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                result?;
                return Err(std::io::ErrorKind::TimedOut.into());
            }
        }
    }
}

pub(crate) fn inspect(force: bool) -> Support {
    let mut info = Support {
        source: "path",
        path: None,
        prores4444: false,
        prores422hq: false,
        state: "missing",
    };
    let configured = match configured() {
        Ok(Some(path)) => {
            info.source = "manual";
            Some(path)
        }
        Err(_) => {
            info.source = "manual";
            info.state = "invalid";
            return info;
        }
        Ok(None) => {
            if env::var_os("M3WE_FFMPEG").is_some() {
                info.source = "env"
            }
            automatic().ok()
        }
    };
    info.path = configured;
    let Some(path) = &info.path else { return info };
    if !local_exe(path) || info.source == "manual" && !allowed_choice(path) {
        return info;
    }
    let Ok(metadata) = path.metadata() else {
        return info;
    };
    let stamp = Stamp(
        path.clone(),
        metadata.len(),
        metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
    );
    let mut last = LAST.lock().unwrap_or_else(|poison| poison.into_inner());
    if !force
        && let Some((prev, result)) = &*last
        && prev == &stamp
    {
        info.prores4444 = result.prores4444;
        info.prores422hq = result.prores422hq;
        info.state = result.state;
        return info;
    }
    match probe(path, Format::Prores4444)
        .and_then(|a| probe(path, Format::Prores422Hq).map(|b| (a, b)))
    {
        Ok((a, b)) => {
            info.prores4444 = a;
            info.prores422hq = b;
            info.state = if a || b { "ready" } else { "unsupported" };
            *last = Some((stamp, info.clone()));
        }
        Err(e) => {
            info.state = if e.kind() == std::io::ErrorKind::TimedOut {
                "timeout"
            } else {
                "failed"
            }
        }
    }
    info
}

pub(super) fn encoder(format: Format) -> Result<PathBuf> {
    let info = inspect(false);
    let path=info.path.context("Windows での ProRes 出力には FFmpeg が必要です。レンダリング画面で ffmpeg.exe を選択してください。")?;
    ensure!(
        if format == Format::Prores4444 {
            info.prores4444
        } else {
            info.prores422hq
        },
        "選択した形式で書き出せません。FFmpeg の場所と prores_ks への対応を確認してください。"
    );
    Ok(path)
}

fn video_command(exe: &Path, format: Format, width: u32, height: u32, fps: u32) -> Command {
    let (profile, pix_fmt, alpha_bits) = match format {
        Format::Prores4444 => ("4444", "yuva444p10le", "16"),
        Format::Prores422Hq => ("hq", "yuv422p10le", "0"),
        _ => unreachable!("ProRes encoder"),
    };
    let mut cmd = command(exe);
    cmd.args([
        "-f",
        "rawvideo",
        "-pixel_format",
        "bgra",
        "-video_size",
        &format!("{}x{}", width, height),
        "-framerate",
        &fps.to_string(),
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
    ]);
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
        let exe = encoder(job.format)?;
        ensure!(job.format.prores(), "ProRes の形式を選択してください");
        ensure!(
            job.width.is_multiple_of(2),
            "ProRes の幅は偶数にしてください"
        );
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
        let mut process = video_command(&exe, job.format, job.width, job.height, job.fps)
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
