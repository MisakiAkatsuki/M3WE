//! Non-destructive image adjustments. Tracks use the project's frame clock.
//! Only the stack is saved. Wipes, mask inspection and drag previews are local.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const SCENE: i32 = -1;
pub const STAGE: i32 = -2;
pub const MISSING: i32 = -3;
pub const MAX_LAYERS: usize = 128;
pub const MAX_EFFECTS: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stack {
    #[serde(default, deserialize_with = "read_preset")]
    pub preset: Option<String>,
    pub layers: Vec<Layer>,
}

fn read_preset<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    // Retired looks remain editable as custom stacks, including authored targets and keys.
    Ok(Option::<String>::deserialize(input)?.filter(|name| name != "neon"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    pub start: u32,
    pub end: u32,
    pub target: i32,
    pub mode: Blend,
    pub opacity: Channel,
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub color: u8,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub text: Option<Title>,
    #[serde(default)]
    pub fade_in: u32,
    #[serde(default)]
    pub fade_out: u32,
    /// An explicit edit on two abutting clips. Overlap alone is normal stacking.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub join: Option<Join>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Join {
    pub next: u32,
    pub frames: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="camelCase")]
pub enum Align { Left, Center, Right }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Title {
    pub body: String,
    pub font: String,
    pub bold: bool,
    pub size: u32,
    pub spacing: i32,
    pub leading: i32,
    pub align: Align,
    pub fill: [u8;3],
    pub outline: [u8;3],
    pub stroke: u32,
    pub shadow: u32,
    pub x: Channel,
    pub y: Channel,
    pub rotation: Channel,
    pub scale: Channel,
}

impl Title {
    pub(crate) fn new((w, h): (u32, u32), body: String) -> Self {
        let channel = |value| Channel { value, keys: vec![] };
        let size = ((h + 7) / 14).clamp(14, 320);
        Self {
            body, font: "Yu Gothic UI".into(), bold: true, size, spacing: 0, leading: 0,
            align: Align::Center, fill: [255; 3], outline: [24, 28, 38], stroke: (size + 14) / 28,
            shadow: 60, x: channel(w as f32 / 2.), y: channel((h as f32 * 0.8).round()),
            rotation: channel(0.), scale: channel(100.),
        }
    }
    fn valid(&self) -> bool {
        self.body.chars().count()<=4096 && !self.body.contains('\0')
            && self.body.lines().count()<=128
            && self.font.encode_utf16().count()<=31 && !self.font.contains('\0')
            && (4..=1024).contains(&self.size)
            && (-256..=512).contains(&self.spacing) && (-512..=1024).contains(&self.leading)
            && self.stroke<=64 && self.shadow<=100 && self.x.valid(-100000.,100000.)
            && self.y.valid(-100000.,100000.) && self.rotation.valid(-36000.,36000.)
            && self.scale.valid(0.,2000.)
    }
}

pub struct Pass<'a> {
    pub first:&'a Layer,
    pub second:Option<(&'a Layer,f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u32)]
pub enum Blend {
    Normal,
    Screen,
    Add,
    Multiply,
    Overlay,
    Soft,
    Hard,
    Light,
    Dark,
    Diff,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u32)]
pub enum Kind {
    Color = 1,
    Curve,
    Grade,
    Glow,
    Blur,
    Vignette,
    Grain,
    Lut,
    Focus,
    // GPU operations 10–13 are internal blur, mask and background passes.
    Noise = 14,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u32)]
pub enum Lut {
    #[default]
    Film,
    Sky,
    Dusk,
    Faded,
    Clean,
    Clear,
    SoftPortrait,
    Anime,
    Cel,
    Memory,
    Teal,
    Bleach,
    BlueHour,
    GoldenHour,
    HighKey,
    Concert,
    Duotone,
    Cel90,
    Film8,
    Instant,
}

impl Lut {
    // Six equally spaced luminance stops in display RGB, plus retained chroma.
    // Each RGB24 stop fits exactly in a single f32 uniform.
    pub fn ramp(self) -> Option<([u32; 6], f32)> {
        use Lut::*;
        Some(match self {
            Film | Sky | Dusk | Faded => return None,
            Clean => ([0x090a0d, 0x40424a, 0x747780, 0xa6a8aa, 0xd2d2d1, 0xfaf9f5], 1.01),
            Clear => ([0x020812, 0x172b40, 0x446c83, 0x89b3c3, 0xceedfa, 0xf9feff], 1.33),
            SoftPortrait => ([0x110f1e, 0x393041, 0x795973, 0xbfa0a4, 0xf6dace, 0xfffbf3], 0.94),
            Anime => ([0x090e32, 0x192652, 0x35558b, 0x899bc1, 0xe7d2ae, 0xfff9dc], 1.1),
            Cel => ([0x0c0b21, 0x30254d, 0x78669b, 0xb09eb7, 0xe7d7b9, 0xfff8dd], 1.42),
            Memory => ([0x50344d, 0x965973, 0xce9195, 0xedbfad, 0xffe1bf, 0xfffae6], 0.49),
            Teal => ([0x021419, 0x00454c, 0x2f7170, 0xb68964, 0xf6ba7b, 0xfff1cf], 0.85),
            Bleach => ([0x030508, 0x141d21, 0x454b4e, 0x979794, 0xe0ded2, 0xfffefa], 0.32),
            BlueHour => ([0x060728, 0x161745, 0x363378, 0x5755ab, 0x938fdf, 0xffe4be], 0.74),
            GoldenHour => ([0x290e26, 0x6a2130, 0xa5462a, 0xe6893b, 0xffc862, 0xfff3bf], 0.87),
            HighKey => ([0x11263f, 0x617f9c, 0xacd4df, 0xd7f3f4, 0xf4ffff, 0xffffff], 0.9),
            Concert => ([0x04041a, 0x100d2a, 0x211d51, 0x382578, 0x7054bc, 0xeaf7ff], 1.13),
            Duotone => ([0x181137, 0x211345, 0x4f245f, 0xa63c71, 0xf26972, 0xffad89], 0.0),
            Cel90 => ([0x1d1228, 0x393054, 0x81627b, 0xb99891, 0xe3c5a3, 0xfff2cd], 1.03),
            Film8 => ([0x1f1321, 0x352e20, 0x635e36, 0x9f934d, 0xd6c488, 0xfff0ca], 0.64),
            Instant => ([0x26423f, 0x486d61, 0x809984, 0xbcb895, 0xe0ceac, 0xf9ebce], 0.71),
        })
    }
    pub fn uses_subject(self) -> bool {
        matches!(self, Self::SoftPortrait | Self::Anime | Self::BlueHour | Self::HighKey | Self::Concert)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub id: u32,
    pub kind: Kind,
    pub enabled: bool,
    pub params: BTreeMap<String, Channel>,
    #[serde(default)]
    pub only: bool,
    #[serde(default)]
    pub lut: Lut,
    #[serde(default)]
    pub dark: [u8; 3],
    #[serde(default)]
    pub light: [u8; 3],
    #[serde(default = "stage")]
    pub focus: i32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub depth_map: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub colored: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub animated: bool,
}
fn stage() -> i32 {
    STAGE
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub value: f32,
    #[serde(default)]
    pub keys: Vec<(u32, f32)>,
}

impl Channel {
    fn valid(&self, min: f32, max: f32) -> bool {
        let in_range = |x: f32| x.is_finite() && x >= min && x <= max;
        in_range(self.value)
            && self.keys.iter().all(|&(t, x)| t <= 1_000_000 && in_range(x))
            && self.keys.windows(2).all(|a| a[0].0 < a[1].0)
    }
    pub fn at(&self, time: f32) -> f32 {
        if self.keys.is_empty() {
            return self.value;
        }
        let i = self.keys.partition_point(|(frame, _)| (*frame as f32) < time);
        if i == 0 {
            return self.keys[0].1;
        }
        let (start, x) = self.keys[i - 1];
        let Some(&(end, y)) = self.keys.get(i) else {
            return x;
        };
        x + (y - x) * ((time - start as f32) / (end - start) as f32)
    }
}
impl Effect {
    pub fn subject_focus(&self, target: i32) -> bool {
        target == SCENE && self.kind == Kind::Focus && !self.depth_map && !self.background_only
    }
    // A specific layer target narrows both the source of the blur and its output.
    // Retain the effect's scene settings if the layer is later changed back.
    pub fn blur_mask_mode(&self, target: i32) -> f32 {
        match target {
            STAGE => 1.,
            SCENE if self.background_only => 1.,
            SCENE if self.subject_focus(target) => 2.,
            SCENE => 0.,
            _ => 3.,
        }
    }
    pub fn needs_geometry(&self) -> bool {
        self.kind == Kind::Focus || self.background_only || self.depth_map
            || (self.kind == Kind::Lut && self.lut.uses_subject())
    }
    // Preserve keyed depth settings while switching back to a uniform blur.
    fn valid_params(&self) -> bool {
        let blur = matches!(self.kind, Kind::Blur | Kind::Focus);
        let spec = self.spec();
        let has_depth = self.params.contains_key("offset") || self.params.contains_key("falloff");
        if !blur && (self.depth_map || self.background_only || has_depth) { return false; }
        if self.depth_map && !has_depth { return false; }
        if has_depth && !(self.params.get("offset").is_some_and(|ch| ch.valid(-100., 100.))
            && self.params.get("falloff").is_some_and(|ch| ch.valid(0.1, 100.))) {
            return false;
        }
        self.params.len() == spec.len() + if has_depth { 2 } else { 0 }
            && spec.iter().all(|&(k, a, b)| self.params.get(k).is_some_and(|ch| ch.valid(a, b)))
    }
    fn spec(&self) -> &'static [(&'static str, f32, f32)] {
        use Kind::*;
        match self.kind {
            Color => &[
                ("ev", -2., 2.),
                ("con", -100., 100.),
                ("hi", -100., 100.),
                ("lo", -100., 100.),
                ("sat", -100., 100.),
                ("temp", -100., 100.),
            ],
            Curve => &[("p1", 0., 100.), ("p2", 0., 100.), ("p3", 0., 100.)],
            Grade => &[("mix", 0., 100.), ("middle", 10., 90.)],
            Glow => &[("threshold", 0., 100.), ("radius", 1., 80.), ("power", 0., 300.)],
            Blur => &[("radius", 0., 32.), ("mix", 0., 100.)],
            Focus => &[("radius", 0., 40.), ("mix", 0., 100.)],
            // Preserve authored strengths, curves and the original falloff in older projects.
            Vignette if self.params.contains_key("power") =>
                &[("power", 0., 100.), ("width", 0., 100.), ("soft", 0., 100.)],
            Vignette => &[
                ("amount", -100., 100.), ("size", 0., 100.), ("soft", 0., 100.),
                ("roundness", -100., 100.), ("centerX", 0., 100.), ("centerY", 0., 100.),
                ("protect", 0., 100.),
            ],
            Grain => &[("power", 0., 100.), ("size", 1., 5.)],
            Noise => &[("power", 0., 100.), ("size", 1., 12.), ("seed", 0., 9999.)],
            Lut => &[("mix", 0., 100.)],
        }
    }
    pub fn values(&self, frame: f32) -> [f32; 8] {
        let mut p = [0.; 8];
        for (v, &(name, _, _)) in p.iter_mut().zip(self.spec()) {
            *v = self.params.get(name).map_or(0., |v| v.at(frame));
        }
        match self.kind {
            Kind::Grade => {
                for (v, c) in p[2..].iter_mut().zip(self.dark.into_iter().chain(self.light)) {
                    *v = c as f32 / 255.
                }
            }
            Kind::Glow => p[3] = self.only as u8 as f32,
            Kind::Focus | Kind::Blur => {
                p[2] = self.focus as f32;
                if self.depth_map {
                    p[4] = self.params.get("offset").map_or(0., |c| c.at(frame));
                    p[5] = self.params.get("falloff").map_or(12., |c| c.at(frame));
                }
            }
            Kind::Vignette if self.params.contains_key("amount") => p[7] = 1.,
            Kind::Lut => {
                p[1] = self.lut as u32 as f32;
                if let Some((ramp, _)) = self.lut.ramp() {
                    for (value, stop) in p[2..].iter_mut().zip(ramp) {
                        *value = stop as f32;
                    }
                }
            }
            Kind::Noise => {
                p[2] = p[2].round();
                p[3] = self.colored as u8 as f32;
                // Use the scene clock. A paused view, a seek and an export must agree.
                p[4] = if self.animated { frame.floor().max(0.) } else { 0. };
            }
            _ => {}
        }
        p
    }
}

impl Layer {
    pub fn opacity_at(&self, time:f32) -> f32 {
        let front=if self.fade_in==0 {1.} else {((time-self.start as f32)/self.fade_in as f32).clamp(0.,1.)};
        let back=if self.fade_out==0 {1.} else {((self.end as f32-time)/self.fade_out as f32).clamp(0.,1.)};
        self.opacity.at(time)*0.01*front.min(back)
    }
    fn draws(&self) -> bool {
        self.text.as_ref().map_or_else(||self.effects.iter().any(|e|e.enabled), |t|!t.body.trim().is_empty())
    }
    pub fn active(&self, time: f32) -> bool {
        self.enabled
            && self.target != MISSING
            && time >= self.start as f32
            && time < (self.end + 1) as f32
            && self.opacity_at(time) > 0. && self.draws()
    }
}
impl Stack {
    pub(crate) fn next_id(&self) -> Result<u32> {
        self.layers.iter()
            .flat_map(|l| std::iter::once(l.id).chain(l.effects.iter().map(|e| e.id)))
            .max().unwrap_or(0).checked_add(1).context("レイヤーIDが上限です")
    }
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
    pub fn active(&self, time: f32) -> bool {
        self.passes(time).next().is_some()
    }
    fn transition(&self,index:usize,time:f32)->Option<(&Layer,f32)>{
        let a=self.layers.get(index)?;
        let join=a.join.as_ref()?;
        let b=self.layers.get(index+1)?;
        if !a.enabled || !b.enabled || join.next!=b.id || a.end+1!=b.start {return None}
        let frames=join.frames.min(a.end+1-a.start).min(b.end+1-b.start);
        if frames==0 {return None}
        let weight=0.5+(time-b.start as f32)/(frames as f32);
        (weight>0. && weight<1.).then_some((b,weight))
    }
    pub fn passes(&self,time:f32)->impl Iterator<Item=Pass<'_>> {
        self.layers.iter().enumerate().rev().filter_map(move |(i,layer)|{
            if i>0 && self.transition(i-1,time).is_some() {return None}
            let second=self.transition(i,time);
            (second.is_some()||layer.active(time)).then_some(Pass{first:layer,second})
        })
    }
    pub fn validate(&self, actors: usize) -> Result<()> {
        let mut ids = HashSet::new();
        let target_ok = |v| v >= MISSING && v < actors as i32;
        ensure!(
            self.layers.len() <= MAX_LAYERS
                && self
                    .preset
                    .as_ref()
                    .is_none_or(|p| matches!(p.as_str(),
                        "live" | "mono" | "sunset" | "pastel" | "plain"
                        | "natural" | "portrait" | "retro"
                        | "clean" | "clear" | "softPortrait" | "anime"
                        | "cel" | "memory" | "teal" | "bleach"
                        | "blueHour" | "goldenHour" | "highKey" | "concert"
                        | "duotone" | "cel90" | "film8" | "instant"
                    )),
            "コンポジットの設定が不正です"
        );
        for (index,l) in self.layers.iter().enumerate() {
            if let Some(join)=&l.join {
                ensure!(join.frames<=1_000_000 && self.layers.get(index+1).is_some_and(|next|
                    next.id==join.next && l.end.checked_add(1)==Some(next.start)
                    && next.text.is_some()==l.text.is_some()),
                    "ディゾルブには隣接する同じ種類のクリップを選んでください");
            }
            ensure!(l.fade_in<=1_000_000 && l.fade_out<=1_000_000,
                "フェードの長さを確認してください");
            if let Some(title)=&l.text {
                ensure!(title.valid() && l.target==SCENE && l.effects.is_empty(),
                    "テキストの文字数、フォントまたは変形の値を確認してください");
            }
            ensure!(
                l.id != 0
                    && ids.insert(l.id)
                    && !l.name.trim().is_empty()
                    && l.name.chars().count() <= 96
                    && l.color < 6,
                "調整レイヤーの名前またはIDを確認してください"
            );
            ensure!(
                l.start <= l.end && l.end <= 1_000_000 && target_ok(l.target) && l.opacity.valid(0., 100.),
                "調整レイヤーの適用先、区間または不透明度を確認してください"
            );
            ensure!(l.effects.len() <= MAX_EFFECTS, "エフェクトが多すぎます");
            for f in &l.effects {
                ensure!(
                    f.id != 0
                        && ids.insert(f.id)
                        && f.valid_params()
                        && (f.kind != Kind::Focus || (target_ok(f.focus) && f.focus != SCENE)),
                    "エフェクトの値またはキーを確認してください"
                );
            }
        }
        Ok(())
    }
    // Do not let deleting an actor silently transfer grading to its neighbour.
    pub fn remove_actor(&mut self, index: usize) {
        let shift = |id: &mut i32| {
            if *id == index as i32 {
                *id = MISSING;
            } else if *id > index as i32 {
                *id -= 1;
            }
        };
        for l in &mut self.layers {
            if l.target == index as i32
                || l.effects.iter().any(|f| f.subject_focus(l.target) && f.focus == index as i32)
            {
                self.preset = None;
            }
            shift(&mut l.target);
            if l.target == MISSING {
                l.enabled = false;
            }
            for f in &mut l.effects {
                if f.kind == Kind::Focus {
                    shift(&mut f.focus);
                    if f.subject_focus(l.target) && f.focus == MISSING {
                        f.enabled = false;
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Before,
    Split,
    #[default]
    After,
    Mask,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Compare {
    pub mode: Mode,
    pub wipe: f32,
    pub target: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vignette_legacy_and_signed_strength_are_independent_of_other_effects() {
        let mut stack: Stack = serde_json::from_value(serde_json::json!({
            "preset":"concert","layers":[{"id":1,"name":"Stage","enabled":true,
            "start":0,"end":120,"mode":"normal","target":-1,"opacity":{"value":100},
            "effects":[{"id":2,"kind":"lut","lut":"concert","enabled":true,"params":{"mix":{"value":100}}},
            {"id":3,"kind":"vignette","enabled":true,"params":{
              "power":{"value":25},"width":{"value":43},"soft":{"value":81}}}]}]
        })).unwrap();
        stack.validate(0).unwrap();
        let effects=&mut stack.layers[0].effects;
        assert_eq!(effects[1].values(0.), [25.,43.,81.,0.,0.,0.,0.,0.]);
        effects[1].params=serde_json::from_value(serde_json::json!({
            "amount":{"value":-35,"keys":[[0,-60],[20,60]]},
            "size":{"value":44},"soft":{"value":76},"roundness":{"value":0},
            "centerX":{"value":50},"centerY":{"value":50},"protect":{"value":24}
        })).unwrap();
        assert_eq!(effects[1].values(10.)[0],0.);
        assert_eq!(effects[1].values(20.)[7],1.);
        let lut=effects[0].clone();
        effects[1].enabled=false;
        stack.validate(0).unwrap();
        assert!(stack.active(90.));
        let saved: Stack=serde_json::from_slice(&serde_json::to_vec(&stack).unwrap()).unwrap();
        assert_eq!(saved,stack);
        assert_eq!(saved.layers[0].effects[0],lut);
        stack.layers[0].effects[1].params.get_mut("amount").unwrap().value=101.;
        assert!(stack.validate(0).is_err());
    }
    #[test]
    fn dissolve_uses_one_pair_and_preserves_animated_opacity() {
        let mut stack: Stack = serde_json::from_value(serde_json::json!({"layers":[
          {"id":1,"name":"暖色","enabled":true,"start":0,"end":29,"target":-1,"mode":"normal",
           "fadeIn":6,"join":{"next":2,"frames":12},"opacity":{"value":80,"keys":[[0,80],[12,40]]},
           "effects":[{"id":3,"kind":"blur","enabled":true,"params":{"radius":{"value":4},"mix":{"value":100}}}]},
          {"id":2,"name":"寒色","enabled":true,"start":30,"end":59,"target":-1,"mode":"normal",
           "fadeOut":6,"opacity":{"value":90},
           "effects":[{"id":4,"kind":"blur","enabled":true,"params":{"radius":{"value":8},"mix":{"value":100}}}]}
        ]})).unwrap();
        stack.validate(0).unwrap();
        assert!(!stack.active(0.));
        assert!((stack.layers[0].opacity_at(3.)-0.35).abs()<1e-5);
        for (time,alpha) in [(27.,0.25),(30.,0.5),(33.,0.75)] {
            let mut it=stack.passes(time);
            let p=it.next().unwrap();
            assert!(it.next().is_none());
            assert_eq!((p.first.id,p.second.unwrap().0.id,p.second.unwrap().1),(1,2,alpha));
        }
        assert_eq!(stack.passes(36.).next().unwrap().first.id,2);
        assert!(!stack.active(59.));
        stack.layers[0].join=None;
        assert!(stack.passes(29.5).next().unwrap().second.is_none());
        stack.layers[1].start=27;
        assert_eq!(stack.passes(28.).count(),2);
        stack.layers.reverse();
        stack.layers[1].join=Some(Join{next:2,frames:8});
        assert!(stack.validate(0).is_err());
    }

    #[test]
    fn blur_keeps_scene_scope_when_selecting_a_layer_target() {
        let mut focus: Effect = serde_json::from_value(serde_json::json!({
            "id": 2, "kind":"focus", "enabled":true, "focus":1, "backgroundOnly":true,
            "depthMap":true, "params":{"radius":{"value":9},"mix":{"value":100},
            "offset":{"value":0},"falloff":{"value":12}}
        })).unwrap();
        assert!(focus.valid_params());
        assert_eq!(focus.blur_mask_mode(SCENE), 1.);
        assert_eq!(focus.blur_mask_mode(1), 3.);
        assert_eq!(focus.blur_mask_mode(STAGE), 1.);
        assert_eq!(focus.blur_mask_mode(SCENE), 1.);
        focus.background_only = false;
        assert_eq!(focus.blur_mask_mode(SCENE), 0.);
        focus.depth_map = false;
        assert_eq!(focus.blur_mask_mode(SCENE), 2.);
        assert!(!focus.subject_focus(1));
        assert_eq!(focus.blur_mask_mode(1), 3.);
    }

    #[test]
    fn noise_repeats_within_each_scene_frame_and_round_trips() {
        let mut noise: Effect = serde_json::from_value(serde_json::json!({
            "id": 3, "kind": "noise", "enabled": true, "colored": true, "animated": true,
            "params": {"power":{"value":10, "keys":[[0, 0], [10, 20]]},
                       "size":{"value":2}, "seed":{"value":37}}
        })).unwrap();
        assert!(serde_json::from_value::<Effect>(serde_json::to_value(&noise).unwrap()).unwrap() == noise);
        assert_eq!(&noise.values(5.)[..5], &[10., 2., 37., 1., 5.]);
        assert_eq!(noise.values(5.75)[4], 5.);
        assert_eq!(noise.values(6.)[4], 6.);
        noise.animated = false;
        noise.colored = false;
        assert_eq!(&noise.values(6.)[3..5], &[0., 0.]);
    }

    #[test]
    fn retired_preset_keeps_saved_layers() {
        let stack: Stack = serde_json::from_value(serde_json::json!({
            "preset":"neon", "layers":[{"id":1, "name":"色", "enabled":true,
              "start":2, "end":40, "target":0, "mode":"screen",
              "opacity":{"value":50, "keys":[[2,10],[10,50]]}, "effects":[]}]
        })).unwrap();
        stack.validate(1).unwrap();
        assert_eq!(stack.preset, None);
        assert_eq!(stack.layers[0].target, 0);
        assert_eq!(stack.layers[0].opacity.at(6.), 30.);
    }

    #[test]
    fn animation_uses_fractional_scene_time_and_checks_order() {
        let mut a = Channel {
            value: 20.,
            keys: vec![(22, 10.), (42, 90.)],
        };
        assert_eq!(a.at(10.), 10.);
        assert_eq!(a.at(42.), 90.);
        assert_eq!(a.at(32.5), 52.);
        assert_eq!(a.at(78.), 90.);
        assert!(a.valid(0., 100.));
        a.keys.push((42, 0.));
        assert!(!a.valid(0., 100.));
    }
}
