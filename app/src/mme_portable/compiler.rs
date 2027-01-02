use super::*;
use std::process::Command;
#[path = "arithmetic.rs"]
mod arithmetic;
// A rejected technique restarts selection. Keep compiler results within
// this one load, keyed on the actual source and entry points. File reads,
// root validation and the trust manifest are still evaluated on every try.
#[derive(Default, Clone)]
pub(super) struct Modules(Arc<std::sync::Mutex<HashMap<ModuleKey, Arc<Compiled>>>>);
#[derive(Eq, PartialEq, Hash)]
struct ModuleKey {
    vs: String,
    ps: String,
    source: String,
}
#[derive(Default)]
struct Compiled(std::sync::Mutex<Option<Result<String, String>>>);

impl Modules {
    fn resolve(
        &self,
        key: ModuleKey,
        build: impl FnOnce(&str) -> Result<String>,
    ) -> Result<String> {
        let source = &key.source;
        let entry = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("FX module cache"))?
            .entry(ModuleKey {
                vs: key.vs,
                ps: key.ps,
                source: source.clone(),
            })
            .or_default()
            .clone();
        let mut cached = entry.0.lock().map_err(|_| anyhow::anyhow!("FX module"))?;
        if let Some(result) = &*cached {
            return result.clone().map_err(anyhow::Error::msg);
        }
        let result = build(source);
        if !matches!(&result, Err(e) if e.is::<std::io::Error>()) {
            *cached = Some(result.as_ref().cloned().map_err(|e| format!("{e:#}")));
        }
        result
    }
}

pub struct Slang {
    pub(super) modules: Modules,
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
fn expand(file: &Path, root: &Path, cancel: &Cancellation) -> Result<(String, Option<Vec<u8>>)> {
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
            let data = fs::read(&path)?;
            if data.starts_with(&[0x01, 0x09, 0xff, 0xfe]) {
                ensure!(stack.is_empty(), "コンパイル済み FX は include できません");
                let source = super::binary::decode(&data)
                    .with_context(|| format!("コンパイル済み FX {}", path.display()))?;
                return Ok((source, Some(data)));
            }
            let src = text(&data)?;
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
            // MME resolves nested #includes relative to the entry FX, even
            // when another file with that name exists next to the include.
            // Both candidates go through the same canonical root check.
            let primary = file.with_file_name(&name);
            pending = Some(if primary.try_exists()? {
                primary
            } else {
                path.with_file_name(&name)
            });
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
    Ok((out, None))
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
            modules: Default::default(),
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
        let (text, binary) = expand(file, root, &self.cancel)?;
        // Identify the original object, not the generated HLSL. Unused
        // sections are also covered by the saved trust decision.
        self.identify(file, binary.as_deref().unwrap_or_else(|| text.as_bytes()))?;
        self.modules.resolve(
            ModuleKey {
                vs: String::new(),
                ps: String::new(),
                source: text,
            },
            |source| self.compile("effect.hlsl", source, &["-DMME_MIPMAP=1", "-E"]),
        )
    }
    pub fn shader(&self, i: usize, fx: &effect::Effect, p: &effect::Pass) -> Result<String> {
        p.validation("shader", self.module(i, fx, p))
            .with_context(|| format!("Pass {}", p.name))
    }
    fn module(&self, i: usize, fx: &effect::Effect, p: &effect::Pass) -> Result<String> {
        self.cancel.check()?;
        let key = ModuleKey {
            vs: p.vs.clone(),
            ps: p.ps.clone(),
            source: super::channels::prelude(fx) + &p.source,
        };
        self.modules
            .resolve(key, |source| self.compile_module(i, p, source))
    }
    fn compile_module(&self, i: usize, p: &effect::Pass, source: &str) -> Result<String> {
        // An explicit output path links both entry points into one module.
        // stdout concatenates two independent modules with duplicate globals.
        let output = format!("pass{i}.wgsl");
        self.compile(
            &format!("pass{i}.hlsl"),
            source,
            &[
                "-target", "wgsl", "-entry", &p.vs, "-stage", "vertex", "-entry", &p.ps, "-stage",
                "fragment", "-O2", "-o", &output,
            ],
        )?;
        let mut wgsl = fs::read_to_string(self.dir.path().join(&output))?;
        // Slang can lower a unary matrix minus to a one-argument matrix
        // constructor minus the operand. WGSL spells an all-zero matrix
        // with an empty argument list. Leave nonzero constructors alone.
        if wgsl.contains("<f32>(0)") {
            for cols in 2..=4 {
                for rows in 2..=4 {
                    let ty = format!("mat{cols}x{rows}<f32>");
                    wgsl = wgsl.replace(&format!("{ty}(0)"), &format!("{ty}()"));
                }
            }
        }
        arithmetic::lower(wgsl)
    }
}
