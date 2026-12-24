//! Per-instance draw settings. Editing a shot must not mutate the model's
//! materials or overwrite material morphs sampled at the current frame.
use crate::{edit::Document, render::SurfaceOptions};

pub(crate) type SurfaceEdit = (usize, SurfaceOptions, SurfaceOptions);

pub(crate) struct OrderDraft {
    owner: u64,
    version: u64,
    selected: usize,
    original: [Vec<usize>; 2],
    // Both drafts are fully expanded, even when the project stores an
    // empty vector to mean the original file order.
    working: [Vec<usize>; 2],
}

impl OrderDraft {
    fn select(&mut self, models: bool, actor: usize) {
        let order = &self.working[usize::from(models)];
        if order.contains(&actor) {
            self.selected = actor;
        } else if let Some(first) = order.first() {
            self.selected = *first;
        }
    }

    fn current(&self, doc: &Document) -> bool {
        self.owner == doc.mcp_id
            && self.version == doc.version
            && self.working[0].len() == doc.scene.actors.len()
            && self.original[0] == doc.scene.draw_order
            && self.original[1] == doc.scene.calculation_order
    }
}

fn is_pmd(actor: &crate::motion::Actor) -> bool {
    actor.accessory.is_empty()
        && !actor.model.pmx
        && actor
            .model
            .path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pmd"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutlineField {
    Width,
    Red,
    Green,
    Blue,
}

impl OutlineField {
    fn shift(self) -> Option<u32> {
        match self {
            Self::Width => None,
            Self::Red => Some(16),
            Self::Green => Some(8),
            Self::Blue => Some(0),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OutlineDrag {
    document: u64,
    actor: usize,
    before: SurfaceOptions,
    left: f32,
    width: f32,
}

fn slider_value(left: f32, width: f32, x: f32) -> f32 {
    4. * ((x - left) / width.max(1.)).clamp(0., 1.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineMode {
    Off,
    Material,
    All,
}

impl OutlineMode {
    fn current(options: SurfaceOptions) -> Self {
        match (options.edges, options.all_edges) {
            (false, _) => Self::Off,
            (true, false) => Self::Material,
            (true, true) => Self::All,
        }
    }

    fn apply(self, options: &mut SurfaceOptions) {
        options.edges = self != Self::Off;
        if options.edges {
            options.all_edges = self == Self::All;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SurfaceAction {
    ShowOrder(bool),
    EditOrder(bool),
    BeginOrder,
    SelectOrder(usize),
    ApplyOrder,
    CancelOrder,
    Move(bool, usize, i32),
    ResetOrder(bool),
    Outline(OutlineMode),
    DragWidth(f32, f32, f32),
    Width(i16),
    DefaultWidth,
    Color(Option<u32>),
    ApplyPmdColor,
    Channel(u32, i16),
    Textures,
    Highlights,
    Toon(bool),
    Sphere,
    Additive(bool),
    Reset,
}

impl Document {
    pub(crate) fn model_surface(&self, index: usize) -> SurfaceOptions {
        self.output
            .surfaces
            .iter()
            .find(|v| v.0 == index)
            .map(|v| v.1)
            .unwrap_or_else(|| self.surface_defaults(index))
    }
    pub(crate) fn surface_defaults(&self, index: usize) -> SurfaceOptions {
        SurfaceOptions::for_actor(
            self.scene
                .actors
                .get(index)
                .is_some_and(|a| !a.accessory.is_empty() || a.model.bones.is_empty()),
        )
    }
    fn replace_surface(&mut self, index: usize, options: SurfaceOptions) {
        self.output.surfaces.retain(|v| v.0 != index);
        if options != self.surface_defaults(index) {
            self.output.surfaces.push((index, options));
        }
    }
    pub(crate) fn outline_color(&self, index: usize, surface: SurfaceOptions) -> u32 {
        if let Some(rgb) = surface.line_color {
            return rgb & 0xffffff;
        }
        let Some(material) = self.scene.actors.get(index).and_then(|a| {
            a.model
                .materials
                .iter()
                .find(|m| m.edge && m.edge_color.w > 0.)
        }) else {
            return 0;
        };
        let channel = |v: f32| (v * 255.).round().clamp(0., 255.) as u32;
        let color = material.edge_color;
        channel(color.x) << 16 | channel(color.y) << 8 | channel(color.z)
    }
    pub(crate) fn pmd_group_color(&self) -> Option<u32> {
        let i = self.actor;
        if !is_pmd(self.scene.actors.get(i)?)
            || !self
                .scene
                .actors
                .iter()
                .enumerate()
                .any(|(j, a)| j != i && is_pmd(a))
        {
            return None;
        }
        Some(self.outline_color(i, self.model_surface(i)))
    }
    fn pmd_color_changes(&self, rgb: u32) -> impl Iterator<Item = SurfaceEdit> + '_ {
        self.scene
            .actors
            .iter()
            .enumerate()
            .filter_map(move |(i, a)| {
                if !is_pmd(a) {
                    return None;
                }
                let prior = self.model_surface(i);
                // PMM represents a PMD without a color override as black.
                if prior.line_color.unwrap_or(0) == rgb {
                    return None;
                }
                let next = SurfaceOptions {
                    line_color: Some(rgb),
                    ..prior
                };
                Some((i, prior, next))
            })
    }
    pub(crate) fn apply_pmd_color(&mut self) {
        if let Some(rgb) = self.pmd_group_color() {
            let changes = self.pmd_color_changes(rgb).collect();
            self.commit_surfaces(changes);
        }
    }
    pub(crate) fn commit_surface(&mut self, actor: usize, before: SurfaceOptions, next: SurfaceOptions) {
        if before != next {
            self.commit_surfaces(vec![(actor, before, next)]);
        }
    }
    fn commit_surfaces(&mut self, changes: Vec<SurfaceEdit>) {
        if changes.is_empty() {
            return;
        }
        let edit = self.snapshot();
        for &(i, _, next) in &changes {
            self.replace_surface(i, next);
        }
        self.commit(edit);
        self.surface_edits.insert(self.changed, changes);
        while self.surface_edits.len() > crate::edit::HISTORY_LIMIT {
            self.surface_edits.pop_first();
        }
    }
    pub(crate) fn outline_value(&self, actor: usize, field: OutlineField) -> f32 {
        let options = self.model_surface(actor);
        if let Some(shift) = field.shift() {
            ((self.outline_color(actor, options) >> shift) & 255) as f32
        } else {
            options.width
        }
    }
    pub(crate) fn set_outline_value(
        &mut self,
        actor: usize,
        field: OutlineField,
        value: f32,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            actor == self.actor && actor < self.scene.actors.len(),
            "対象のモデルを選択し直してください"
        );
        anyhow::ensure!(value.is_finite(), "有限の数値を入力してください");
        let before = self.model_surface(actor);
        let mut next = before;
        if let Some(shift) = field.shift() {
            let rgb = self.outline_color(actor, before);
            let byte = value.round_ties_even().clamp(0., 255.) as u32;
            next.line_color = Some((rgb & !(255 << shift)) | (byte << shift));
        } else {
            next.width = value.clamp(0., 100.);
        }
        self.commit_surface(actor, before, next);
        Ok(())
    }
    pub(crate) fn surface_history(&mut self, id: u64, redo: bool) {
        if let Some(changes) = self.surface_edits.get(&id).cloned() {
            for (i, before, after) in changes {
                self.replace_surface(i, if redo { after } else { before });
            }
        }
    }
    pub(crate) fn actor_order(&self, models: bool) -> Vec<usize> {
        let order = if models {
            &self.scene.calculation_order
        } else {
            &self.scene.draw_order
        };
        let mut ids = crate::parenting::priority_order(self.scene.actors.len(), order);
        if models {
            ids.retain(|&i| self.scene.actors[i].accessory.is_empty());
        }
        ids
    }
    pub(super) fn order_selection(&self) -> usize {
        self.order_draft.as_ref().map_or(self.actor, |draft| draft.selected)
    }
    // Opening the other list from the menu must keep any staged edits.
    fn open_order_editor(&mut self, models: bool) {
        if self.order_draft.is_none() {
            if self.scene.actors.iter().filter(|a| !models || a.accessory.is_empty()).nth(1).is_none() {
                return;
            }
            self.begin_order();
        }
        if let Some(draft) = self.order_draft.as_mut() {
            draft.select(models, draft.selected);
        }
    }
    fn begin_order(&mut self) {
        self.order_draft = Some(OrderDraft {
            owner: self.mcp_id,
            version: self.version,
            selected: self.actor,
            original: [
                self.scene.draw_order.clone(),
                self.scene.calculation_order.clone(),
            ],
            working: [self.actor_order(false), self.actor_order(true)],
        });
    }
    fn order_conflict(&self) -> bool {
        self.order_draft
            .as_ref()
            .is_some_and(|draft| !draft.current(self))
    }
    fn finish_order(&mut self, apply: bool) {
        if apply && self.order_conflict() {
            return;
        }
        let draft = self.order_draft.take();
        if apply && let Some(draft) = draft {
            let [draw, calculation] = draft.working;
            self.commit_orders([(false, draw), (true, calculation)]);
        }
    }
    pub(crate) fn change_order(&mut self, models: bool, movement: Option<(usize, i32)>) {
        if self.order_conflict() {
            return;
        }
        let mut order = if let Some(draft) = &self.order_draft {
            draft.working[usize::from(models)].clone()
        } else {
            self.actor_order(models)
        };
        if let Some((actor, step)) = movement {
            let Some(old) = order.iter().position(|&i| i == actor) else {
                return;
            };
            let new = (old as i64 + i64::from(step)).clamp(0, order.len() as i64 - 1) as usize;
            if old == new {
                return;
            }
            order.remove(old);
            order.insert(new, actor);
        } else {
            order.sort_unstable();
        }
        if let Some(draft) = self.order_draft.as_mut() {
            draft.working[usize::from(models)] = order;
            if let Some((actor, _)) = movement {
                draft.selected = actor;
            }
        } else {
            self.commit_orders([(models, order)]);
        }
    }
    fn commit_orders(&mut self, orders: impl IntoIterator<Item = (bool, Vec<usize>)>) {
        let mut changes = Vec::new();
        for (models, mut order) in orders {
            if order == self.actor_order(models) {
                continue;
            }
            if order.windows(2).all(|w| w[0] < w[1]) {
                order.clear();
            }
            changes.push((models, order));
        }
        self.edit_orders(changes);
    }
}

#[cfg(test)]
mod outline_tests {
    use super::{OutlineField, OutlineMode, slider_value};
    use crate::{
        edit::Document,
        model::{Material, Model},
        motion::Actor,
        scene,
    };
    use glam::Vec4;

    #[test]
    fn outline_modes_switch_directly_and_preserve_width_color_and_undo() {
        use OutlineMode::{All, Material as PerMaterial, Off};
        let mut d = Document::new(crate::test_scene::scene(), None);
        let defaults = d.model_surface(0);
        let mut options = defaults;
        options.width = 1.75;
        options.line_color = Some(0x206753);
        All.apply(&mut options);
        d.commit_surface(0, defaults, options);
        let before = options;
        for mode in [Off, PerMaterial, All, Off, All, PerMaterial] {
            let previous = options;
            mode.apply(&mut options);
            d.commit_surface(0, previous, options);
            assert_eq!(OutlineMode::current(d.model_surface(0)), mode);
            assert_eq!((options.width, options.line_color), (1.75, Some(0x206753)));
            let history = d.undo.len();
            mode.apply(&mut options);
            d.commit_surface(0, d.model_surface(0), options);
            assert_eq!(d.undo.len(), history);
        }
        d.history(false);
        assert_eq!(d.model_surface(0), before);
        d.history(true);
        assert_eq!(d.model_surface(0), options);
    }

    #[test]
    fn order_menu_shares_a_draft_and_skips_single_model_edits() {
        let mut scene = scene::blank();
        scene.actors = vec![Actor {
            model: Model::default(),
            motion: Default::default(),
            accessory: vec![],
        }; 3];
        scene.actors[1].accessory.push(Default::default());
        let mut d = Document::new(scene, None);
        d.actor = 1;
        d.open_order_editor(false);
        d.change_order(false, Some((1, -1)));
        d.open_order_editor(true);
        assert_eq!(d.order_selection(), 0);
        d.change_order(true, Some((0, 1)));
        d.open_order_editor(false);
        assert_eq!(d.order_selection(), 0);
        assert_eq!(d.order_draft.as_ref().unwrap().working, [vec![1, 0, 2], vec![2, 0]]);
        assert!(d.undo.is_empty());
        d.finish_order(true);
        assert_eq!(d.undo.len(), 1);
        assert_eq!(d.actor, 1);

        let mut single = Document::new(crate::test_scene::scene(), None);
        single.open_order_editor(true);
        assert!(single.order_draft.is_none());
    }

    #[test]
    fn draft_orders_discard_commit_together_and_reject_stale_edits() {
        let mut scene = scene::blank();
        scene.actors = vec![Actor {
            model: Model::default(),
            motion: Default::default(),
            accessory: vec![],
        }; 3];
        scene.actors[1].accessory.push(Default::default());
        let mut d = Document::new(scene.clone(), None);
        let other = Document::new(scene, None);
        d.actor = 2;
        d.sel.extend([5, 20]);
        let keys = d.sel.clone();
        d.begin_order();
        d.order_draft.as_mut().unwrap().select(false, 1);
        assert_eq!(d.order_selection(), 1);
        d.order_draft.as_mut().unwrap().select(true, 1);
        assert_eq!(d.order_selection(), 0); // Accessory not in the model list.
        d.finish_order(false);
        assert_eq!(d.actor, 2);
        assert_eq!(d.order_selection(), 2);
        assert_eq!(d.sel, keys);
        let draft = |d: &mut Document| {
            d.begin_order();
            d.change_order(false, Some((2, i32::MIN)));
            d.change_order(true, Some((0, 1)));
        };
        draft(&mut d);
        assert!(!d.order_draft.as_ref().unwrap().current(&other));
        assert!(other.order_draft.is_none());
        assert!(d.scene.draw_order.is_empty() && d.scene.calculation_order.is_empty());
        d.finish_order(false);
        assert!(d.order_draft.is_none() && d.undo.is_empty());
        draft(&mut d);
        d.finish_order(true);
        assert_eq!(d.actor, 2);
        assert_eq!(d.sel, keys);
        assert_eq!(d.undo.len(), 1);
        assert_eq!(d.scene.draw_order, [2, 0, 1]);
        assert_eq!(d.scene.calculation_order, [2, 0]);
        d.sel.clear();
        d.sel.insert(31);
        d.history(false);
        assert_eq!(d.sel.iter().copied().collect::<Vec<_>>(), [31]);
        assert_eq!(d.actor, 2);
        assert!(d.scene.draw_order.is_empty() && d.scene.calculation_order.is_empty());
        d.history(true);
        assert_eq!(d.sel.iter().copied().collect::<Vec<_>>(), [31]);
        assert_eq!(d.scene.draw_order, [2, 0, 1]);
        assert_eq!(d.scene.calculation_order, [2, 0]);
        d.begin_order();
        d.change_order(true, None);
        d.mark();
        d.finish_order(true);
        assert!(d.order_conflict());
        assert_eq!(d.scene.calculation_order, [2, 0]);
        d.begin_order();
        d.change_order(false, None);
        d.scene.actors.push(d.scene.actors[0].clone());
        d.finish_order(true);
        assert!(d.order_conflict());
        assert_eq!(d.scene.draw_order, [2, 0, 1]);
        assert_eq!(d.undo.len(), 1);
    }

    #[test]
    fn surface_and_draw_order_follow_their_own_edits_after_playback_preferences() {
        let mut scene = crate::test_scene::scene();
        scene.actors.push(Actor {
            model: Model::default(),
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        let start = d.model_surface(0);
        let mut changed = start;
        changed.width = 3.25;
        d.commit_surface(0, start, changed);
        d.change_order(false, Some((0, 1)));
        let order = d.scene.draw_order.clone();
        assert_eq!(order[0], 1);
        d.pmm_view.move_cursor = !d.pmm_view.move_cursor;
        let cursor = d.pmm_view.move_cursor;
        d.mark();
        let current = d.changed;
        d.history(false);
        assert!(d.scene.draw_order.is_empty());
        assert_eq!(d.model_surface(0), changed);
        d.history(false);
        assert_eq!(d.model_surface(0), start);
        assert!(d.dirty());
        assert_eq!(d.pmm_view.move_cursor, cursor);
        d.history(true);
        d.history(true);
        assert_eq!(d.model_surface(0), changed);
        assert_eq!(d.scene.draw_order, order);
        assert_eq!(d.changed, current);
    }

    #[test]
    fn shared_pmd_outline_only_changes_color_and_undoes_once() {
        let mut scene = scene::blank();
        for (path, pmx) in [
            ("source.PMD", false),
            ("other.pmd", false),
            ("third.pmd", false),
            ("keep.pmx", true),
            ("prop.x", false),
        ] {
            scene.actors.push(Actor {
                model: Model {
                    path: path.into(),
                    pmx,
                    ..Default::default()
                },
                motion: Default::default(),
                accessory: vec![],
            });
        }
        let mut d = Document::new(scene, None);
        d.actor = 0;
        let mut source = d.model_surface(0);
        source.line_color = Some(0x587996);
        d.replace_surface(0, source);
        let mut hidden = d.model_surface(1);
        hidden.edges = false;
        hidden.width = 2.75;
        hidden.line_color = Some(0x382a45);
        d.replace_surface(1, hidden);
        let surfaces = |d: &Document| (0..5).map(|i| d.model_surface(i)).collect::<Vec<_>>();
        let before = surfaces(&d);
        let mut expected = before.clone();
        expected[1].line_color = source.line_color;
        expected[2].line_color = source.line_color;
        d.apply_pmd_color();
        assert_eq!(surfaces(&d), expected);
        d.apply_pmd_color();
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(surfaces(&d), before);
        d.history(true);
        assert_eq!(surfaces(&d), expected);
        d.actor = 3;
        assert_eq!(d.pmd_group_color(), None);
    }

    #[test]
    fn outline_fields_preserve_materials_and_history() -> anyhow::Result<()> {
        let mut scene = scene::blank();
        let color = Vec4::new(1., 0.5, 0., 1.);
        let mut model = Model::default();
        model.materials.push(Material {
            edge: true,
            edge_color: color,
            ..Default::default()
        });
        scene.actors.push(Actor {
            model,
            motion: Default::default(),
            accessory: vec![],
        });
        let mut d = Document::new(scene, None);
        d.actor = 0;
        assert_eq!(slider_value(10., 128., 30.), 0.625);
        assert_eq!(slider_value(10., 128., 145.), 4.);
        d.set_outline_value(0, OutlineField::Width, 0.625)?;
        let initial = d.model_surface(0);
        assert_eq!(initial.width, 0.625);
        assert!(
            d.set_outline_value(0, OutlineField::Width, f32::NAN)
                .is_err()
        );
        assert_eq!(d.model_surface(0), initial);
        d.set_outline_value(0, OutlineField::Blue, 7.)?;
        assert_eq!(d.model_surface(0).line_color, Some(0xff8007));
        assert_eq!(d.scene.actors[0].model.materials[0].edge_color, color);
        let id = d.changed;
        d.surface_history(id, false);
        assert_eq!(d.model_surface(0), initial);
        d.surface_history(id, true);
        assert_eq!(d.outline_value(0, OutlineField::Blue), 7.);
        d.set_outline_value(0, OutlineField::Width, 105.)?;
        assert_eq!(d.model_surface(0).width, 100.);
        Ok(())
    }
}
