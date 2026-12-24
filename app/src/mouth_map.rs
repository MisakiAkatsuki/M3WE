//! A phrase owns its assignments. Changing the actor's defaults never retargets a placed sound.
use super::{Document, Note, Region, VOWELS, refresh_layers};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Part {
    pub name: String,
    pub percent: u8,
}
pub(crate) type Blend = Vec<Part>;
pub(crate) type Mixes = [Blend; 5];
pub(super) fn empty(mixes: &Mixes) -> bool { mixes.iter().all(Vec::is_empty) }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub vowels: Mixes,
    pub favorites: BTreeSet<String>,
}

impl Part {
    fn full(name: &str) -> Self { Self { name: name.to_owned(), percent: 100 } }
}

fn valid(parts: &Blend) -> bool {
    let mut names = BTreeSet::new();
    parts.iter().all(|p| !p.name.trim().is_empty() && names.insert(&p.name) && (1..=100).contains(&p.percent))
}

pub(super) fn validate(d: &Document) -> Result<()> {
    ensure!(d.lyrics.mouths.iter().all(|(&actor, p)| actor < d.scene.actors.len()
        && p.vowels.iter().all(valid)), "モデルの母音の割り当てを確認してください");
    for r in &d.lyrics.regions {
        ensure!(r.blends.iter().zip(&r.mapping).all(|(mix,name)|
            valid(mix) && mix.first().is_none_or(|p| p.name == *name))
            && r.notes.iter().all(|n| valid(&n.parts)
                && n.parts.first().is_none_or(|p| Some(&p.name) == n.shape.as_ref())),
            "口の形と表情の割合を確認してください");
    }
    Ok(())
}

// Keep the original string as the primary name for older readers and the quick vowel buttons.
// A single shape at full strength needs no extra serialized fields.
fn compact(mut parts: Blend) -> Blend {
    if parts.len() == 1 && parts[0].percent == 100 { parts.clear(); }
    parts
}
fn resolved(name: Option<&String>, mix: &Blend) -> Blend {
    if !mix.is_empty() { return mix.clone(); }
    name.filter(|n| !n.is_empty()).map_or_else(Vec::new, |n| vec![Part::full(n)])
}
impl Note {
    pub(crate) fn blend<'a>(&'a self, mixes: &'a Mixes) -> &'a Blend {
        if self.shape.is_none() && let Some(mix) = self.vowel.and_then(|i| mixes.get(i)) { return mix; }
        &self.parts
    }
    fn assign(&mut self, parts: Blend) {
        self.shape = parts.first().map(|p| p.name.clone());
        self.parts = compact(parts);
        self.vowel = None;
    }
    fn reading_vowel(&self) -> Option<usize> {
        crate::express::tokenize(&self.text).ok()?.first()?.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouth_mapping_keeps_locked_sounds_other_models_and_legacy_keys() -> Result<()> {
        let mut d = Document::new(crate::test_scene::scene(), None);
        let mut r = Region {
            actor: 0, layer: Some(true), score_timing: false, text: "あか".into(),
            start: 0, end: 20, gain: 0.9, notes: super::super::revision("あか",0,20,None)?,
            mapping: d.new_lyric_mapping()?, blends: Default::default(),
        };
        r.notes[0].lock = true;
        r.notes[1].ease = [2,3];
        r.notes[1].close = Some(24);
        let bytes = serde_json::to_string(&r)?;
        assert!(!bytes.contains("blends") && !bytes.contains("parts"));
        let other = Region { actor: 1, ..r.clone() };
        let legacy = Region { layer: None, ..r.clone() };
        d.lyrics.regions = vec![serde_json::from_str(&bytes)?,other.clone(),legacy.clone()];
        let mut form = Form::open(&d,Some(0),Mode::Vowel);
        form.scope = Scope::All;
        form.include = true;
        form.target = vec![Part::full("お")];
        assert_eq!(d.apply_mouth_form(&form)?,1);
        let new = &d.lyrics.regions[0];
        assert_eq!(new.notes[1],r.notes[1]);
        assert_eq!(new.sound_parts(&new.notes[0]),r.sound_parts(&r.notes[0]));
        assert!(new.notes[0].lock);
        assert_eq!(d.lyrics.regions[1..],[other,legacy]);
        d.history(false);
        assert_eq!(d.lyrics.regions[0],r);
        Ok(())
    }
}

impl Region {
    pub(super) fn sound_parts(&self, n: &Note) -> Blend {
        resolved(n.morph(&self.mapping), n.blend(&self.blends))
    }
    pub(super) fn weighted_sounds(&self) -> impl Iterator<Item=(&Note, &String, f32)> {
        self.notes.iter().flat_map(|n| {
            let mix = n.blend(&self.blends);
            let single = n.morph(&self.mapping).filter(|s| mix.is_empty() && !s.is_empty());
            single.into_iter().map(move |name| (n, name, 1.))
                .chain(mix.iter().map(move |p| (n, &p.name, p.percent as f32 / 100.)))
        })
    }
    pub(super) fn extra_morphs(&self) -> impl Iterator<Item=&String> {
        self.blends.iter().chain(self.notes.iter().map(|n| &n.parts)).flatten().map(|p| &p.name)
    }
}

impl Document {
    pub(super) fn apply_mouth_defaults(&self, names: &mut [String; 5], ambiguous: &mut [bool; 5]) {
        if let Some(profile) = self.lyrics.mouths.get(&self.actor) {
            for (i, mix) in profile.vowels.iter().enumerate() {
                if let Some(first) = mix.first() {
                    ambiguous[i] = !self.has_mouth_parts(mix);
                    names[i] = if ambiguous[i] { String::new() } else { first.name.clone() };
                }
            }
        }
    }
    fn has_mouth_parts(&self, mix: &Blend) -> bool {
        self.scene.actors.get(self.actor).is_some_and(|a|
            mix.iter().all(|p| a.model.morphs.iter().filter(|m| m.name == p.name).count() == 1))
    }
    pub(super) fn mouth_blends(&self, prior: Option<&Region>, names: &[String; 5]) -> Mixes {
        let source = match prior {
            Some(r) => &r.blends,
            None => match self.lyrics.mouths.get(&self.actor) {
                Some(p) => &p.vowels,
                None => return Default::default(),
            }
        };
        std::array::from_fn(|i| {
            if source[i].first().is_some_and(|p| p.name == names[i]) {
                compact(source[i].clone())
            } else { Vec::new() }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Sound, Vowel, Replace }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope { Current, All, Future }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick { Source, Part(usize), Add }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open(Mode), Close, Scope(Scope), Vowel(usize), Pick(Pick), Choose(usize),
    Adjust(usize, i16), Remove(usize), Include, Star(usize), Favorites, Clear, Apply,
}

#[derive(Clone, Debug)]
pub(crate) struct Form {
    pub mode: Mode,
    pub scope: Scope,
    pub vowel: usize,
    pub source: String,
    pub target: Blend,
    pub pick: Pick,
    pub include: bool,
    pub favorites: bool,
    pub slot: Option<usize>,
    pub sound: usize,
    pub preview: (usize, usize, bool),
}
impl Form {
    pub(crate) fn open(d: &Document, slot: Option<usize>, mode: Mode) -> Self {
        let sound = d.lyrics.draft_sound;
        let r = slot.and_then(|i| d.lyrics.regions.get(i));
        let note = r.and_then(|r| r.notes.get(sound));
        let vowel = note.and_then(|n| n.vowel.or_else(|| n.reading_vowel())).unwrap_or(0);
        let mut form = Self {
            mode, scope: if mode == Mode::Replace { Scope::All }
                else if slot.is_none() { Scope::Future } else { Scope::Current },
            vowel, slot, sound, source: String::new(), target: Vec::new(),
            preview: (0,0,false), pick: Pick::Part(0), include: false, favorites: false,
        };
        if mode == Mode::Vowel {
            form.load_vowel(d);
        } else if let (Some(r),Some(n)) = (r,note) {
            let mix = r.sound_parts(n);
            if mode == Mode::Sound { form.target = mix; }
            else if let Some(first) = mix.first() { form.source = first.name.clone(); }
        }
        if mode == Mode::Replace && form.source.is_empty() { form.pick = Pick::Source; }
        form
    }

    pub(crate) fn assignment(&self, d: &Document, v: usize) -> Blend {
        if self.scope != Scope::Future && let Some(r) = self.slot.and_then(|i| d.lyrics.regions.get(i)) {
            return resolved(r.mapping.get(v), &r.blends[v]);
        }
        if let Some(profile) = d.lyrics.mouths.get(&d.actor) && !profile.vowels[v].is_empty() {
            return profile.vowels[v].clone();
        }
        super::mapping(d).ok().and_then(|m| (!m[v].is_empty()).then(|| vec![Part::full(&m[v])])).unwrap_or_default()
    }

    fn load_vowel(&mut self, d: &Document) {
        self.target = self.assignment(d,self.vowel);
        self.pick = Pick::Part(0);
    }

    pub(crate) fn edit(&mut self, d: &Document, action: Action) -> Result<()> {
        match action {
            Action::Scope(scope) => {
                ensure!(scope != Scope::Future || self.mode == Mode::Vowel, "変換範囲を確認してください");
                self.scope = scope;
            }
            Action::Vowel(i) if i < VOWELS.len() => {
                self.vowel = i;
                self.load_vowel(d);
            }
            Action::Pick(p) => self.pick = p,
            Action::Choose(i) => {
                let model = &d.scene.actors[d.actor].model;
                let name = &model.morphs.get(i).context("表情を選択してください")?.name;
                ensure!(!name.trim().is_empty() && model.morphs.iter().filter(|m| m.name == *name).count() == 1,
                    "同じ名前の表情が複数あるため指定できません");
                if self.pick == Pick::Source {
                    self.source = name.clone();
                    self.pick = Pick::Part(0);
                } else {
                    let i = match self.pick { Pick::Part(i) => i, _ => self.target.len() };
                    ensure!(!self.target.iter().enumerate().any(|(j,p)| i != j && p.name == *name),
                        "この表情はすでに選んでいます");
                    if let Some(p) = self.target.get_mut(i) {
                        p.name = name.clone();
                    } else {
                        let percent = if self.target.is_empty() { 100 } else { 20 };
                        if self.target.len() == 1 && self.target[0].percent == 100 {
                            self.target[0].percent = 80;
                        }
                        self.target.push(Part { name: name.clone(), percent });
                    }
                    self.pick = Pick::Part(i);
                }
            }
            Action::Adjust(i, by) => {
                let part = self.target.get_mut(i).context("表情を選択してください")?;
                part.percent = (part.percent as i16 + by).clamp(1,100) as u8;
            }
            Action::Remove(i) if i < self.target.len() => {
                self.target.remove(i);
                self.pick = Pick::Part(0);
            }
            Action::Include => self.include = !self.include,
            Action::Favorites => self.favorites = !self.favorites,
            _ => anyhow::bail!("口の形を選び直してください"),
        }
        Ok(())
    }

    // A name replacement edits the component in place, retaining its percentage. A collision
    // with another component becomes a single capped driver, never a second lane of keys.
    fn replace(&self, mut mix: Blend) -> Blend {
        let Some(to) = self.target.first() else { return mix };
        let Some(i) = mix.iter().position(|p| p.name == self.source) else { return mix };
        if to.name == self.source { return mix; }
        if let Some(j) = mix.iter().position(|p| p.name == to.name) {
            let total = mix[i].percent.saturating_add(mix[j].percent).min(100);
            mix[i.min(j)] = Part { name: to.name.clone(), percent: total };
            mix.remove(i.max(j));
        } else {
            mix[i].name.clone_from(&to.name);
        }
        mix
    }

    fn transform(&self, r: &Region) -> Option<(Region, usize)> {
        let mut next = r.clone();
        if self.mode == Mode::Sound {
            let n = next.notes.get_mut(self.sound)?;
            if n.lock { return None; }
            if !n.is_open() { n.level = 1.; }
            n.assign(self.target.clone());
            return (next != *r).then_some((next,1));
        }
        for i in 0..VOWELS.len() {
            let mix = match self.mode {
                Mode::Vowel if i == self.vowel => self.target.clone(),
                Mode::Replace => self.replace(resolved(r.mapping.get(i), &r.blends[i])),
                _ => continue,
            };
            if let Some(first) = mix.first() {
                next.mapping[i].clone_from(&first.name);
                next.blends[i] = compact(mix);
            }
        }
        let mut count = 0;
        for (n, out) in r.notes.iter().zip(&mut next.notes) {
            if !n.is_open() { continue; }
            let original = r.sound_parts(n);
            let reading = n.reading_vowel().or(n.vowel);
            let manual = n.shape.is_some() || n.vowel != reading;
            if n.lock || (manual && !self.include) {
                if let Some(v) = n.vowel
                    && (r.mapping[v] != next.mapping[v] || r.blends[v] != next.blends[v])
                {
                    // Pin just the protected sound to its original full assignment.
                    out.assign(original);
                }
                continue;
            }
            let changed = match self.mode {
                Mode::Vowel if reading == Some(self.vowel) => {
                    out.shape = None;
                    out.parts.clear();
                    out.vowel = reading;
                    original != self.target || manual
                }
                Mode::Replace => {
                    let replaced = self.replace(original.clone());
                    if replaced == original { continue; }
                    if n.shape.is_some() { out.assign(replaced); }
                    true
                }
                _ => {
                    if let Some(v) = n.vowel && (r.mapping[v] != next.mapping[v] || r.blends[v] != next.blends[v]) { out.assign(original); }
                    continue;
                }
            };
            count += usize::from(changed);
        }
        (count != 0).then_some((next, count))
    }

    fn regions<'a>(&'a self, d: &'a Document) -> impl Iterator<Item=(usize,&'a Region)> {
        d.lyrics.regions.iter().enumerate().filter(|(i,r)| {
            r.actor == d.actor && r.layer.is_some() && (self.scope == Scope::All || self.slot == Some(*i))
        })
    }

    pub(crate) fn recount(&mut self, d: &Document) {
        let plan = self.plan(d);
        self.preview = (plan.count(), plan.sounds, plan.changed());
    }

    pub(crate) fn ready(&self) -> bool {
        !self.target.is_empty() && (self.mode != Mode::Replace || !self.source.is_empty())
    }

    pub(crate) fn plan(&self, d: &Document) -> Change {
        let mut change = Change::default();
        if !self.ready() { return change; }
        if self.scope == Scope::Future {
            let mut profile = d.lyrics.mouths.get(&d.actor).cloned().unwrap_or_default();
            if profile.vowels[self.vowel] != self.target {
                profile.vowels[self.vowel] = self.target.clone();
                change.profile = Some((d.actor, d.lyrics.mouths.get(&d.actor).cloned(), profile));
            }
        } else {
            for (i, r) in self.regions(d) {
                if let Some((after, count)) = self.transform(r) {
                    change.phrases.push((i, r.clone(), after));
                    change.sounds += count;
                }
            }
        }
        change
    }
}

#[derive(Default)]
pub(crate) struct Change {
    phrases: Vec<(usize, Region, Region)>,
    profile: Option<(usize, Option<Profile>, Profile)>,
    pub sounds: usize,
}
impl Change {
    pub(crate) fn count(&self) -> usize { self.phrases.len() }
    pub(crate) fn changed(&self) -> bool { self.profile.is_some() || !self.phrases.is_empty() }
    pub(super) fn restore(&self, regions: &mut [Region], profiles: &mut BTreeMap<usize, Profile>, redo: bool) {
        for (i, before, after) in &self.phrases {
            regions[*i].clone_from(if redo { after } else { before });
        }
        if let Some((actor, before, after)) = &self.profile {
            if let Some(profile) = if redo { Some(after) } else { before.as_ref() } {
                profiles.insert(*actor, profile.clone());
            } else { profiles.remove(actor); }
        }
    }
}

impl Document {
    pub(crate) fn star_mouth(&mut self, i: usize) -> Result<()> {
        let name = &self.scene.actors[self.actor].model.morphs.get(i).context("表情を選んでください")?.name;
        let before = self.lyrics.mouths.get(&self.actor).cloned();
        let mut after = before.clone().unwrap_or_default();
        if !after.favorites.remove(name) { after.favorites.insert(name.clone()); }
        self.commit_mouth_change(Change { profile: Some((self.actor,before,after)), ..Default::default() });
        Ok(())
    }

    pub(crate) fn apply_mouth_form(&mut self, form: &Form) -> Result<usize> {
        ensure!(form.ready() && valid(&form.target) && self.has_mouth_parts(&form.target),
            "モデルにある表情を選択してください");
        let change = form.plan(self);
        ensure!(change.changed(), "変更する音がありません");
        let count = change.sounds;
        self.commit_mouth_change(change);
        Ok(count)
    }

    fn commit_mouth_change(&mut self, change: Change) {
        let mut edit = self.snapshot_tracks(std::iter::empty());
        edit.view_target = Some(self.target.clone());
        change.restore(&mut self.lyrics.regions, &mut self.lyrics.mouths, true);
        if !change.phrases.is_empty() {
            refresh_layers(&mut self.scene, &self.lyrics.regions);
        }
        self.lyrics.pending = None;
        let version = self.changed;
        self.commit(edit);
        self.describe_edit(version, crate::edit::HistoryAction::PhraseEdit);
        self.lyrics.mouth_edits.insert(self.changed, change);
        while self.lyrics.mouth_edits.len() > crate::edit::HISTORY_LIMIT {
            self.lyrics.mouth_edits.pop_first();
        }
    }
}
