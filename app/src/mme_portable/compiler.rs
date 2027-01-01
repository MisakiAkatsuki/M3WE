use super::*;
use std::process::Command;
pub struct Slang {
    pub(super) cancel: Cancellation,
    exe: PathBuf,
    dir: tempfile::TempDir,
    expected: Option<std::sync::Arc<output::Manifest>>,
    sources: std::sync::Mutex<output::Manifest>,
}

pub(super) fn text(data: &[u8]) -> Result<String> {
    if let Ok(s) = std::str::from_utf8(data) {
        Ok(s.trim_start_matches('\u{feff}').to_owned())
    } else {
        let (decoded, _, errors) = encoding_rs::SHIFT_JIS.decode(data);
        ensure!(!errors, "FX の文字コードを確認してください");
        Ok(decoded.into_owned())
    }
}

// Each stack entry owns its source so nested includes never consume the
// process call stack. Only a back-edge in the active include chain is a cycle.
fn expand(file: &Path, root: &Path, cancel: &Cancellation) -> Result<String> {
    let mut active = std::collections::HashSet::new();
    let mut stack = Vec::new();
    let mut pending = Some(file.to_owned());
    let mut out = String::new();
    loop {
        if let Some(file) = pending.take() {
            cancel.check()?;
            let path = local(&file)?;
            ensure!(
                path.starts_with(root) && path.is_file(),
                "FX の参照範囲を確認してください"
            );
            ensure!(
                active.insert(path.clone()),
                "FX の include が循環しています {}",
                path.display()
            );
            let src = text(&fs::read(&path)?)?;
            stack.push((path, src, 0));
        }
        let Some((path, src, cursor)) = stack.last_mut() else {
            break;
        };
        let rest = &src[*cursor..];
        if rest.is_empty() {
            active.remove(path);
            stack.pop();
            continue;
        }
        let line = rest.split_inclusive('\n').next().unwrap();
        *cursor += line.len();
        let line = line.trim_end_matches(['\r', '\n']);
        let directive = line
            .trim_start()
            .strip_prefix('#')
            .map(str::trim_start)
            .unwrap_or("");
        if let Some(rest) = directive.strip_prefix("include") {
            let name = rest
                .trim_start()
                .strip_prefix('"')
                .and_then(|s| s.split_once('"'))
                .context("include は相対パスの引用符付き指定に対応しています")?
                .0
                .replace('\\', "/");
            ensure!(
                Path::new(&name).is_relative() && !name.contains(':') && !name.starts_with('/'),
                "FX の参照範囲を確認してください"
            );
            pending = Some(path.with_file_name(name));
        } else {
            ensure!(
                !line.contains("include_next")
                    && !line.contains("__include")
                    && !line.contains("__has_include")
                    && !line.contains("#import")
                    && !line.contains("__file_decl"),
                "未対応の参照指定です"
            );
            out.try_reserve(line.len() + 1)
                .context("FX の展開用メモリを確保できません")?;
            out += line;
            out.push('\n');
        }
    }
    Ok(out)
}

impl Slang {
    pub fn new(expected: Option<std::sync::Arc<output::Manifest>>) -> Result<Self> {
        let exe = if let Some(path) = std::env::var_os("M3WE_SLANGC") {
            let path = PathBuf::from(path);
            ensure!(
                path.is_absolute() && path.is_file(),
                "M3WE_SLANGC に slangc の絶対パスを指定してください / Set M3WE_SLANGC to the absolute path of slangc."
            );
            path
        } else {
            let path = std::env::current_exe()?.with_file_name(if cfg!(windows) {
                "slangc.exe"
            } else {
                "slangc"
            });
            ensure!(
                path.is_file(),
                "同梱の Slang が見つかりません。M3WE を再インストールしてください。 / Bundled Slang is missing. Reinstall M3WE."
            );
            path
        };
        Ok(Self {
            cancel: Default::default(),
            exe: local(&exe)?,
            dir: tempfile::tempdir()?,
            expected,
            sources: Default::default(),
        })
    }
    pub(super) fn identify(&self, file: &Path, bytes: &[u8]) -> Result<()> {
        self.sources
            .lock()
            .map_err(|_| anyhow::anyhow!("FX permissions"))?
            .record(file, bytes, self.expected.as_deref())
    }
    pub(super) fn manifest(&self) -> Result<std::sync::Arc<output::Manifest>> {
        Ok(std::sync::Arc::new(
            self.sources
                .lock()
                .map_err(|_| anyhow::anyhow!("FX permissions"))?
                .clone(),
        ))
    }
    fn compile(&self, file: &str, code: &str, args: &[&str]) -> Result<String> {
        self.cancel.check()?;
        fs::write(self.dir.path().join(file), code)?;
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)]
        {
            // FX compilation must not steal focus or create a console per pass.
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let result = cmd
            .current_dir(self.dir.path())
            .args(["-lang", "hlsl", file])
            .args(args)
            .output()?;
        self.cancel.check()?;
        if !result.status.success() {
            let log = String::from_utf8_lossy(&result.stderr);
            let start = log.find("error[").unwrap_or(0);
            bail!(
                "Slang {} {}",
                result.status,
                log[start..]
                    .lines()
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
        Ok(String::from_utf8(result.stdout)?)
    }
    pub fn preprocess(&self, file: &Path, root: &Path) -> Result<String> {
        let text = expand(file, root, &self.cancel)?;
        self.identify(file, text.as_bytes())?;
        self.compile("effect.hlsl", &text, &["-DMME_MIPMAP=1", "-E"])
    }
    pub fn shader(&self, i: usize, fx: &effect::Effect, p: &effect::Pass) -> Result<String> {
        p.validation("shader", self.module(i, fx, p))
    }
    fn module(&self, i: usize, fx: &effect::Effect, p: &effect::Pass) -> Result<String> {
        // An explicit output path links both entry points into one module.
        // stdout concatenates two independent modules with duplicate globals.
        let output = format!("pass{i}.wgsl");
        self.compile(
            &format!("pass{i}.hlsl"),
            &(super::channels::prelude(fx) + &p.source),
            &[
                "-target", "wgsl", "-entry", &p.vs, "-stage", "vertex", "-entry", &p.ps, "-stage",
                "fragment", "-O2", "-o", &output,
            ],
        )
        .with_context(|| format!("パス {}", p.name))?;
        let wgsl = fs::read_to_string(self.dir.path().join(&output))?;
        Ok(wgsl)
    }
}
