//! One editor-wide clipboard. Stored keys are independent of the source tab,
//! and model-specific references are resolved *before* any write.
use super::*;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq,serde::Deserialize)]
#[serde(rename_all="camelCase")]
pub(crate) enum PasteKind {
    Normal,
    Active,
    Mirror,
}

// Resolving a hover or search result must never install a different
// clipboard in the active document. Only an explicit paste installs it.
struct ResolvedPaste {
    forms: Vec<(Target, Keys, Selection)>,
    flags: Group,
    events: control::Events,
}

impl ResolvedPaste {
    fn install(self, d: &mut Document) {
        // A control-only paste must clear stale bone/morph keys and flags too.
        d.timeline.copied = self.forms;
        d.timeline.copied_flags = self.flags;
        d.timeline.controls.copied = self.events;
    }

    fn description(&self, d: &Document, merge: bool) -> Result<String> {
        let en = d.english_ui;
        let at = d.frame;
        let (end, count, overlap) = d.paste_summary_for(at, &self.forms, &self.events)?;
        check_merge_overlap(merge, overlap, en)?;
        let span = if at == end { format!("{at} F") } else { format!("{at} – {end} F") };
        let mut rows = self.forms.iter().map(|(t, _, _)| d.sheet_track_title(t))
            .chain(self.events.keys().map(|lane| lane.label(en).to_owned()));
        let total = self.forms.len() + self.events.len();
        let mut dest = rows.by_ref().take(2).collect::<Vec<_>>().join(if en { ", " } else { "、" });
        if total > 2 {
            let rest = total - 2;
            if en { dest.push_str(&format!(" +{rest}")); } else { dest.push_str(&format!(" ほか{rest}行")); }
        }
        if d.scene.actors.len() > 1 && (self.forms.iter().any(|(t, _, _)| matches!(t, Target::Bone(..) | Target::Face(..)))
            || self.events.contains_key(&control::Lane::Switch(d.actor)))
        {
            dest = format!("#{} {dest}", d.actor + 1);
        }
        let mut message = if en {
            let unit = if count == 1 { "key" } else { "keys" };
            format!("{dest}    {span}    {count} {unit}")
        } else {
            format!("{dest}　{span}　{count} キー")
        };
        if overlap > 0 {
            if en { message.push_str(&format!("    Overwrite {overlap}")); }
            else { message.push_str(&format!("　上書き {overlap}")); }
        }
        Ok(message)
    }
}

pub(super) fn check_merge_overlap(merge: bool, overlap: usize, en: bool) -> Result<()> {
    if merge && overlap != 0 {
        anyhow::bail!(if en { format!("Cannot merge rows over {overlap} existing keys.") }
            else { format!("貼り付け先に {overlap} キーが重なります。複数行の結合では既存キーを上書きできません") });
    }
    Ok(())
}

pub(crate) struct Clipboard {
    doc: u64,
    owner: usize,
    forms: Vec<(Target, Keys, Selection)>,
    original_names: BTreeMap<Target, String>,
    flags: Group,
    controls: Option<control::ControlCopy>,
    locators: BTreeMap<usize, Locator>,
}
struct Locator {
    guid: Option<String>,
    path: PathBuf,
    name: String,
    bones: Vec<String>,
}
impl Clipboard {
    pub(crate) fn studio_copy(d:&mut Document)->Result<Self>{
        let control=d.timeline.mode==Mode::Controls;
        if control{d.control_cmd(&Cmd::Copy)?;}else{d.copy_group()?;}
        Ok(Self::new(d,control))
    }
    pub(crate) fn studio_paste(&self,d:&mut Document,at:u32,kind:PasteKind,preview:bool,replace:bool)->Result<String>{
        ensure!(!d.has_drafts(),"キーを登録するか変更を取り消してください");
        ensure!(at<=1_000_000,"貼り付け先は0〜1000000 Fで指定してください");
        let origin=d.frame;
        d.frame=at;
        let planned=self.plan(d,kind);
        d.frame=origin;
        let (resolved,status)=planned?;
        if !preview{
            if !replace{
                let (_,_,count)=d.paste_summary_for(at,&resolved.forms,&resolved.events)?;
                ensure!(count==0,"貼り付け先に{count}個のキーがあります");
            }
            resolved.install(d);
            d.paste_named(at,replace)?;
        }
        Ok(status)
    }
    pub(super) fn bones_only(&self) -> bool {
        self.controls.is_none() && self.forms.iter().all(|(t, _, _)| matches!(t, Target::Bone(..)))
    }
    pub(super) fn single_channel(&self) -> bool {
        self.forms.len() == 1 && self.controls.is_none()
    }
    fn graph_destination(&self, d: &Document) -> bool {
        self.single_channel()
            && self.doc == d.mcp_id
            && self.owner == d.actor
            && !d.mmd_keys
            && matches!(d.timeline.mode, Mode::Axes | Mode::Graph)
            && matches!((&self.forms[0].0, &d.target),
                (Target::Bone(_,a), Target::Bone(_,b)) | (Target::Face(_,a),Target::Face(_,b)) if a != b)
    }
    // Preserve legacy translation keys on their original channel. A move
    // to another channel must be valid for the destination rig.
    pub(super) fn check_position(d: &Document, dest: &Target, keys: &Keys) -> Result<()> {
        if let (Target::Bone(i, name), Keys::Bone(lane)) = (dest, keys)
            && lane.iter().any(|k| k.pos != glam::Vec3::ZERO)
        {
            let model = &d
                .scene
                .actors
                .get(*i)
                .context("貼り付け先のモデルがありません")?
                .model;
            let bone = model
                .bones
                .iter()
                .find(|b| b.name == *name)
                .context("貼り付け先のボーンがありません")?;
            if !bone.movable {
                if d.english_ui {
                    anyhow::bail!("“{name}” cannot translate. Select a movable bone.");
                }
                anyhow::bail!(
                    "「{name}」は位置を変更できません。移動できるボーンを選択してください"
                );
            }
        }
        Ok(())
    }

    pub(super) fn new(d: &Document, controls: bool) -> Self {
        let mut clip = Self {
            doc: d.mcp_id,
            owner: d.actor,
            original_names: BTreeMap::new(),
            forms: if controls {
                vec![]
            } else {
                d.timeline.copied.clone()
            },
            flags: if controls {
                Group::new()
            } else {
                d.timeline.copied_flags.clone()
            },
            controls: (controls || d.first_copied_event().is_some())
                .then(|| control::ControlCopy::capture(d)),
            locators: BTreeMap::new(),
        };
        let mut referenced = BTreeSet::new();
        if let Some(c) = &clip.controls {
            c.references(&mut referenced);
        }
        for (target, keys, _) in &clip.forms {
            if let Target::Bone(i, name) | Target::Face(i, name) = target
                && let Some(a) = d.scene.actors.get(*i)
            {
                let m = &a.model;
                let names = if matches!(target, Target::Bone(..)) {
                    &m.pmm_bone_names
                } else {
                    &m.pmm_face_names
                };
                for (&j, original) in names {
                    let label = match target {
                        Target::Bone(..) => m.bones.get(j).map(|b| &b.name),
                        _ => m.morphs.get(j).map(|b| &b.name),
                    };
                    if label == Some(name) {
                        clip.original_names.insert(target.clone(), original.clone());
                        break;
                    }
                }
            }
            if let Target::Accessory(i) = target {
                referenced.insert(*i);
            }
            match keys {
                Keys::Camera(v) => {
                    referenced.extend(v.iter().filter_map(|k| k.parent.map(|(i, _)| i)))
                }
                Keys::Accessory(v) => {
                    referenced.extend(v.iter().filter_map(|k| k.parent.map(|(i, _)| i)))
                }
                _ => {}
            }
        }
        for i in referenced {
            if let Some(a) = d.scene.actors.get(i) {
                clip.locators.insert(
                    i,
                    Locator {
                        guid: a.model.actor_guid.clone(),
                        path: a.model.path.clone(),
                        name: a.model.name.clone(),
                        bones: (0..a.model.bones.len())
                            .map(|i| a.model.bone_source(i).to_owned())
                            .collect(),
                    },
                );
            }
        }
        clip
    }
    pub(super) fn same_actor(&self, d: &Document, source: usize, target: usize) -> bool {
        if let Some(id) = self.locators.get(&source).and_then(|src| src.guid.as_ref()) {
            d.scene.actors.get(target).and_then(|a| a.model.actor_guid.as_ref()) == Some(id)
        } else {
            self.doc == d.mcp_id && source == target
        }
    }
    fn slot(&self, d: &Document, id: usize, accessory: bool) -> Result<usize> {
        let src = self
            .locators
            .get(&id)
            .context("コピー元のモデルを確認してください")?;
        if src.guid.is_some() {
            let mut exact = d.scene.actors.iter().enumerate().filter(|(i, a)| {
                !a.accessory.is_empty() == accessory && self.same_actor(d, id, *i)
            });
            if let Some((index, _)) = exact.next() {
                ensure!(exact.next().is_none(), "貼り付け先のモデルIDが重複しています");
                return Ok(index);
            }
        }
        let same = |a: &crate::motion::Actor| {
            if a.accessory.is_empty() == accessory {
                return false;
            }
            if src.path.as_os_str().is_empty() {
                a.model.name == src.name
            } else {
                a.model.path == src.path
            }
        };
        if src.guid.is_none() && self.doc == d.mcp_id && d.scene.actors.get(id).is_some_and(same) {
            return Ok(id);
        }
        // A single copied prop can use the explicitly selected instance
        // when another scene contains multiple copies of the same file.
        if accessory && self.single_channel()
            && let Target::Accessory(i) = d.target
            && d.scene.actors.get(i).is_some_and(same)
        {
            return Ok(i);
        }
        let mut choices = d.scene.actors.iter().enumerate().filter(|(_, a)| same(a));
        let (index, _) = choices
            .next()
            .with_context(|| format!("貼り付け先に「{}」がありません", src.name))?;
        ensure!(
            choices.next().is_none(),
            "貼り付け先に「{}」が複数あります",
            src.name
        );
        Ok(index)
    }
    pub(super) fn bone(
        &self,
        d: &Document,
        source: usize,
        child: usize,
        dest: usize,
    ) -> Result<usize> {
        let name = self
            .locators
            .get(&source)
            .and_then(|a| a.bones.get(child))
            .context("コピー元のボーンがありません")?;
        let actor = d
            .scene
            .actors
            .get(dest)
            .filter(|a| a.accessory.is_empty())
            .context("親子付け先のモデルを確認してください")?;
        ensure!(
            child < actor.model.bones.len() && actor.model.bone_source(child) == name,
            "貼り付け先のボーン番号と名前が一致しません   {child}「{name}」"
        );
        Ok(child)
    }
    pub(super) fn parent(
        &self, d: &Document, p: &mut Option<(usize, usize)>, frame: u32,
    ) -> Result<()> {
        if let Some((i, b)) = *p {
            // Loading the same PMX in another tab does not make it the same
            // parent actor. Never silently attach a camera or external parent
            // using the file path alone.
            let missing = || {
                let name = self.locators.get(&i).map(|a| a.name.as_str()).unwrap_or("?");
                if d.english_ui {
                    format!("Paste cancelled. Cannot identify parent “{name}” at source frame {frame}.")
                } else {
                    format!("コピー元 {frame}F の親モデル「{name}」を特定できないため、貼り付けを中止しました")
                }
            };
            let target = if let Some(id) = self.locators.get(&i).and_then(|v| v.guid.as_ref()) {
                let mut matches = d.scene.actors.iter().enumerate().filter(|(_, actor)| {
                    actor.accessory.is_empty() && actor.model.actor_guid.as_ref() == Some(id)
                });
                let (index, _) = matches.next().with_context(missing)?;
                ensure!(matches.next().is_none(), missing());
                index
            } else {
                ensure!(self.doc == d.mcp_id, missing());
                self.slot(d, i, false)?
            };
            let bone = self.bone(d, i, b, target).map_err(|err| {
                if d.english_ui {
                    anyhow::anyhow!("Paste cancelled. Parent bone #{b} differs at source frame {frame}.")
                } else {
                    anyhow::anyhow!("コピー元 {frame}F の親ボーンを確認してください　{err}")
                }
            })?;
            *p = Some((target, bone));
        }
        Ok(())
    }
    fn named_channel(
        &self, d: &Document, t: &Target, name: &str, mirror: bool,
    ) -> Result<Target> {
        let m = &d
            .scene
            .actors
            .get(d.actor)
            .filter(|a| a.accessory.is_empty())
            .context("モデルを選んでください")?
            .model;
        let source = self.original_names.get(t).map_or(name, String::as_str);
        // Match the destination directly. A left-only rig has no right-side
        // channel to resolve before a mirrored paste, and vice versa.
        let opposite_name = mirror.then(|| opposite(source));
        let raw = opposite_name.as_deref().unwrap_or(source);
        let same = self.doc == d.mcp_id && self.owner == d.actor && raw == source;
        let unique = |names: &mut dyn Iterator<Item = &String>| -> Result<String> {
            let dest = names
                .next()
                .with_context(|| format!("貼り付け先に「{raw}」がありません"))?;
            ensure!(
                names.next().is_none(),
                "貼り付け先に「{raw}」が複数あります。貼り付け先の行を選択してください"
            );
            Ok(dest.clone())
        };
        if matches!(t, Target::Bone(..)) {
            let mut names = m
                .bones
                .iter()
                .enumerate()
                .filter(|(i, b)| {
                    if same {
                        b.name == name
                    } else {
                        m.bone_source(*i) == raw
                    }
                })
                .map(|(_, b)| &b.name);
            Ok(Target::Bone(d.actor, unique(&mut names)?))
        } else {
            let mut names = m
                .morphs
                .iter()
                .enumerate()
                .filter(|(i, b)| {
                    if same {
                        b.name == name
                    } else {
                        m.face_source(*i) == raw
                    }
                })
                .map(|(_, b)| &b.name);
            Ok(Target::Face(d.actor, unique(&mut names)?))
        }
    }
    fn materialize(&self, d: &mut Document, active: bool, mirror: bool) -> Result<()> {
        self.resolve(d, active, mirror)?.install(d);
        Ok(())
    }

    fn plan(&self, d: &Document, kind: PasteKind) -> Result<(ResolvedPaste, String)> {
        // A single channel can follow the current graph only within its
        // original document and actor. Named and mirrored pastes never do.
        let active = kind == PasteKind::Active || (kind == PasteKind::Normal && self.graph_destination(d));
        let resolved = self.resolve(d, active, kind == PasteKind::Mirror)?;
        let mut description = resolved.description(d, active && !self.single_channel())?;
        // Show a redirect to another track, including a mirrored bone.
        if (active || kind == PasteKind::Mirror)
            && let [(source, _, _)] = self.forms.as_slice()
            && let [(dest, _, _)] = resolved.forms.as_slice()
            && source != dest
        {
            let name = if self.doc == d.mcp_id {
                d.sheet_track_title(source)
            } else {
                // The source tab may have closed. Never resolve its actor index
                // against the destination model's display names.
                match source {
                    Target::Bone(_, n) | Target::Face(_, n) =>
                        self.original_names.get(source).unwrap_or(n).clone(),
                    _ => String::new(),
                }
            };
            if !name.is_empty() {
                description = format!("{name} → {description}");
            }
        }
        Ok((resolved, description))
    }

    fn resolve(&self, d: &Document, active: bool, mirror: bool) -> Result<ResolvedPaste> {
        ensure!(
            !d.has_drafts(),
            "編集中のポーズや表情を登録または破棄してください"
        );
        ensure!(
            !mirror || (!active && self.bones_only()),
            "左右反転はボーンのキーだけをコピーしてください"
        );
        if active {
            if d.control_row_active() {
                anyhow::bail!(if d.english_ui { "Choose a bone or expression track in Keys or Graph." }
                    else { "キー一覧の「全体」かグラフで貼り付け先のボーンまたは表情を選んでください" });
            }
            if d.transport_row_filtered() {
                let name = d.title();
                anyhow::bail!(if d.english_ui {
                    format!("“{name}” is filtered out. Show all tracks or choose a visible destination.")
                } else {
                    format!("「{name}」は絞り込みで非表示です。「全行」に戻すか、表示中の行を選んでください")
                });
            }
            ensure!(
                matches!(d.target, Target::Bone(i,_) | Target::Face(i,_) if i == d.actor)
                    && d.scene
                        .actors
                        .get(d.actor)
                        .is_some_and(|a| a.accessory.is_empty()),
                "貼り付け先のボーンまたは表情を選択してください"
            );
        }
        ensure!(
            !active || self.controls.is_none(),
            "選択行への貼り付けにはボーンか表情のキーだけをコピーしてください"
        );
        let mut forms = Vec::new();
        let mut flags = Group::new();
        let mut destinations = BTreeSet::new();
        for (t, source, selection) in &self.forms {
            if active {
                ensure!(
                    std::mem::discriminant(t) == std::mem::discriminant(&d.target),
                    "コピー元と同じ種類のトラックを選択してください"
                );
            }
            let mut row = source.clone();
            let target = match t {
                _ if active => d.target.clone(),
                Target::Bone(i, name) | Target::Face(i, name) => {
                    ensure!(*i == self.owner, "複数のモデルから同時に貼り付けられません");
                    self.named_channel(d, t, name, mirror)?
                }
                Target::Accessory(i) => Target::Accessory(self.slot(d, *i, true)?),
                _ => t.clone(),
            };
            // Distinct rows may share an original PMM name or an accessory path.
            // Only an explicit paste to the active row can merge channels.
            if !active && !destinations.insert(target.clone()) {
                let label = match &target {
                    Target::Bone(_, name) | Target::Face(_, name) => name.as_str(),
                    Target::Accessory(i) => d.scene.actors[*i].model.name.as_str(),
                    _ if d.english_ui => "Scene",
                    _ => "シーン",
                };
                if d.english_ui {
                    anyhow::bail!("Multiple rows would paste to “{label}”. Copy one row at a time.");
                }
                anyhow::bail!("貼り付け先「{label}」が重複しています。1 行ずつコピーしてください");
            }
            if self.doc != d.mcp_id || t != &target {
                Self::check_position(d, &target, &row)?;
            }
            if mirror {
                row.mirror();
            }
            match &mut row {
                Keys::Camera(v) => {
                    for k in v {
                        self.parent(d, &mut k.parent, k.frame)?
                    }
                }
                Keys::Accessory(v) => {
                    for k in v {
                        self.parent(d, &mut k.parent, k.frame)?
                    }
                }
                _ => {}
            }
            if let Some(off) = self.flags.get(t) {
                flags
                    .entry(target.clone())
                    .or_default()
                    .extend(off.iter().copied());
            }
            forms.push((target, row, selection.clone()));
        }
        if active && forms.len() > 1 {
            ensure!(
                matches!(d.target, Target::Bone(..)),
                "複数行の貼り付け先はボーンを選択してください"
            );
            let mut all = Vec::new();
            let mut times = Selection::new();
            for (_, keys, frames) in forms.drain(..) {
                let Keys::Bone(v) = keys else {
                    anyhow::bail!("複数行をまとめる場合はボーンだけをコピーしてください")
                };
                if let Some(frame) = times.intersection(&frames).next() {
                    anyhow::bail!(
                        "コピー元の {frame} F に複数のボーンキーがあります。各時刻で 1 キーだけ選んでください"
                    );
                }
                all.extend(v);
                times.extend(frames);
            }
            all.sort_by_key(|k| k.frame);
            forms.push((d.target.clone(), Keys::Bone(all), times));
        }
        let events = self.controls.as_ref().map(|c| c.resolve(d, self)).transpose()?.unwrap_or_default();
        Ok(ResolvedPaste { forms, flags, events })
    }
}
#[cfg(test)]
mod tests {
    use super::{Clipboard, Document, Group, Keys, Locator, Mode, PasteKind, PathBuf, Selection, Target};

    fn bone(name: &str) -> Target {
        Target::Bone(0, name.into())
    }

    fn copied(group: Group) -> (Document, Clipboard) {
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(group.first_key_value().unwrap().0.clone());
        d.timeline.mode = Mode::Overview;
        d.set_group(group);
        d.copy_group().unwrap();
        let clip = Clipboard::new(&d, false);
        d.choose(bone("左腕"));
        (d, clip)
    }

    #[test]
    fn paste_to_active_track_requires_a_visible_destination() -> anyhow::Result<()> {
        use crate::sheet::Filter;
        let (mut d, clip) = copied(Group::from([(bone("右腕"), Selection::from([30]))]));
        d.seek(45);
        let before = d.scene.actors[0].motion.bones.clone();
        let (_, label) = clip.plan(&d, PasteKind::Active)?;
        assert!(label.contains("右腕 → 左腕") && label.contains("45 F"), "{label}");
        d.filter_sheet_rows(Filter::Scene);
        assert!(clip.plan(&d, PasteKind::Active).is_err());
        let (_, named) = clip.plan(&d, PasteKind::Normal)?;
        assert!(named.contains("右腕") && !named.contains("左腕"), "{named}");
        d.filter_sheet_rows(Filter::All);
        assert!(clip.plan(&d, PasteKind::Active).is_ok());
        d.timeline.mode = Mode::Controls;
        assert!(clip.plan(&d, PasteKind::Active).is_err());
        assert_eq!(d.scene.actors[0].motion.bones, before);
        Ok(())
    }

    #[test]
    fn paste_across_tabs_matches_names_even_if_a_different_graph_is_active() -> anyhow::Result<()> {
        let (source, clip) = copied(Group::from([(bone("右腕"), Selection::from([30]))]));
        let mut right = source.scene.actors[0].motion.bones["右腕"][1].clone();
        drop(source);
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(bone("左腕"));
        d.timeline.mode = Mode::Graph;
        let left = d.scene.actors[0].motion.bones["左腕"].clone();
        assert!(!clip.graph_destination(&d));
        d.seek(17);
        let (_, detail) = clip.plan(&d, PasteKind::Normal)?;
        assert!(detail.contains("右腕") && detail.contains("17 F") && !detail.contains("左腕"), "{detail}");
        assert!(d.timeline.copied.is_empty() && d.target == bone("左腕") && d.undo.is_empty());
        clip.materialize(&mut d, false, false)?;
        d.paste_named(17, true)?;
        right.frame = 17;
        assert_eq!(d.target, bone("右腕"));
        assert!(d.scene.actors[0].motion.bones["右腕"].contains(&right));
        assert_eq!(d.scene.actors[0].motion.bones["左腕"], left);
        d.history(false);
        d.choose(bone("左腕"));
        let model = &mut d.scene.actors[0].model;
        model.bones.iter_mut().find(|b| b.name == "右腕").unwrap().name = "別名".into();
        assert!(clip.materialize(&mut d, false, false).is_err());
        assert_eq!(d.scene.actors[0].motion.bones["左腕"], left);
        assert!(d.undo.is_empty());
        Ok(())
    }

    #[test]
    fn accessory_paste_prefers_saved_instance_then_explicit_matching_selection() -> anyhow::Result<()> {
        use crate::motion::{Actor, AccessoryKey};
        let prop = Actor {
            model: crate::model::Model {
                path: PathBuf::from("prop.x"),
                name: "小物".into(),
                ..Default::default()
            },
            motion: Default::default(),
            accessory: vec![AccessoryKey { scale: 2., opacity: 1., ..Default::default() }],
        };
        let mut scene = crate::scene::blank();
        scene.actors = vec![prop.clone(), prop.clone()];
        let mut d = Document::new(scene, None);
        d.choose(Target::Accessory(0));
        d.timeline.mode = Mode::Overview;
        d.set_group(Group::from([(Target::Accessory(0), Selection::from([0]))]));
        d.copy_group()?;
        let clip = Clipboard::new(&d, false);
        let mut moved = crate::scene::blank();
        moved.actors = vec![prop.clone(), d.scene.actors[0].clone()];
        let mut reopened = Document::new(moved, None);
        reopened.choose(Target::Accessory(0));
        clip.materialize(&mut reopened, false, false)?;
        assert_eq!(reopened.timeline.copied[0].0, Target::Accessory(1));
        let mut separate = crate::scene::blank();
        separate.actors = vec![prop.clone(), prop];
        let mut other = Document::new(separate, None);
        other.choose(Target::Camera);
        assert!(clip.materialize(&mut other, false, false).is_err());
        other.choose(Target::Accessory(1));
        clip.materialize(&mut other, false, false)?;
        other.paste_named(12, false)?;
        assert_eq!(other.scene.actors[0].accessory.len(), 1);
        assert_eq!(other.scene.actors[1].accessory[1].frame, 12);
        other.history(false);
        assert_eq!(other.scene.actors[1].accessory.len(), 1);
        Ok(())
    }

    #[test]
    fn parented_camera_paste_never_rebinds_an_identical_model_in_another_tab() -> anyhow::Result<()> {
        let mut scene = crate::test_scene::scene();
        scene.camera = vec![crate::motion::CameraKey {
            frame: 0, parent: Some((0, 0)), ..Default::default()
        }];
        let mut d = Document::new(scene, None);
        d.choose(Target::Camera);
        d.timeline.mode = Mode::Overview;
        d.set_group(Group::from([(Target::Camera, Selection::from([0]))]));
        d.copy_group()?;
        let clip = Clipboard::new(&d, false);
        clip.materialize(&mut d, false, false)?;
        let mut other = Document::new(crate::test_scene::scene(), None);
        let before = other.scene.camera.clone();
        let message = clip.materialize(&mut other, false, false).unwrap_err().to_string();
        assert!(message.contains("0F") && message.contains("検証モデル"), "{message}");
        assert_eq!(other.scene.camera, before);
        assert!(other.undo.is_empty());
        // Reopening a saved version can move the parent to another slot.
        let mut same = crate::test_scene::scene();
        same.actors.push(d.scene.actors[0].clone());
        let mut reopened = Document::new(same, None);
        clip.materialize(&mut reopened, false, false)?;
        reopened.paste_named(135, false)?;
        let pasted = reopened.scene.camera.iter().find(|k| k.frame == 135).unwrap();
        assert_eq!(pasted.parent, Some((1, 0)));
        reopened.scene.actors[0].model.actor_guid = d.scene.actors[0].model.actor_guid.clone();
        assert!(clip.materialize(&mut reopened, false, false).is_err());
        Ok(())
    }

    #[test]
    fn mixed_clipboard_from_another_project_reveals_all_rows_after_validation() -> anyhow::Result<()> {
        use crate::sheet::{control::Lane, Filter};
        let (mut source, _) = copied(Group::from([(bone("右腕"), Selection::from([30]))]));
        source.scene.shadows = vec![crate::motion::ShadowKey { frame: 11, mode: 1, distance: 0.01 }];
        source.select_controls(11, 11);
        source.set_group(Group::from([(bone("右腕"), Selection::from([30]))]));
        source.copy_group()?;
        let clip = Clipboard::new(&source, false);
        drop(source);
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = Mode::Graph;
        d.timeline.filter = Filter::Face;
        d.choose(bone("左腕"));
        clip.materialize(&mut d, false, false)?;
        assert_eq!(d.paste_summary(41)?, (60, 2, 1));
        assert!(d.paste_named(41, false).is_err());
        assert!(d.timeline.mode == Mode::Graph && d.undo.is_empty());
        let prior = d.scene.actors[0].motion.bones.clone();
        d.paste_named(45, false)?;
        assert!(d.timeline.mode == Mode::Overview);
        assert!(d.row_targets().contains(&bone("右腕")));
        assert!(d.sheet_lanes().contains(&Lane::Shadow));
        assert!(d.timeline.controls.pick[&Lane::Shadow].contains(&45));
        assert!(d.timeline.group[&bone("右腕")].contains(&64));
        assert_eq!((d.undo.len(), d.time_field_count()), (1, 2));
        d.history(false);
        assert!(!d.scene.shadows.iter().any(|k| k.frame == 45));
        assert_eq!(d.scene.actors[0].motion.bones, prior);
        Ok(())
    }

    #[test]
    fn control_paste_replaces_cached_bones_after_closing_the_source_tab() -> anyhow::Result<()> {
        use crate::sheet::{Cmd, control::Lane, curves::{Dialog, Form}};
        let mut source = Document::new(crate::test_scene::scene(), None);
        source.timeline.mode = Mode::Controls;
        source.scene.shadows = vec![crate::motion::ShadowKey { frame: 10, mode: 2, distance: 0.02 }];
        source.select_controls(10, 10);
        source.control_cmd(&Cmd::Copy)?;
        let clip = Clipboard::new(&source, true);
        drop(source);
        let (mut d, _) = copied(Group::from([(bone("右腕"), Selection::from([30]))]));
        d.timeline.mode = Mode::Controls;
        let bones = d.scene.actors[0].motion.bones.clone();
        d.seek(18);
        let (_, detail) = clip.plan(&d, PasteKind::Normal)?;
        assert!(detail.contains(Lane::Shadow.label(false)) && detail.contains("18 F"), "{detail}");
        assert!(!d.timeline.copied.is_empty() && d.timeline.controls.copied.is_empty());
        clip.materialize(&mut d, false, false)?;
        assert!(d.timeline.copied.is_empty() && d.timeline.copied_flags.is_empty());
        let mut form = Form::open(&d, Dialog::PasteAt)?;
        assert!(form.perform(&mut d, &crate::sheet::Action::ApplyForm)?);
        assert_eq!(d.timeline.controls.pick[&Lane::Shadow], Selection::from([18]));
        assert_eq!(d.scene.actors[0].motion.bones, bones);
        assert!(d.scene.shadows.iter().any(|k| k.frame == 18 && k.mode == 2));
        d.history(false);
        assert!(!d.scene.shadows.iter().any(|k| k.frame == 18));
        Ok(())
    }

    #[test]
    fn named_paste_rejects_two_sources_resolving_to_one_destination() -> anyhow::Result<()> {
        let (mut source, _) = copied(Group::from([
            (bone("左腕"), Selection::from([0])),
            (bone("右腕"), Selection::from([30])),
        ]));
        let model = &mut source.scene.actors[0].model;
        let index = model.bones.iter().position(|b| b.name == "左腕").unwrap();
        model.pmm_bone_names.insert(index, "右腕".into());
        let clip = Clipboard::new(&source, false);
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.choose(bone("左腕"));
        let before = d.scene.actors[0].motion.bones.clone();
        for (mirror, name) in [(false, "右腕"), (true, "左腕")] {
            let err = clip.materialize(&mut d, false, mirror).unwrap_err();
            assert!(err.to_string().contains(name), "{err}");
            assert!(d.timeline.copied.is_empty() && d.undo.is_empty());
            assert_eq!(d.scene.actors[0].motion.bones, before);
        }
        clip.materialize(&mut d, true, false)?;
        assert_eq!(d.timeline.copied.len(), 1);
        assert_eq!(d.timeline.copied[0].2, Selection::from([0, 30]));
        Ok(())
    }

    #[test]
    fn mirrored_paste_across_projects_resolves_only_the_opposite_bone() -> anyhow::Result<()> {
        let (original, mut clip) = copied(Group::from([(bone("右腕"), Selection::from([0, 30]))]));
        clip.flags.insert(bone("右腕"), Selection::from([30]));
        let mut expected = original.scene.actors[0].motion.bones["右腕"][1].clone();
        expected.frame = 42;
        expected.rot.y = -expected.rot.y;
        expected.rot.z = -expected.rot.z;
        expected.pos.x = -expected.pos.x;
        drop(original);
        let mut d = Document::new(crate::test_scene::scene(), None);
        d.timeline.mode = Mode::Overview;
        let model = &mut d.scene.actors[0].model;
        let right = model.bones.iter().position(|b| b.name == "右腕").unwrap();
        model.bones[right].name = "腕予備".into();
        let before = d.scene.actors[0].motion.bones.clone();
        d.seek(12);
        clip.materialize(&mut d, false, true)?;
        d.paste_named(12, true)?;
        assert!(d.scene.actors[0].motion.bones["左腕"].contains(&expected));
        assert_eq!(d.bone_flags(&bone("左腕")), &[42]);
        assert_eq!(d.scene.actors[0].motion.bones["右腕"], before["右腕"]);
        d.history(false);
        assert_eq!(d.scene.actors[0].motion.bones, before);
        assert!(d.bone_flags(&bone("左腕")).is_empty());
        d.scene.actors[0].model.pmm_bone_names.insert(right, "左腕".into());
        assert!(clip.materialize(&mut d, false, true).is_err());
        assert_eq!(d.scene.actors[0].motion.bones, before);
        Ok(())
    }

    #[test]
    fn selected_channel_overwrites_exact_times_and_undo_restores_gaps() {
        let (mut d, clip) = copied(Group::from([(bone("右腕"), Selection::from([0, 60]))]));
        let original = d.scene.actors[0].motion.bones["左腕"].clone();
        let src = d.scene.actors[0].motion.bones["右腕"].clone();
        d.timeline.mode = Mode::Graph;
        d.mmd_keys = false;
        assert!(clip.graph_destination(&d));
        d.seek(30);
        clip.materialize(&mut d, true, false).unwrap();
        let Keys::Bone(keys) = &d.timeline.copied[0].1 else {
            panic!()
        };
        assert_eq!(keys.len(), 2);
        assert_eq!(d.paste_summary(30).unwrap(), (90, 2, 2));
        d.graph.min = -10.;
        d.graph.max = 10.;
        d.graph.left = 0.;
        d.graph.span = 120.;
        d.paste_active_channel(clip.single_channel()).unwrap();
        assert!(d.graph.max > 18.);
        assert_eq!(d.graph.min, -10.);
        let after = &d.scene.actors[0].motion.bones["左腕"];
        assert_eq!(after.len(), original.len());
        assert_eq!(after[1].rot, src[0].rot);
        assert_eq!(after[2].rot, original[2].rot);
        assert_eq!(after[3].rot, src[2].rot);
        d.history(false);
        assert_eq!(
            d.scene.actors[0].motion.bones["左腕"][1].rot,
            original[1].rot
        );
    }

    #[test]
    fn merge_requires_unique_sources_and_vacant_destination() {
        let (mut d, clip) = copied(Group::from([
            (bone("右腕"), Selection::from([30])),
            (bone("頭"), Selection::from([30])),
        ]));
        assert!(clip.materialize(&mut d, true, false).is_err());
        assert!(d.undo.is_empty());
        let (mut d, clip) = copied(Group::from([
            (bone("右腕"), Selection::from([30])),
            (bone("頭"), Selection::from([60])),
        ]));
        d.seek(30);
        assert!(clip.plan(&d, PasteKind::Active).is_err());
        clip.materialize(&mut d, true, false).unwrap();
        assert!(d.paste_active_channel(clip.single_channel()).is_err());
        assert!(d.undo.is_empty());
        d.seek(12);
        assert!(clip.plan(&d, PasteKind::Active).is_ok());
        d.paste_active_channel(clip.single_channel()).unwrap();
        let lane = &d.scene.actors[0].motion.bones["左腕"];
        assert_eq!((lane[1].frame, lane[3].frame), (12, 42));
        assert_eq!(d.undo.len(), 1);
    }

    #[test]
    fn reject_incompatible_rigs_without_a_partial_change() {
        let (mut d, mut clip) = copied(Group::from([(bone("右腕"), Selection::from([30]))]));
        let model = &mut d.scene.actors[0].model;
        let left = model.bones.iter().position(|b| b.name == "左腕").unwrap();
        model.bones[left].movable = false;
        model.pmm_bone_names.insert(left, "右腕".to_string());
        let Keys::Bone(v) = &mut clip.forms[0].1 else {
            panic!()
        };
        v[0].pos = glam::Vec3::X;
        assert!(clip.materialize(&mut d, true, false).is_err());
        clip.doc = d.mcp_id.wrapping_add(1);
        assert!(
            clip.materialize(&mut d, false, false)
                .unwrap_err()
                .to_string()
                .contains("複数")
        );
        clip.locators.insert(
            0,
            Locator {
                guid: None,
                path: PathBuf::new(),
                name: "test".into(),
                bones: vec!["not the first bone".into()],
            },
        );
        assert!(clip.bone(&d, 0, 0, 0).is_err());
        assert!(d.undo.is_empty());
    }
}
