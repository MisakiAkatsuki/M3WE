//! Per-document editing and output parameters.
use crate::{app::Cmd, edit::Document, export::{Format,Job},track::Target};
#[path = "key_value.rs"]
pub(crate) mod key_value;
use anyhow::{Result,ensure};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ThawRequest {
    document: u64,
    version: u64,
    range: (u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Param {
    Start,
    Playback(bool),
    End,
    KeyTime,
    KeyValue,
    FreezeStart,
    FreezeEnd,
    Outline(usize, crate::ui::surface_panel::OutlineField),
    EaseCoordinate(usize),
    Length,
    Gravity,
    ShadowRange,
    ShadowFrame(u64, u32),
    LightByte(usize),
    Direction(usize),
    Force(crate::ui::direction::Field),
    Noise,
    Width,
    Height,
    Bitrate,
    Split,
    AudioOffset,
    Amplitude,
    Lyric(crate::lip::Field),
    LyricSpacing,
    LyricSpan,
    /// Inclusive last visible frame. Regions store the next boundary internally.
    LyricEnd,
    LyricDuration,
    Expression(crate::clips::composer::Field),
    ClipValue(crate::clips::ClipField),
    Volume,
    PlateOffset,
    BackdropPercent { still: bool, vertical: bool },
    PlateX,
    PlateY,
    PlateScale,
    PlateAlpha,
    GroundBrightness,
    GroundOpacity,
    StillX,
    StillY,
    StillScale,
    StillAlpha,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum LightPreset {
    UpperRight,
    UpperLeft,
    Top,
    Front,
    Backlight,
    Reset,
}
impl LightPreset {
    pub(crate) fn direction(self) -> glam::Vec3 {
        use glam::Vec3;
        match self {
            Self::UpperRight => Vec3::new(-0.7, -1., 0.6),
            Self::UpperLeft => Vec3::new(0.7, -1., 0.6),
            Self::Top => -Vec3::Y,
            Self::Front => Vec3::Z,
            Self::Backlight => Vec3::new(0., -0.4, -1.),
            Self::Reset => crate::scene::initial_light().direction,
        }
    }
}

impl Param {
    fn gravity_value(self, n: f32) -> f32 {
        let min = if matches!(self, Self::Direction(_)) { -1000. } else { 0. };
        n.clamp(min, 1000.)
    }
}
impl Document {
    pub(crate) fn has_backdrop_movie(&self) -> bool {
        self.output
            .plate
            .as_deref()
            .is_some_and(crate::export::Plate::is_movie)
    }
    /// Older projects may keep their image in the main slot. A replacement
    /// must keep that slot's transform and may never evict the other layer.
    pub(crate) fn backdrop_slot(&self, path: &std::path::Path, video: bool) -> anyhow::Result<bool> {
        if video {
            anyhow::ensure!(crate::export::Plate::is_movie(path), "背景動画に AVI・MP4 を選択してください");
            anyhow::ensure!(
                self.has_backdrop_movie() || self.output.plate.is_none() || self.output.still_plate.is_none(),
                "背景画像が 2 枚あります。どちらかを外してから動画を追加してください"
            );
            return Ok(false);
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        anyhow::ensure!(matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "tga" | "dds"),
            "背景画像に PNG・JPEG・BMP・TIFF・TGA・DDS を選択してください");
        Ok(self.output.plate.is_none() || self.has_backdrop_movie())
    }

    pub(crate) fn movie_start_frame(&self) -> Option<u32> {
        let f = u32::try_from(self.output.plate_offset).ok()?;
        (self.has_backdrop_movie() && f <= self.scene.end).then_some(f)
    }

    pub(crate) fn backdrop_basis(&self, vertical: bool) -> u32 {
        let base = self.output.plate_base[vertical as usize];
        if base != 0 {
            base
        } else if vertical {
            self.scene.height.max(1)
        } else {
            self.scene.width.max(1)
        }
    }

    fn edit_backdrop_number(&mut self, p: Param, n: f32) -> bool {
        use Param::*;
        match p {
            BackdropPercent { still, vertical } => {
                let pixels = (f64::from(n) * f64::from(self.backdrop_basis(vertical)) / 100.).round();
                let axis = match (still, vertical) {
                    (false, false) => PlateX,
                    (false, true) => PlateY,
                    (true, false) => StillX,
                    (true, true) => StillY,
                };
                return self.edit_backdrop_number(axis, pixels as f32);
            }
            PlateOffset | PlateX | PlateY | PlateScale | PlateAlpha => {
                self.edit_backdrop(|o| match p {
                    PlateOffset => o.plate_offset = n as i32,
                    PlateX => o.plate_x = n as i32,
                    PlateY => o.plate_y = n as i32,
                    PlateScale => o.plate_scale = (n * 0.01).clamp(0.01, 100.),
                    PlateAlpha => o.plate_opacity = (n * 0.01).clamp(0., 1.),
                    _ => unreachable!(),
                });
            }
            StillX | StillY | StillScale | StillAlpha => {
                self.edit_backdrop(|o| {
                    if let Some(layer) = o.still_plate.as_mut() {
                        match p {
                            StillX => layer.x = n as i32,
                            StillY => layer.y = n as i32,
                            StillScale => layer.scale = (n * 0.01).clamp(0.01, 100.),
                            StillAlpha => layer.opacity = (n * 0.01).clamp(0., 1.),
                            _ => unreachable!(),
                        }
                    }
                });
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn start_backdrop_movie_here(&mut self) {
        if !self.has_backdrop_movie() {
            return;
        }
        let frame = self.frame as i32;
        self.edit_backdrop(|o| {
            o.plate_offset = frame;
            o.plate_visible = true;
            o.use_plate = true;
        });
    }
}
pub struct Adjust {
    pub(crate) turn: Option<crate::ui::rotation_ring::Turn>,
    pub(crate) axis_drag: Option<(glam::Vec2, f32)>,
    pub(crate) bones: Option<crate::pose_edit::BoneChannels>,
    pub fixed_gain: bool,
    pub at_origin: bool,
    pub prior: Option<crate::pose_edit::Prior>,
    pub start: glam::Vec2,
    pub screen: glam::Vec2,
    pub axis: usize,
    pub amount: f32,
    pub saved: crate::track::Keys,
    pub before: crate::edit::Edit,
    pub direction: glam::Vec3,
    pub changed: bool,
}
impl Document {
    pub(crate) fn light_rgb(&self) -> [u8; 3] {
        let values = self.property_values();
        [values[3], values[4], values[5]].map(|v| (v * 255.).round_ties_even().clamp(0., 255.) as u8)
    }
    fn set_light_byte(&mut self, channel: usize, value: f32) -> Result<()> {
        ensure!(self.target == Target::Light && channel < 3 && value.is_finite(),
                "ライトの色を編集するにはライトを選択してください");
        self.modify_value(channel + 3, value.round_ties_even().clamp(0., 255.) / 255.);
        self.fit();
        Ok(())
    }
    pub(crate) fn key_light_preset(&mut self, preset: LightPreset) {
        self.key_light_direction(preset.direction(), preset == LightPreset::Reset);
    }
    pub(crate) fn key_light_direction(&mut self, direction: glam::Vec3, reset: bool) {
        use crate::{motion::LightKey, track::Channel};
        if self.target != Target::Light {
            return;
        }
        let frame = self.frame;
        let before = self.snapshot();
        let keys = &mut self.scene.lights;
        let index = keys
            .binary_search_by_key(&frame, |k| k.frame)
            .unwrap_or_else(|i| {
                // Preserve the interpolated color at the cursor.
                let sample = LightKey::sample(keys, frame as f32);
                keys.insert(i, sample);
                i
            });
        let kind = self.scene.rig.kind();
        if reset && self.scene.rig.light != 0 {
            keys[index] = kind.initial(frame);
        } else {
            keys[index].direction = direction;
            if reset { keys[index].color = crate::scene::initial_light().color; }
        }
        self.axis = if kind == crate::rig::Kind::Ambient { 3 } else { 0 };
        self.sel = [frame].into();
        if self.timeline.mode == crate::sheet::Mode::Overview {
            self.timeline.group = [(Target::Light, self.sel.clone())].into();
        }
        self.commit_keys(before);
        if self.timeline.mode == crate::sheet::Mode::Graph {
            self.fit_graph_axes();
        }
    }

    pub fn job(&self, act: &Cmd) -> Job {
        let mut j = self.output.clone();
        j.physics = self.physics.clone();
        j.version = self.version;
        if let Cmd::Sequence(ae) = act {
            j.ae = *ae;
            j.sequence = true;
            j.format = Format::Png;
        }
        if matches!(act, Cmd::Png) {
            j.ae = false;
            j.sequence = false;
            j.format = Format::Png;
            j.mattes.clear();
            j.shadow_mattes=Default::default();
            j.maps=Default::default();
            // Keep the same output dimensions as the viewport PNG and clipboard.
        }
        if j.ae { j.ae_ranges.clone_from(&self.work_ranges); }
        if j.sequence || j.format.movie() || j.ae {
            j.start = self.start;
            j.end = self.last;
        } else {
            j.start = self.frame;
            j.end = self.frame;
        }
        j
    }
    pub fn output_name(&self) -> String {
        let job = self.job(&Cmd::RenderJob);
        if job.uses_folder(&self.scene) {
            "M3WE-output".into()
        } else if job.format.movie() {
            format!("movie.{}", job.format.ext())
        } else {
            format!("frame-{:06}.{}", self.frame, job.format.ext())
        }
    }
    pub(crate) fn bake_interval(&self) -> (u32, u32) {
        self.freeze_range
            .or_else(|| self.cache.frozen())
            .unwrap_or((self.start, self.last))
    }
    pub(crate) fn thaw_target(&self) -> Option<ThawRequest> {
        self.cache.frozen().map(|range| ThawRequest {
            document: self.mcp_id,
            version: self.version,
            range,
        })
    }
    fn confirm_thaw(&mut self, request: Option<ThawRequest>) -> Result<()> {
        ensure!(
            request.is_some() && request == self.thaw_target(),
            "物理固定の状態が変わりました。再度確認してください"
        );
        self.cache.thaw();
        self.freeze_range = None;
        self.mark();
        Ok(())
    }
    pub(crate) fn parse_seed(&self, text: &str) -> Result<i32> {
        text.trim().parse::<i32>().map_err(|_| {
            anyhow::anyhow!(if self.english_ui {
                "Enter a whole number from -2147483648 to 2147483647 for the seed."
            } else {
                "シード値は -2147483648 ～ 2147483647 の整数で入力してください"
            })
        })
    }
    pub(crate) fn apply_seed_text(&mut self, text: &str) -> Result<()> {
        let seed = self.parse_seed(text)?;
        self.edit_physics(|opt| opt.seed = seed);
        Ok(())
    }
    pub(crate) fn bake_interval_checked(&self) -> Result<(u32, u32)> {
        self.check_bake_bounds(self.bake_interval())
    }
    fn check_bake_bounds(&self, (lo, hi): (u32, u32)) -> Result<(u32, u32)> {
        let limit = self.scene.end.min(1_000_000);
        ensure!(lo <= limit && hi <= limit, "{}", if self.english_ui {
            format!("Use frames from 0 to {limit} F")
        } else {
            format!("固定範囲は 0 ～ {limit} F で指定してください")
        });
        ensure!(lo <= hi, "{}", if self.english_ui {
            format!("Start ({lo} F) is after end ({hi} F)")
        } else {
            format!("開始の {lo} F が終了の {hi} F より後です")
        });
        Ok((lo, hi))
    }
    pub(crate) fn set_bake_frame(&mut self, start: bool, n: f32) -> Result<()> {
        let limit = self.scene.end.min(1_000_000);
        ensure!(
            n.fract() == 0. && (0. ..=limit as f32).contains(&n),
            "固定範囲には 0 ～ {limit} F の整数を指定してください"
        );
        // Let the user edit either endpoint first, even if an intermediate
        // value crosses the other endpoint. Validate the pair before baking.
        let (lo, hi) = self.bake_interval();
        self.freeze_range = Some(if start {
            (n as u32, hi)
        } else {
            (lo, n as u32)
        });
        Ok(())
    }
    pub fn setting(&self, p: Param) -> f32 {
        match p {
            Param::Lyric(field) => self.lyric_value(field),
            Param::Expression(field) => self.expression_value(field),
            Param::ClipValue(field) => self.clip_state.draft.as_ref()
                .map_or(0., |clip| clip.field_value(field)),
            Param::Start => self.start as f32,
            Param::Playback(start) => if start { self.start as f32 } else { self.last as f32 },
            Param::End => self.last as f32,
            Param::LyricEnd => self.last.saturating_sub(1) as f32,
            Param::LyricSpan => self.last.saturating_sub(self.start) as f32,
            Param::KeyTime => self.sheet_limits().map_or(0., |(first, _)| first as f32),
            Param::KeyValue => self.key_value_for_input(),
            Param::FreezeStart => self.bake_interval().0 as f32,
            Param::FreezeEnd => self.bake_interval().1 as f32,
            Param::Outline(actor, field) => self.outline_value(actor, field),
            Param::EaseCoordinate(index) => self.ease_coordinate(index),
            Param::Length => self.scene.end as f32,
            Param::Gravity => self.panel_gravity().acceleration,
            Param::ShadowRange => self.panel_shadow_range(),
            Param::ShadowFrame(_, frame) => frame as f32,
            Param::LightByte(channel) => self.light_rgb()[channel] as f32,
            Param::Direction(i) => self.panel_gravity().direction[i],
            Param::Force(field) => field.value(self),
            Param::Noise => self.panel_gravity().noise_strength,
            Param::Width => {
                (if self.output.width > 0 {
                    self.output.width
                } else {
                    self.scene.width
                }) as f32
            }
            Param::Height => {
                (if self.output.height > 0 {
                    self.output.height
                } else {
                    self.scene.height
                }) as f32
            }
            Param::Bitrate => self.output.bitrate as f32,
            Param::Split => self.output.avi_limit as f32,
            Param::AudioOffset => self.output.offset as f32,
            Param::PlateOffset => self.output.plate_offset as f32,
            Param::BackdropPercent { still, vertical } => {
                let pixels = if still {
                    self.output.still_plate.as_ref().map_or(0, |v| if vertical { v.y } else { v.x })
                } else if vertical {
                    self.output.plate_y
                } else {
                    self.output.plate_x
                };
                pixels as f32 * 100. / self.backdrop_basis(vertical) as f32
            }
            Param::PlateX => self.output.plate_x as f32,
            Param::PlateY => self.output.plate_y as f32,
            Param::PlateScale => self.output.plate_scale * 100.,
            Param::PlateAlpha => self.output.plate_opacity * 100.,
            Param::GroundBrightness => self.preview_style().ground_brightness,
            Param::GroundOpacity => self.preview_style().ground_opacity * 100.,
            Param::StillX | Param::StillY | Param::StillScale | Param::StillAlpha => {
                self.output.still_plate.as_ref().map_or(0., |v| match p {
                    Param::StillX => v.x as f32,
                    Param::StillY => v.y as f32,
                    Param::StillScale => v.scale * 100.,
                    _ => v.opacity * 100.,
                })
            }
            _ => 0.,
        }
    }
}

// Parse as an integer before converting to the parameter API's f32. A cast
// from f32 alone would silently accept fractional and negative positions.
pub(crate) fn frame_in_range(text: &str, limit: u32, en: bool) -> Result<u32, String> {
    let whole = match text.split_once('.') {
        Some((n, decimals)) if decimals.bytes().all(|b| b == b'0') => n,
        _ => text,
    };
    whole.parse::<u32>().ok().filter(|&v| v <= limit).ok_or_else(|| if en {
        format!("Enter a whole frame from 0 to {limit} F")
    } else {
        format!("0 ～ {limit} F の整数で指定してください")
    })
}

#[cfg(test)]
mod light_tests {
    use super::{Document, LightPreset, Target};
    use crate::{motion::LightKey, scene};
    use glam::Vec3;

    #[test]
    fn light_byte_entry_keeps_other_components_and_native_precision() -> anyhow::Result<()> {
        let mut scene = scene::blank();
        scene.end = 30;
        let direction = Vec3::new(-1.25, -0.6, 0.45);
        scene.lights = vec![
            LightKey { frame: 0, direction, color: Vec3::new(0.125, 0.25, 0.625) },
            LightKey { frame: 30, direction, color: Vec3::new(0.25, 0.75, 1.) },
        ];
        let mut d = Document::new(scene, None);
        d.choose(Target::Light);
        d.seek(15);
        let original = d.scene.lights.clone();
        assert_eq!(d.light_rgb(), [48, 128, 207]);
        d.set_light_byte(1, 42.5)?;
        assert_eq!(d.axis, 4);
        assert_eq!(d.light_rgb(), [48, 42, 207]);
        assert_eq!(d.scene.lights[1].color, Vec3::new(0.1875, 42. / 255., 0.8125));
        assert_eq!(d.scene.lights[1].direction, direction);
        d.history(false);
        assert_eq!(d.scene.lights, original);
        d.set_light_byte(0, 300.)?;
        d.set_light_byte(2, -3.)?;
        assert_eq!(d.light_rgb(), [255, 128, 0]);
        Ok(())
    }

    #[test]
    fn light_presets_preserve_rgb_and_reset_in_one_edit() {
        let mut scene = scene::blank();
        scene.end = 30;
        scene.lights = vec![
            LightKey {
                frame: 0,
                direction: -Vec3::Y,
                color: Vec3::new(0.25, 0.5, 0.75),
            },
            LightKey {
                frame: 30,
                direction: Vec3::Z,
                color: Vec3::new(0.75, 0., 1.),
            },
        ];
        let mut d = Document::new(scene, None);
        d.choose(Target::Light);
        d.seek(15);
        let original = d.scene.lights.clone();
        let color = Vec3::new(0.5, 0.25, 0.875);
        for (p, expected) in [
            (LightPreset::UpperRight, Vec3::new(-0.7, -1., 0.6)),
            (LightPreset::UpperLeft, Vec3::new(0.7, -1., 0.6)),
            (LightPreset::Top, -Vec3::Y),
            (LightPreset::Front, Vec3::Z),
            (LightPreset::Backlight, Vec3::new(0., -0.4, -1.)),
        ] {
            d.key_light_preset(p);
            assert_eq!(d.scene.lights.len(), 3);
            assert_eq!(d.scene.lights[1].frame, 15);
            assert_eq!(d.scene.lights[1].direction, expected);
            assert_eq!(d.scene.lights[1].color, color);
            assert_eq!(d.sel, crate::edit::Selection::from([15]));
        }
        let prior = d.scene.lights.clone();
        d.key_light_preset(LightPreset::Reset);
        assert_eq!(d.scene.lights[1].color, Vec3::splat(0.602));
        assert_eq!(d.scene.lights[1].direction, Vec3::new(-0.5, -1., 0.5));
        assert_eq!(d.undo.len(), 6);
        d.history(false);
        assert_eq!(d.scene.lights, prior);
        for _ in 0..5 {
            d.history(false);
        }
        assert_eq!(d.scene.lights, original);
    }
}

#[cfg(test)]
mod physics_entry_tests {
    use crate::{
        edit::Document,
        model::{Body, Bone, Model},
        motion::{Actor, Motion},
        scene,
    };
    use anyhow::Result;
    use glam::Vec3;

    #[test]
    fn physics_entry_seed_preserves_signed_integer_precision() -> Result<()> {
        let mut d = Document::new(scene::blank(), None);
        for seed in [i32::MIN, -16_777_217, 0, 16_777_217, i32::MAX] {
            d.apply_seed_text(&seed.to_string())?;
            assert_eq!(d.physics.seed, seed);
        }
        let version = d.version;
        for text in ["", "1.5", "3e4", "123abc", "-2147483649", "2147483648"] {
            assert!(d.apply_seed_text(text).is_err());
            assert_eq!(d.physics.seed, i32::MAX);
            assert_eq!(d.version, version);
        }
        Ok(())
    }

    #[test]
    fn physics_entry_only_thaws_the_confirmed_bake() -> Result<()> {
        let mut s = scene::blank();
        let point = Vec3::Y * 6.;
        let mut model = Model::default();
        model.bones.push(Bone {
            name: "髪".into(),
            pos: point,
            ..Default::default()
        });
        model.bodies.push(Body {
            bone: Some(0),
            position: point,
            size: Vec3::splat(0.1),
            mass: 1.,
            mode: 1,
            ..Default::default()
        });
        model.hierarchy.push(0);
        model.deform_order.push(0);
        s.actors.push(Actor {
            model,
            motion: Motion::default(),
            accessory: vec![],
        });
        let mut d = Document::new(s, None);
        d.cache.freeze(&d.scene, 0, 1, d.version, &d.physics)?;
        let request = d.thaw_target();
        assert!(d.confirm_thaw(None).is_err());
        assert_eq!(d.cache.frozen(), Some((0, 1)));
        d.mark();
        assert!(d.confirm_thaw(request).is_err());
        assert_eq!(d.cache.frozen(), Some((0, 1)));
        d.confirm_thaw(d.thaw_target())?;
        assert_eq!(d.cache.frozen(), None);
        Ok(())
    }
}
