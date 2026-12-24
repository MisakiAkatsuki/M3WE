//! World-space force editor. Only the gizmo is camera-relative. Drags stage
//! a vector until release so a long physics simulation is not restarted per pixel.
use super::*;
use crate::edit::Document;
use anyhow::{Result, ensure};
use glam::{Quat, Vec2, Vec3};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Wind,
    Gravity,
    Light,
}
use Kind::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    WindAxis(usize),
    Power,
    Variation,
    Spread,
    Angle(Kind, bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operation {
    Flip(Kind),
    Exclude(Kind, Option<usize>),
    View,
    Turn,
    Reset,
    WindKey(bool),
    Gust,
    Graph,
    Begin(Kind, Handle, Vec2, bool),
    Axis(Kind, Vec3),
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Handle {
    Dial(Vec2, bool),
    Slider(f32, f32),
    Arrow(Gizmo, bool),
    Orbit(Vec3),
}

fn direction(d: &Document, kind: Kind) -> Vec3 {
    match kind {
        Wind => d.wind_at(d.frame).direction,
        Gravity => d.panel_gravity().direction,
        Light => {
            d.scene
                .light_at(d.scene.rig.light, d.frame as f32)
                .direction
        }
    }
}

fn power(d: &Document, kind: Kind) -> f32 {
    match kind {
        Wind => d.wind_at(d.frame).strength,
        Gravity => d.panel_gravity().acceleration,
        Light => 0.,
    }
}

fn angles(v: Vec3, fallback: f32) -> (f32, f32) {
    let span = v.x.hypot(v.z);
    (
        if span < 1e-6 {
            fallback
        } else {
            v.z.atan2(v.x).to_degrees()
        },
        v.y.atan2(span).to_degrees(),
    )
}

impl Field {
    pub(crate) fn value(self, d: &Document) -> f32 {
        match self {
            Self::WindAxis(i) => direction(d, Wind)[i],
            Self::Power => power(d, Wind),
            Self::Variation => d.physics.forces.variation,
            Self::Spread => d.physics.forces.spread,
            Self::Angle(kind, vertical) => {
                let (a, b) = angles(direction(d, kind), 0.);
                if vertical { b } else { a }
            }
        }
    }
}

impl Document {
    pub(crate) fn wind_at(&self, frame: u32) -> crate::physics::WindKey {
        crate::physics::WindKey::at(&self.scene.wind, frame as f32, self.physics.forces.wind)
    }
    pub(crate) fn wind_edit(
        &mut self,
        keys: impl IntoIterator<Item = crate::physics::WindKey>,
        remove: Option<u32>,
    ) {
        let before = self.snapshot_tracks([&Target::Wind]);
        if let Some(f) = remove {
            self.scene.wind.retain(|k| k.frame != f);
            if let Some(selection) = self.timeline.group.get_mut(&Target::Wind) {
                selection.remove(&f);
                if selection.is_empty() {
                    self.timeline.group.remove(&Target::Wind);
                }
            }
        } else {
            if self.scene.wind.is_empty() && self.frame != 0 {
                self.scene.wind.push(self.physics.forces.wind);
            }
            for key in keys {
                key.put(&mut self.scene.wind);
                self.extend(key.frame);
            }
        }
        if self.target == Target::Wind {
            self.sel = if remove.is_some() {
                Default::default()
            } else {
                [self.frame].into()
            };
            if self.timeline.mode == crate::sheet::Mode::Overview {
                self.timeline.group = if self.sel.is_empty() {
                    Default::default()
                } else {
                    [(Target::Wind, self.sel.clone())].into()
                };
            }
        }
        self.commit_keys(before);
    }
    pub(crate) fn edit_wind(&mut self, register: bool, edit: impl FnOnce(&mut crate::physics::WindKey)) {
        let mut w = self.wind_at(self.frame);
        edit(&mut w);
        if register || !self.scene.wind.is_empty() {
            if !self.scene.wind.contains(&w) {
                self.wind_edit([w], None);
            }
        } else {
            w.frame = 0;
            self.edit_physics(|o| o.forces.wind = w);
        }
    }
    pub(crate) fn wind_gust(&mut self) -> Result<()> {
        let at = self.frame;
        ensure!(at <= 1_000_000 - 45, "突風には 45 F 必要です");
        let end = at + 45;
        ensure!(
            !self
                .scene
                .wind
                .iter()
                .any(|k| at < k.frame && k.frame < end),
            "途中に風のキーがあります。45 F 空いている位置を選んでください"
        );
        let start = self.wind_at(at);
        let mut peak = self.wind_at(at + 12);
        let tail = self.wind_at(end);
        ensure!(peak.strength < 100., "風が最大です。強さを下げてください");
        peak.strength = (peak.strength + 60.).min(100.);
        self.wind_edit([start, peak, tail], None);
        Ok(())
    }
    pub(crate) fn set_world_direction(&mut self, kind: Kind, v: Vec3) {
        if direction(self, kind) == v {
            return;
        }
        match kind {
            Gravity => self.edit_panel_gravity(|g| g.direction = v),
            Wind => self.edit_wind(false, |w| w.direction = v),
            Light
                if self.target == Target::Light
                    && self.scene.rig.kind() == crate::rig::Kind::Directional =>
            {
                self.key_light_direction(v, false)
            }
            Light => {}
        }
    }
    pub(crate) fn exclude_force(&mut self, kind: Kind, i: Option<usize>) -> Result<()> {
        let id = if let Some(i) = i {
            Some(
                self.scene
                    .actors
                    .get(i)
                    .and_then(|a| a.model.actor_guid.clone())
                    .ok_or_else(|| anyhow::anyhow!("モデルの識別情報がありません"))?,
            )
        } else {
            None
        };
        self.edit_physics(|o| {
            let ids = if kind == Wind {
                &mut o.forces.wind_excluded
            } else {
                &mut o.forces.gravity_excluded
            };
            if let Some(id) = id {
                if !ids.remove(&id) {
                    ids.insert(id);
                }
            } else {
                ids.clear()
            }
        });
        Ok(())
    }
}

// Orthographic overlay, locked to the work camera basis, independent of zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gizmo {
    pub mid: Vec2,
    pub scale: f32,
    pub camera: Quat,
}
