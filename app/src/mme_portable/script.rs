//! Lower MME technique and pass annotations to an ordered list. A pass
//! inherits the technique's target bindings and can change them for the
//! draws that follow, including draws in a later pass.
use super::*;

/// Script commands sample the same per-frame data as the shader. Capture
/// a binding at parse time and resolve it in the current object context.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorValue {
    Literal([f32; 4]),
    Row(usize),
    LightPosition,
    Specular,
}
impl Default for ColorValue {
    fn default() -> Self {
        Self::Literal([0.; 4])
    }
}
impl ColorValue {
    pub fn binding(value: &str) -> Option<Self> {
        match value {
            "float4(-mmeData[3].xyz,0)" => Some(Self::LightPosition),
            "float4(mmeData[23].xyz, 1.)" => Some(Self::Specular),
            _ => {
                let r = value
                    .strip_prefix("mmeData[")?
                    .strip_suffix(']')?
                    .parse()
                    .ok()?;
                Some(Self::Row(r))
            }
        }
    }
    pub fn value(self, frame: &FrameData) -> [f32; 4] {
        match self {
            Self::Literal(v) => v,
            Self::Row(row) => frame[row],
            Self::LightPosition => [-frame[3][0], -frame[3][1], -frame[3][2], 0.],
            Self::Specular => [frame[23][0], frame[23][1], frame[23][2], 1.],
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DepthValue {
    Literal(f32),
    Dynamic(iteration::Scalar),
}
impl Default for DepthValue {
    fn default() -> Self {
        Self::Literal(1.)
    }
}
impl DepthValue {
    pub fn value(self, frame: &FrameData) -> f32 {
        match self {
            Self::Literal(v) => v,
            Self::Dynamic(s) => s.value(frame),
        }
        .clamp(0., 1.)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Color(Vec<String>, ColorValue),
    Depth(String, DepthValue),
    External,
    Draw(usize),
    Repeat(iteration::Repeat),
}

#[derive(Default)]
pub(super) struct Globals {
    pub order: String,
    pub class: String,
    pub technique: String,
    pub counts: HashMap<String, iteration::Repeat>,
    pub animated: HashMap<String, iteration::Scalar>,
    pub colors: HashMap<String, ColorValue>,
    pub scalars: HashMap<String, f32>,
}

// Compiling a pass validates one technique. An invalid script directive,
// on the other hand, must still be reported when no script can run.
#[derive(Debug)]
struct InvalidPass;
impl std::fmt::Display for InvalidPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("描画パスを初期化できません")
    }
}

impl Globals {
    pub fn repeat(&self, arg: &str) -> Result<iteration::Repeat> {
        let compact;
        let arg = if arg.contains('[') {
            compact = arg.split_whitespace().collect::<String>();
            compact.as_str()
        } else {
            arg
        };
        arg.parse::<usize>()
            .ok()
            .map(iteration::Repeat::Bound)
            .or_else(|| self.counts.get(arg).copied())
            .or_else(|| {
                self.animated
                    .get(arg)
                    .copied()
                    .map(iteration::Repeat::Start)
            })
            .with_context(|| format!("LoopByCount {arg} の値を取得できません"))
    }
    pub fn standards(&mut self, t: Tokens) -> Result<()> {
        let output = value(t, "ScriptOutput");
        ensure!(
            output.is_empty() || output.eq_ignore_ascii_case("color"),
            "ScriptOutput は color を指定してください"
        );
        self.order = value(t, "ScriptOrder").to_ascii_lowercase();
        self.class = value(t, "ScriptClass").to_ascii_lowercase();
        if self.order.is_empty() {
            self.order = "standard".into();
        }
        if self.class.is_empty() {
            self.class = "object".into();
        }
        ensure!(
            matches!(
                self.order.as_str(),
                "" | "standard" | "preprocess" | "postprocess"
            ),
            "ScriptOrder の指定を確認してください {}",
            self.order
        );
        ensure!(
            matches!(
                self.class.as_str(),
                "" | "object" | "scene" | "sceneorobject"
            ),
            "ScriptClass の指定を確認してください {}",
            self.class
        );
        let s = value(t, "Script");
        for c in s.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            let (key, rhs) = c
                .split_once('=')
                .context("STANDARDSGLOBAL の Script が不正です")?;
            ensure!(
                key.trim().eq_ignore_ascii_case("Technique"),
                "未対応の STANDARDSGLOBAL 命令 {key}"
            );
            self.technique = rhs.rsplit_once('?').map_or(rhs, |(_, v)| v).to_string();
        }
        Ok(())
    }
    fn choose<'a>(&self, all: Vec<Tokens<'a>>) -> Result<Vec<Tokens<'a>>> {
        if self.technique.is_empty() {
            return Ok(all);
        }
        let mut selected = vec![];
        for name in self.technique.split(':').map(str::trim) {
            if let Some(&t) = all.iter().find(|t| t.get(1) == Some(&name)) {
                if !selected.contains(&t) {
                    selected.push(t)
                }
            }
        }
        ensure!(
            !selected.is_empty(),
            "指定されたテクニックがありません {}",
            self.technique
        );
        Ok(selected)
    }
}

#[derive(Default)]
struct Bindings {
    outputs: [String; 4],
    sets_primary: bool,
    depth: String,
    color: ColorValue,
    z: DepthValue,
}

impl Bindings {
    fn colors(&self) -> Result<Vec<String>> {
        let last = self
            .outputs
            .iter()
            .rposition(|v| !v.is_empty())
            .unwrap_or(0);
        let names = &self.outputs[..=last];
        ensure!(
            last == 0 || self.sets_primary,
            "複数の出力先には RenderColorTarget0 が必要です"
        );
        for (i, name) in names.iter().enumerate().skip(1) {
            ensure!(!name.is_empty(), "複数の出力先は0から順に指定してください");
            ensure!(
                !names[..i].contains(name),
                "同一画像への二重出力です {name}"
            );
        }
        Ok(names.to_vec())
    }

    fn set(&mut self, fx: &mut Effect, g: &Globals, key: &str, value: &str) -> Result<()> {
        match key {
            "rendercolortarget" | "rendercolortarget0" | "rendercolortarget1"
            | "rendercolortarget2" | "rendercolortarget3" => {
                ensure!(
                    value.is_empty() || fx.textures.contains_key(value),
                    "カラー出力先が未定義です {value}"
                );
                let slot = key
                    .as_bytes()
                    .last()
                    .filter(|n| n.is_ascii_digit())
                    .map_or(0, |n| usize::from(*n - b'0'));
                self.sets_primary |= slot == 0;
                self.outputs[slot] = value.to_owned();
            }
            "renderdepthstenciltarget" | "renderdepthstenciltarget0" => {
                ensure!(
                    !fx.inactive_depths.contains(value),
                    "深度バッファ {value} の寸法が不正です (0 × 0)"
                );
                // Unrecognized depth-slot 0 names do not invalidate the
                // technique in MME. A valid name selects the only depth slot.
                if key.ends_with('0') && !value.is_empty() && !fx.depths.contains_key(value) {
                    return Ok(());
                }
                ensure!(
                    value.is_empty() || fx.depths.contains_key(value),
                    "深度の出力先が未定義です {value}"
                );
                self.depth = value.to_owned();
            }
            "clearsetcolor" => {
                self.color = *g
                    .colors
                    .get(value)
                    .with_context(|| format!("ClearSetColor {value} を取得できません"))?
            }
            "clearsetdepth" => {
                self.z = if let Some(d) = g.animated.get(value) {
                    DepthValue::Dynamic(*d)
                } else {
                    DepthValue::Literal(
                        g.scalars
                            .get(value)
                            .copied()
                            .or_else(|| value.parse().ok())
                            .filter(|v| v.is_finite())
                            .with_context(|| format!("ClearSetDepth {value} を取得できません"))?,
                    )
                };
            }
            "clear" if value.eq_ignore_ascii_case("color") => {
                fx.steps.push(Step::Color(self.colors()?, self.color))
            }
            "clear" if value.eq_ignore_ascii_case("depth") => {
                fx.steps.push(Step::Depth(self.depth.clone(), self.z))
            }
            _ => bail!("使用できない Script 命令です {key}={value}"),
        }
        Ok(())
    }
}

pub(super) struct Builder<'a, 'src> {
    pub role: Role,
    pub g: &'a Globals,
    pub globals: &'a str,
    pub functions: &'a [Tokens<'src>],
    pub blocks: &'a HashMap<&'src str, Tokens<'src>>,
}

pub(in crate::mme_portable) fn subsets(
    value: &str,
) -> Result<Vec<std::ops::RangeInclusive<usize>>> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|part| {
            let part = part.trim();
            let (a, b) = part.split_once('-').unwrap_or((part, part));
            let start = a
                .trim()
                .parse::<usize>()
                .context("Subset の開始番号を確認してください")?;
            let end = if b.trim().is_empty() {
                usize::MAX
            } else {
                b.trim()
                    .parse::<usize>()
                    .context("Subset の終了番号を確認してください")?
            };
            ensure!(start <= end, "Subset の範囲を確認してください");
            Ok(start..=end)
        })
        .collect()
}

fn command(s: &str) -> Result<(String, &str)> {
    let (key, arg) = s
        .split_once('=')
        .context("Script の書式を確認してください")?;
    Ok((key.trim().to_ascii_lowercase(), arg.trim()))
}

impl<'src> Builder<'_, 'src> {
    fn draw(
        &mut self,
        fx: &mut Effect,
        state: &Bindings,
        pass: Tokens<'src>,
        indexes: &Indexes,
        geometry: bool,
    ) -> Result<()> {
        ensure!(
            !(geometry && self.g.class == "scene"),
            "ScriptClass={} では Draw={} を使えません",
            self.g.class,
            if geometry { "Geometry" } else { "Buffer" }
        );
        let body = states(pass, self.blocks)?;
        let name = pass.get(1).copied().unwrap_or_default();
        let outputs = state.colors()?;
        let globals = indexed_globals(self.globals, indexes, &mut fx.layout);
        let mut p = standard::compile(
            fx,
            &globals,
            self.functions,
            &body,
            name,
            &outputs[0],
            if geometry { self.role } else { Role::Object },
            geometry,
        )
        .with_context(|| format!("Pass {name}"))
        .context(InvalidPass)?;
        p.mesh = geometry;
        p.depth = state.depth.clone();
        if !geometry {
            // Buffer draws inherit MMD's alpha states just like geometry.
            // Only the depth defaults change for screen-space passes.
            if value(&body, "ZEnable").is_empty()
                && value(&body, "ZFunc").is_empty()
                && value(&body, "ZWriteEnable").is_empty()
            {
                p.zwrite = false;
                p.compare = wgpu::CompareFunction::Always;
            }
        }
        p.extra = outputs[1..].to_vec();
        // A pixel result can include oDepth even when there is just one
        // color target. Do not rewrite COLOR fields of interpolator structs.
        if let Some(f) = self.functions.iter().find(|f| f[1] == p.ps)
            && let Some((a, b)) = p.source.split_once(&format!("struct {} ", f[0]))
            && let Some((fields, tail)) = b.split_once('}')
        {
            p.source = format!(
                "{a}struct {} {}{}{tail}",
                f[0],
                fields
                    .replace(": COLOR", ": SV_Target")
                    .replace(": DEPTH0", ": SV_Depth")
                    .replace(": DEPTH", ": SV_Depth"),
                '}'
            );
        }
        texel_values::lower(&mut p.source, fx)?;
        fx.steps.push(Step::Draw(fx.passes.len()));
        fx.passes.push(p);
        Ok(())
    }

    fn pass(
        &mut self,
        fx: &mut Effect,
        state: &mut Bindings,
        p: Tokens<'src>,
        indexes: &Indexes,
    ) -> Result<()> {
        let script = value(annotation(p), "Script");
        if script.trim().is_empty() {
            return self.draw(fx, state, p, indexes, true);
        }
        for cmd in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (key, arg) = command(cmd)?;
            match key.as_str() {
                "loopbycount" | "loopend" | "loopgetindex" | "scriptexternal" | "pass" => {
                    bail!("命令 {key} はテクニック内で指定してください")
                }
                "draw" if arg.eq_ignore_ascii_case("geometry") => {
                    self.draw(fx, state, p, indexes, true)?
                }
                "draw" if arg.eq_ignore_ascii_case("buffer") => {
                    self.draw(fx, state, p, indexes, false)?
                }
                _ => state.set(fx, self.g, &key, arg)?,
            }
        }
        Ok(())
    }
    fn technique(&mut self, fx: &mut Effect, t: Tokens<'src>) -> Result<()> {
        let script = value(annotation(t), "Script");
        let passes = items(inside(t, "{", "}")?)?;
        let mut state = Bindings::default();
        if script.trim().is_empty() {
            for p in passes {
                self.pass(fx, &mut state, p, &vec![])?;
            }
            return Ok(());
        }
        let mut nesting = 0isize;
        for raw in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            match command(raw)?.0.as_str() {
                "loopbycount" => nesting += 1,
                "loopend" => nesting -= 1,
                "scriptexternal" => ensure!(
                    self.g.order == "postprocess" && nesting == 0,
                    "ScriptExternal はポストエフェクトのループ外に指定してください"
                ),
                _ => {}
            }
        }
        for (cmd, indices) in commands(&script, self.g, 0)? {
            let (key, arg) = command(cmd)?;
            match key.as_str() {
                "loopbycount" => fx.steps.push(Step::Repeat(self.g.repeat(arg)?)),
                "loopend" => fx.steps.push(Step::Repeat(iteration::Repeat::End)),
                "pass" => {
                    let p = passes
                        .iter()
                        .find(|p| p.get(1) == Some(&arg))
                        .with_context(|| format!("パスがありません {arg}"))?;
                    self.pass(fx, &mut state, p, &indices)?;
                }
                "scriptexternal" if arg.eq_ignore_ascii_case("color") => {
                    ensure!(
                        !fx.material
                            && !fx.steps.contains(&Step::External)
                            && state.colors()?.len() == 1,
                        "通常描画の出力先を1回だけ指定してください"
                    );
                    fx.scene = state.outputs[0].clone();
                    fx.scene_depth = state.depth.clone();
                    fx.external_depth = fx.steps.iter().rev().find_map(|step| match step {
                        Step::Depth(name, z) if name == &fx.scene_depth => Some(*z),
                        _ => None,
                    });
                    // The host clears the primary back buffer when it renders
                    // the scene. Only a named intermediate keeps the FX clear.
                    for s in fx.steps.iter().rev() {
                        if let Step::Color(names, c) = s
                            && !fx.scene.is_empty()
                            && names.contains(&fx.scene)
                        {
                            if let ColorValue::Literal(v) = c {
                                fx.background = *v;
                            } else {
                                fx.external_color = Some(*c);
                            }
                            fx.explicit_clear = true;
                            break;
                        }
                    }
                    fx.steps.push(Step::External);
                }
                _ => state.set(fx, self.g, &key, arg)?,
            }
        }
        Ok(())
    }
    fn candidate(&mut self, fx: &mut Effect, t: Tokens<'src>) -> Result<()> {
        let ann = annotation(t);
        let label = value(ann, "MMDPass").to_ascii_lowercase();
        ensure!(
            matches!(
                label.as_str(),
                "" | "object" | "object_ss" | "edge" | "shadow" | "zplot"
            ),
            "MMDPass が不正です"
        );
        self.role = match label.as_str() {
            "edge" => Role::Edge,
            "shadow" => Role::Ground,
            "zplot" => Role::ZPlot,
            _ => Role::Object,
        };
        let start = fx.steps.len();
        self.technique(fx, t)?;
        if fx.material {
            fx.variants.push(Variant {
                subsets: subsets(&value(ann, "Subset"))?,
                role: label,
                flags: ["UseTexture", "UseSphereMap", "UseToon"].map(|key| {
                    match value(ann, key).to_ascii_lowercase().as_str() {
                        "true" | "1" => Some(true),
                        "false" | "0" => Some(false),
                        _ => None,
                    }
                }),
                range: start..fx.steps.len(),
            });
        } else {
            ensure!(
                self.g.order != "postprocess" || fx.steps.contains(&Step::External),
                "ポストエフェクトに ScriptExternal=Color がありません"
            );
            // A standard scene pass may publish intermediate results to
            // other effects via shared render targets only. In that case
            // the input scene stays on the back buffer.
            let output = |name: &String| {
                name.is_empty() || (fx.scene.is_empty() && fx.shared.contains(name))
            };
            ensure!(
                fx.steps.iter().any(|s| match s {
                    Step::Color(v, _) => v.iter().any(output),
                    Step::External => fx.scene.is_empty(),
                    Step::Draw(n) =>
                        output(&fx.passes[*n].target) || fx.passes[*n].extra.iter().any(output),
                    Step::Depth(_, _) | Step::Repeat(_) => false,
                }) || self.g.order == "preprocess",
                "画面に出力する命令がありません"
            );
        }
        Ok(())
    }

    pub fn build(&mut self, fx: &mut Effect, all: Vec<Tokens<'src>>, opt: &Options) -> Result<()> {
        let ts = self.g.choose(all)?;
        ensure!(!ts.is_empty(), "描画用のテクニックがありません");
        let screen = |t: &Tokens| {
            let script = value(annotation(t), "Script").to_ascii_lowercase();
            if script.contains("scriptexternal") {
                return true;
            }
            if !value(annotation(t), "MMDPass").is_empty() {
                return false;
            }
            let draw = t
                .iter()
                .filter(|s| s.starts_with('"'))
                .map(|s| s.trim_matches('"'))
                .collect::<String>();
            let compact = draw
                .split_whitespace()
                .collect::<String>()
                .to_ascii_lowercase();
            compact.contains("draw=buffer") && !compact.contains("draw=geometry")
        };
        fx.material = !(self.g.class == "scene"
            || self.g.order == "postprocess"
            || (self.g.class != "object" && ts.first().is_some_and(screen)));
        let mut failures = Vec::new();
        let mut validated = false;
        for (ordinal, t) in ts.into_iter().enumerate() {
            let name = t.get(1).copied().unwrap_or("").to_owned();
            let id = std::sync::Arc::new(Candidate {
                file: opt.file.clone(),
                layer: opt.layer,
                offscreen: opt.offscreen,
                ordinal,
                name,
            });
            if let Some(skip) = opt.rejected.iter().find(|r| r.candidate == id) {
                opt.skip(&id.name, skip.stage, &skip.detail);
                failures.push(format!("{skip} · {}", skip.detail));
                validated = true;
                continue;
            }
            let (start, steps, samples) = (fx.passes.len(), fx.steps.len(), fx.samplers.len());
            let images = fx.images.clone();
            let background = fx.background;
            // Leave no output binding, implicit sampler or external clear
            // behind if a later pass invalidates this candidate.
            if let Err(e) = self.candidate(fx, t) {
                validated |= e.is::<InvalidPass>();
                fx.passes.truncate(start);
                fx.steps.truncate(steps);
                fx.samplers.truncate(samples);
                fx.images = images;
                fx.background = background;
                fx.scene.clear();
                fx.scene_depth.clear();
                fx.explicit_clear = false;
                fx.external_depth = None;
                fx.external_color = None;
                opt.skip(&id.name, "declaration", &format!("{e:#}"));
                failures.push(format!("Technique {} · {e:#}", id.name));
                continue;
            }
            if !opt.file.as_os_str().is_empty() {
                for pass in &mut fx.passes[start..] {
                    pass.candidate = Some(id.clone());
                }
            }
            if !fx.material {
                return Ok(());
            }
        }
        // A rejected material candidate leaves its role available to the
        // built-in shader. A screen effect must have an executable script.
        if !fx.material || (fx.variants.is_empty() && !validated) {
            let file = opt.file.file_name().unwrap_or_default().to_string_lossy();
            bail!(
                "{file} の描画処理を準備できませんでした。\n{}",
                failures.join("\n")
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod draw_tests {
    use super::*;
    fn probe(class: &str, order: &str, tech: &str, pass: &str) -> Result<Effect> {
        // Effect::parse consumes the token stream already spaced by Slang.
        let source = format!(
            r#"
            float Script : STANDARDSGLOBAL < string ScriptClass = "{class}" ; string ScriptOrder = "{order}" ; > = 0.8 ;
            texture output1 : RENDERCOLORTARGET ;
            float t : TIME ;
            technique T < string Script = "{tech}" ; > {{ pass P < string Script = "{pass}" ; > {{ }} }}
        "#
        );
        Effect::parse(
            &source,
            &Options {
                file: "unit.fx".into(),
                root: ".".into(),
                w: 32,
                h: 32,
                ..Default::default()
            },
        )
    }

    #[test]
    fn script_commands_respect_their_stage_and_scope() {
        let run = "ScriptExternal=Color;Pass=P;";
        let buf = "Draw=Buffer;";
        let error = |class, order, t, p| match probe(class, order, t, p) {
            Ok(_) => panic!("accepted {t} {p}"),
            Err(e) => format!("{e:#}"),
        };
        // MMD 9.32 with MME 0.37 runs a full-screen pass even for an
        // explicit object technique. Keep the material scheduling intact.
        assert!(probe("object", "standard", "Pass=P;", buf).is_ok());
        for (class, order, t, p, reason) in [
            ("scene", "postprocess", run, "Draw=Geometry;", "ScriptClass"),
            ("scene", "postprocess", run, "", "ScriptClass"),
            ("scene", "preprocess", run, buf, "ScriptExternal"),
            ("scene", "postprocess", "Pass=P;", buf, "ScriptExternal"),
            (
                "scene",
                "postprocess",
                "ScriptExternal=Color;ScriptExternal=Color;",
                buf,
                "1回",
            ),
            (
                "scene",
                "postprocess",
                "LoopByCount=t;ScriptExternal=Color;LoopEnd=;",
                buf,
                "ScriptExternal",
            ),
            (
                "scene",
                "postprocess",
                run,
                "LoopByCount=t;Draw=Buffer;LoopEnd=;",
                "loopbycount",
            ),
            (
                "scene",
                "postprocess",
                run,
                "LoopGetIndex=t;Draw=Buffer;",
                "loopgetindex",
            ),
            (
                "scene",
                "postprocess",
                "RenderColorTarget1=output1;ScriptExternal=Color;",
                buf,
                "RenderColorTarget0",
            ),
        ] {
            let msg = error(class, order, t, p);
            assert!(msg.contains(reason), "{msg}");
        }
    }

    #[test]
    fn script_size_is_not_a_draw_limit() -> Result<()> {
        let tech = format!(
            "ScriptExternal=Color;{}{}",
            "RenderColorTarget0=;".repeat(4097),
            "Pass=P;".repeat(129)
        );
        let fx = probe("scene", "postprocess", &tech, "Draw=Buffer;")?;
        assert_eq!(
            fx.steps
                .iter()
                .filter(|s| matches!(s, Step::Draw(_)))
                .count(),
            129
        );
        let expression = format!("{}- 3 + 2 * 4 {}", "( ".repeat(100), ") ".repeat(100));
        assert_eq!(num(&lex(&expression))?, 5.);
        Ok(())
    }

    #[test]
    fn dynamic_values_use_local_constants_and_each_index_assignment() {
        let mut data = [[0.; 4]; ROWS];
        data[61][3] = 2.;
        data[1] = [0.25, 0.5, 0.75, 1.];
        assert_eq!(
            iteration::Scalar::binding("mmeData[61].w==2")
                .unwrap()
                .value(&data),
            1.
        );
        assert_eq!(
            ColorValue::binding("mmeData[1]").unwrap().value(&data),
            data[1]
        );
        assert_eq!(
            DepthValue::Dynamic(iteration::Scalar::binding("mmeData[1].z").unwrap()).value(&data),
            0.75
        );
        let g = Globals::default();
        let c = commands(
            "LoopByCount=2;LoopGetIndex=x;Pass=P;LoopGetIndex=y;Pass=Q;LoopEnd=;",
            &g,
            0,
        )
        .unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(c[1].1.as_slice(), &[("x", 0)]);
        assert_eq!(c[2].1.as_slice(), &[("x", 0), ("y", 0)]);
        let large = commands("LoopByCount=100000000;Pass=P;LoopEnd=;", &g, 0).unwrap();
        assert_eq!(large.len(), 3);
        assert!(
            commands("LoopByCount=0;Pass=P;LoopEnd=;", &g, 0)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn material_subsets_match_lists_and_open_ended_ranges() {
        let ranges = subsets("0-2, 5, 9-").unwrap();
        let selected = (0..=10)
            .filter(|slot| ranges.iter().any(|r| r.contains(slot)))
            .collect::<Vec<_>>();
        assert_eq!(selected, [0, 1, 2, 5, 9, 10]);
        assert!(subsets("").unwrap().is_empty());
        assert!(subsets("6-3").is_err());
        assert!(subsets("0,,2").is_err());
    }
}
