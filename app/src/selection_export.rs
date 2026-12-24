//! Review a VMD selection before choosing a destination. Keep source times
//! until the existing camera and model exporters evaluate their tracks.
use super::{Document, Target};
use crate::{edit::Selection, track::Channel};
use crate::sheet::Mode;
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    pub count: usize,
    pub first: u32,
    pub last: u32,
}
impl Span {
    // The live inspector only needs the first match. A review needs the
    // complete intersection, without copying any motion or interpolation data.
    pub(super) fn track(d: &Document, t: &Target, frames: &Selection, limit: usize) -> Self {
        fn read<K: Channel>(keys: &[K], frames: &Selection, limit: usize) -> Span {
            let mut span = Span::default();
            for key in super::selected_row(keys, frames, K::frame).take(limit) {
                span.add(key.frame(), key.frame(), 1);
            }
            span
        }
        match t {
            Target::Camera => read(&d.scene.camera, frames, limit),
            Target::Light => read(&d.scene.lights, frames, limit),
            Target::Accessory(i) | Target::Bone(i, _) | Target::Face(i, _) if *i == d.actor => {
                let Some(a) = d.scene.actors.get(*i) else { return Self::default() };
                match t {
                    Target::Accessory(_) => read(&a.accessory, frames, limit),
                    Target::Bone(_, name) => a.motion.bones.get(name)
                        .map_or_else(Self::default, |keys| read(keys, frames, limit)),
                    Target::Face(_, name) => a.motion.faces.get(name)
                        .map_or_else(Self::default, |keys| read(keys, frames, limit)),
                    _ => unreachable!(),
                }
            }
            _ => Self::default(),
        }
    }
    fn add(&mut self, first: u32, last: u32, count: usize) {
        self.first = if self.count == 0 { first } else { self.first.min(first) };
        self.last = self.last.max(last);
        self.count += count;
    }
    pub fn label(self, rebase: bool) -> String {
        let origin = if rebase { self.first } else { 0 };
        if self.first == self.last {
            format!("{} F", self.first - origin)
        } else {
            format!("{} – {} F", self.first - origin, self.last - origin)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Camera(bool),
    Rebase(bool),
    LocalCamera(bool),
    IncludeIk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Review {
    pub model: Span,
    pub scene: Span,
    pub name: String,
    pub camera: bool,
    pub rebase: bool,
    pub camera_keys: usize,
    pub has_follow: bool,
    pub local_camera: bool,
    pub include_ik: bool,
    pub extra_ik: BTreeSet<String>,
    pub skipped: usize,
    pub unavailable: usize,
    pub has_parents: bool,
    pub omitted_ik: bool,
    source: SelectionSource,
}

// Selection changes do not bump the document revision. Keep only channel
// identities and selected times while a modal file picker is outstanding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SelectionSource {
    keys: crate::sheet::Group,
    switches: crate::edit::Selection,
    shadows: crate::edit::Selection,
    actor: usize,
    version: u64,
}
impl SelectionSource {
    pub fn capture(d: &Document) -> Self {
        Self {
            keys: match d.timeline.mode {
                Mode::Controls | Mode::Expressions | Mode::Clips => Default::default(),
                _ => d.current_keys(),
            },
            switches: d.selected_transfer_events(false),
            shadows: d.selected_transfer_events(true),
            actor: d.actor,
            version: d.version,
        }
    }
    pub fn matches(&self, d: &Document) -> bool {
        self.version == d.version && self.actor == d.actor
            && d.transfer_event_times(false).map_or(self.switches.is_empty(), |v| v == &self.switches)
            && d.transfer_event_times(true).map_or(self.shadows.is_empty(), |v| v == &self.shadows)
            && match d.timeline.mode {
                Mode::Overview => d.timeline.group == self.keys,
                Mode::Controls | Mode::Expressions | Mode::Clips => self.keys.is_empty(),
                _ if d.sel.is_empty() => self.keys.is_empty(),
                _ => self.keys.len() == 1 && self.keys.get(&d.target) == Some(&d.sel),
            }
    }
}
impl Review {
    pub(crate) fn settings(&self, d: &Document) -> (bool, bool, bool) {
        let unassigned = if !self.camera && !self.extra_ik.is_empty() {
            self.include_ik
        } else {
            d.transfer.unassigned
        };
        (self.camera, self.rebase, unassigned)
    }

    // The transfer panel already shows the target and timing controls.
    // A camera choice only applies to the current export, never to model keys.
    pub fn camera_choice(&self) -> Option<bool> {
        (self.camera && self.has_follow).then_some(self.local_camera)
    }

    pub fn from_panel(d: &Document) -> Result<Self> {
        let mut r = Self::open(d)?;
        r.choose(Choice::Camera(d.transfer.camera));
        r.rebase = d.transfer.rebase;
        r.include_ik &= d.transfer.unassigned;
        Ok(r)
    }
    pub fn needs_ik_notice(&self, d: &Document) -> bool {
        !self.camera && d.transfer.unassigned && self.omitted_ik
    }
    pub fn matches_selection(&self, d: &Document) -> bool {
        self.source.matches(d)
    }
    pub fn open(d: &Document) -> Result<Self> {
        let source = SelectionSource::capture(d);
        let actor = d.scene.actors.get(d.actor);
        let mut model = Span::default();
        let mut scene = Span::default();
        let mut camera_keys = 0;
        let mut has_follow = false;
        let mut extra_ik = BTreeSet::new();
        let mut has_parents = false;
        let mut omitted_ik = false;
        let mut unavailable = 0;
        for (target, frames) in &source.keys {
            if *target == Target::Wind { continue; }
            let row = if matches!(target, Target::Camera) {
                let mut row = Span::default();
                for key in super::selected_row(&d.scene.camera, frames, |k| k.frame) {
                    row.add(key.frame, key.frame, 1);
                    has_follow |= crate::parenting::hooked(key);
                }
                camera_keys = row.count;
                row
            } else {
                Span::track(d, target, frames, usize::MAX)
            };
            if let Target::Accessory(i) = target && *i == d.actor && let Some(a) = actor {
                has_parents |= super::selected_row(&a.accessory, frames, |k| k.frame).any(|k| k.parent.is_some());
            }
            unavailable += frames.len() - row.count;
            if row.count > 0 {
                let span = if matches!(target, Target::Camera | Target::Light) {
                    &mut scene
                } else {
                    &mut model
                };
                span.add(row.first, row.last, row.count);
            }
        }
        let mut missing_shadows = source.shadows.len();
        for key in super::selected_row(&d.scene.shadows, &source.shadows, |k| k.frame) {
            scene.add(key.frame, key.frame, 1);
            missing_shadows -= 1;
        }
        unavailable += missing_shadows;
        let mut missing_switches = source.switches.len();
        if let Some(a) = actor && d.has_selected_event(false) {
            let known = a.model.iks.iter()
                .filter_map(|i| a.model.bones.get(i.target))
                .map(|b| &b.name)
                .collect::<BTreeSet<_>>();
            for key in super::selected_row(&a.motion.switches, &source.switches, |k| k.frame) {
                missing_switches -= 1;
                if key.parent_only { continue; }
                model.add(key.frame, key.frame, 1);
                has_parents |= key.parents.is_some();
                extra_ik.extend(key.ik.keys().filter(|n| !known.contains(*n)).cloned());
            }
            if !extra_ik.is_empty() {
                let names = crate::motion::VmdNames::new(&a.model);
                let total = extra_ik.len();
                extra_ik.retain(|name| names.can_export_extra_ik(name));
                omitted_ik = total != extra_ik.len();
            }
        }
        ensure!(model.count + scene.count > 0, "{}", if d.english_ui {
            "Select VMD keys. Wind, gravity and external parents stay in the scene."
        } else { "VMD に保存するキーを選択してください。風・重力・外部親はシーンにのみ保存されます" });
        Ok(Self {
            model,
            scene,
            source,
            has_parents,
            omitted_ik,
            name: actor.map(|a| a.model.name.clone()).unwrap_or_default(),
            camera: model.count == 0,
            rebase: true,
            camera_keys,
            has_follow,
            local_camera: d.follow.vmd_local,
            include_ik: !extra_ik.is_empty(),
            extra_ik,
            unavailable: unavailable + missing_switches,
            skipped: d.time_field_count().saturating_sub(model.count + scene.count),
        })
    }
    pub fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Camera(true) if self.scene.count != 0 => self.camera = true,
            Choice::Camera(false) if self.model.count != 0 => self.camera = false,
            Choice::Rebase(value) => self.rebase = value,
            Choice::LocalCamera(value) if self.camera && self.has_follow => self.local_camera = value,
            Choice::IncludeIk if !self.camera && !self.extra_ik.is_empty() => self.include_ik = !self.include_ik,
            _ => {}
        }
    }
    pub fn span(&self) -> Span {
        if self.camera { self.scene } else { self.model }
    }
}
