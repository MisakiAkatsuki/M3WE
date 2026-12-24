//! Temporary projection of the two editable sources onto the normal key tools.
//! Motion carries the editable row. Only keys hidden by an enabled clip need
//! backing storage. The evaluator always samples the two sources separately.
use super::*;
use std::sync::Arc;

#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Blend {
    pub head:u32,
    pub tail:u32,
    pub smooth:bool,
}
impl Default for Blend {
    fn default()->Self{Self{head:0,tail:0,smooth:true}}
}
impl Blend {
    pub(super) fn fit(self,len:u32)->Self{
        let total=self.head as u64+self.tail as u64;
        if total<=len as u64{return self}
        let head=((self.head as u64*len as u64+total/2)/total) as u32;
        Self{head,tail:len-head,..self}
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub(crate) struct Overlay {
    pub muted: bool,
    #[serde(default)]
    pub blend:Blend,
    // Aligned with lanes. Absolute frames, including the original VMD layout.
    pub(super) under: Vec<Lane>,
    // When a row is editing the base, the ordinary channel already IS the base.
    pub(super) base: BTreeSet<usize>,
}

impl StudioClip {
    pub(crate) fn muted(&self) -> bool {
        self.layer.as_ref().is_some_and(|l| l.muted)
    }

    pub(super) fn projected(&self, index: usize) -> bool {
        self.layer
            .as_ref()
            .is_none_or(|l| !l.muted && !l.base.contains(&index))
    }

    pub(super) fn check_overlay(&self) -> Result<()> {
        let Some(layer) = &self.layer else {
            return Ok(());
        };
        ensure!(
            layer.under.len() == self.lanes.len()
                && layer.blend==layer.blend.fit(self.duration)
                && layer.base.iter().all(|i| *i < self.lanes.len()),
            "元の動きのトラック数を確認してください"
        );
        for (i, lane) in layer.under.iter().enumerate() {
            ensure!(
                lane.target(self.actor) == self.lanes[i].target(self.actor)
                    && (0..lane.len()).all(|j| lane
                        .frame(j)
                        .is_some_and(|f| (self.start..=self.end()).contains(&f)
                            && (j == 0 || lane.frame(j - 1) < Some(f))))
                    && (self.projected(i) || lane.len() == 0),
                "元の動きのキーが不正です"
            );
            if let Lane::Bone { off, keys, .. } = lane {
                ensure!(
                    off.iter()
                        .all(|f| keys.binary_search_by_key(f, |k| k.frame).is_ok())
                        && keys.iter().all(|k| k.pos.is_finite() && k.rot.is_finite()),
                    "元のボーンキーが不正です"
                );
            }
        }
        Ok(())
    }

    // A direct key edit is in rendered units. Fold gain into all lanes once,
    // so zero gain and clipped morph values never require division by zero.
    pub(super) fn from_editor(&self, d: &Document) -> Self {
        let mut next = self.clone();
        for (i, lane) in self.lanes.iter().enumerate() {
            let mut updated = if self.projected(i) {
                let buf = Buffer::load(d, &lane.target(self.actor));
                buf.segment(lane, self.start, self.end(), true)
            } else {
                lane.absolute(self)
            };
            updated.relative_to(self.start);
            next.lanes[i] = updated;
        }
        next.gain = 1.;
        next
    }
}

impl Lane {
    fn absolute(&self, clip: &StudioClip) -> Self {
        let name = self.name().to_owned();
        match (clip.rendered(self), self) {
            (Keys::Bone(keys), Lane::Bone { off, .. }) => Lane::Bone {
                name,
                keys,
                off: off.iter().map(|f| f + clip.start).collect(),
            },
            (Keys::Face(keys), _) => Lane::Face { name, keys },
            _ => unreachable!(),
        }
    }

    fn relative_to(&mut self, start: u32) {
        match self {
            Lane::Bone { keys, off, .. } => {
                for k in keys {
                    k.frame -= start;
                }
                for f in off {
                    *f -= start;
                }
            }
            Lane::Face { keys, .. } => {
                for k in keys {
                    k.frame -= start;
                }
            }
        }
    }
}

fn span<T>(keys: &[T], lo: u32, hi: u32, at: impl Fn(&T) -> u32) -> std::ops::Range<usize> {
    keys.partition_point(|k| at(k) < lo)..keys.partition_point(|k| at(k) <= hi)
}

impl Buffer {
    // Detach is destructive by request. Only at this point expand the
    // transition into ordinary keys, with one history entry for all lanes.
    pub(super) fn bake_join(&mut self,d:&Document,t:&Target,clip:&StudioClip)->Result<()> {
        let Some(layer)=&clip.layer else{return Ok(())};
        if layer.blend.head==0 && layer.blend.tail==0{return Ok(())}
        let lo=clip.start;
        let hi=clip.end();
        let overlay=d.overlay_tracks(t).context("モーションの参照先が見つかりません")?;
        match (&mut self.keys,t) {
            (Keys::Face(keys),Target::Face(_,name))=>{
                let track=overlay.faces.get(name).context("表情のトラックが見つかりません")?;
                keys.splice(span(keys,lo,hi,|k|k.frame),(lo..=hi).map(|frame|FaceKey{
                    frame,value:track.value(frame as f32)
                }));
            }
            (Keys::Bone(keys),Target::Bone(_,name))=>{
                let track=overlay.bones.get(name).context("ボーンのトラックが見つかりません")?;
                keys.splice(span(keys,lo,hi,|k|k.frame),(lo..=hi).map(|frame|{
                    let (pos,rot)=track.pose(frame as f32);
                    BoneKey{frame,pos,rot,curves:[crate::scene::LINE;4],..Default::default()}
                }));
            }
            _=>bail!("モーションのトラックを確認してください"),
        }
        Ok(())
    }

    pub(super) fn segment(&self, lane: &Lane, lo: u32, hi: u32, take: bool) -> Lane {
        let name = lane.name().to_owned();
        match &self.keys {
            Keys::Face(v) => Lane::Face {
                name,
                keys: if take {
                    v[span(v, lo, hi, |k| k.frame)].to_vec()
                } else {
                    vec![]
                },
            },
            Keys::Bone(v) => {
                let keys = if take {
                    v[span(v, lo, hi, |k| k.frame)].to_vec()
                } else {
                    vec![]
                };
                let off = keys
                    .iter()
                    .filter_map(|k| self.off.contains(&k.frame).then_some(k.frame))
                    .collect();
                Lane::Bone { name, keys, off }
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn restore_under(&mut self, clip: &StudioClip, i: usize) {
        if let Some(layer) = &clip.layer {
            match (&mut self.keys, &layer.under[i]) {
                (Keys::Face(v), Lane::Face { keys, .. }) => {
                    v.splice(span(v, clip.start, clip.end(), |k| k.frame), keys.clone());
                }
                (Keys::Bone(v), Lane::Bone { keys, off, .. }) => {
                    v.splice(span(v, clip.start, clip.end(), |k| k.frame), keys.clone());
                    self.off.retain(|f| *f < clip.start || *f > clip.end());
                    self.off.extend(off);
                }
                _ => unreachable!(),
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Playback {
    pub bones: BTreeMap<String, Track<BoneKey>>,
    pub faces: BTreeMap<String, Track<FaceKey>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Track<K> {
    pub base: Vec<K>,
    pub flags: Vec<u32>,
    pub spans: Vec<Section<K>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Section<K> {
    pub lo: u32,
    pub hi: u32,
    pub keys: Vec<K>,
    pub flags: Vec<u32>,
    pub editing_base: bool,
    pub blend:Blend,
}

impl<K> Track<K> {
    pub fn section(&self, f: f32) -> Option<&Section<K>> {
        let i = self.spans.partition_point(|s| (s.hi as f32) < f);
        self.spans.get(i).filter(|s| s.lo as f32 <= f)
    }
    // A join borrows the outgoing tail and the incoming head without
    // retiming either source. Hold the edge poses across the seam, including
    // subframes. Never project interpolated samples back into editable keys.
    pub fn sample<T>(
        &self, frame:f32, read:impl Fn(&[K],f32)->T, mix:impl Fn(T,T,f32)->T
    ) -> T {
        let i=self.spans.partition_point(|s|(s.hi as f32)<frame);
        let left=i.checked_sub(1).and_then(|j|self.spans.get(j));
        let right=self.spans.get(i);
        let join=|a:Option<&Section<K>>,b:Option<&Section<K>>| {
            let outgoing=a.map_or(0,|s|s.blend.tail);
            let incoming=b.map_or(0,|s|s.blend.head);
            if outgoing==0 && incoming==0 {return None}
            let seam=b.map_or_else(||a.unwrap().hi as f32+1.,|s|s.lo as f32);
            let start=seam-1.-outgoing as f32;
            let end=seam+incoming as f32;
            if frame<start || frame>end{return None}
            let t=(frame-start)/(end-start);
            let smooth=if incoming>0{b.unwrap().blend.smooth}else{a.unwrap().blend.smooth};
            let w=if smooth{t*t*(3.-2.*t)}else{t};
            let from=match a{
                Some(s)=>read(&s.keys,frame.min(s.hi as f32)),
                None=>read(&self.base,frame),
            };
            let to=match b{
                Some(s)=>read(&s.keys,frame.max(s.lo as f32)),
                None=>read(&self.base,frame),
            };
            Some(mix(from,to,w))
        };
        if let Some(s)=right{
            let before=left.filter(|p|p.hi+1==s.lo);
            if let Some(value)=join(before,Some(s)){return value}
            if frame>=s.lo as f32{
                let after=self.spans.get(i+1).filter(|n|s.hi+1==n.lo);
                if let Some(value)=join(Some(s),after){return value}
                return read(&s.keys,frame)
            }
        }
        if let Some(s)=left && let Some(value)=join(Some(s),None){return value}
        read(&self.base,frame)
    }
}
impl Track<FaceKey> {
    pub fn value(&self,f:f32)->f32{
        self.sample(f,crate::scene::face,|a,b,t|a+(b-a)*t)
    }
}
impl Track<BoneKey> {
    pub fn pose(&self,f:f32)->(glam::Vec3,Quat){
        self.sample(f,crate::scene::bone,|(a,qa),(b,qb),t|(a.lerp(b,t),qa.slerp(qb,t).normalize()))
    }
}

impl Playback {
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty() && self.faces.is_empty()
    }
}

pub(crate) fn refresh(scene: &mut Scene, clips: &[StudioClip]) {
    if !clips.iter().any(|c| c.layer.is_some())
        && scene.actors.iter().all(|a| a.motion.overlays.is_empty())
    {
        return;
    }
    for (actor, a) in scene.actors.iter_mut().enumerate() {
        let m = &mut a.motion;
        let mut out = Playback::default();
        for clip in clips.iter().filter(|c| c.actor == actor && !c.muted()) {
            let Some(layer) = &clip.layer else { continue };
            let (lo, hi) = (clip.start, clip.end());
            for (i, lane) in clip.lanes.iter().enumerate() {
                let editing_base = !clip.projected(i);
                match (lane.absolute(clip), &layer.under[i]) {
                    (Lane::Face { name, keys, .. }, Lane::Face { keys: hidden, .. }) => {
                        let track = out.faces.entry(name.clone()).or_insert_with(|| Track {
                            base: m.faces.get(&name).cloned().unwrap_or_default(),
                            flags: vec![],
                            spans: vec![],
                        });
                        if !editing_base {
                            track
                                .base
                                .splice(span(&track.base, lo, hi, |k| k.frame), hidden.clone());
                        }
                        track.spans.push(Section {
                            lo,
                            hi,
                            keys,
                            flags: vec![],
                            editing_base,
                            blend:layer.blend,
                        });
                    }
                    (
                        Lane::Bone { name, keys, off },
                        Lane::Bone {
                            keys: hidden,
                            off: bits,
                            ..
                        },
                    ) => {
                        let track = out.bones.entry(name.clone()).or_insert_with(|| Track {
                            base: m.bones.get(&name).cloned().unwrap_or_default(),
                            flags: m.physics_off.get(&name).cloned().unwrap_or_default(),
                            spans: vec![],
                        });
                        if !editing_base {
                            track
                                .base
                                .splice(span(&track.base, lo, hi, |k| k.frame), hidden.clone());
                            track
                                .flags
                                .splice(span(&track.flags, lo, hi, |f| *f), bits.clone());
                        }
                        track.spans.push(Section {
                            lo,
                            hi,
                            keys,
                            flags: off,
                            editing_base,
                            blend:layer.blend,
                        });
                    }
                    _ => unreachable!(),
                }
            }
        }
        for t in out.bones.values_mut() {
            t.spans.sort_by_key(|s| s.lo);
        }
        for t in out.faces.values_mut() {
            t.spans.sort_by_key(|s| s.lo);
        }
        m.overlays = Arc::new(out);
    }
}

#[derive(Clone)]
pub(crate) struct Band {
    pub lo: u32,
    pub hi: u32,
    pub base: Vec<u32>,
    pub front: Vec<u32>,
    pub editing_base: bool,
}

impl Document {
    pub(crate) fn overlay_tracks(&self, t: &Target) -> Option<&Playback> {
        match t {
            Target::Bone(i, n) => self
                .scene
                .actors
                .get(*i)
                .map(|a| &*a.motion.overlays)
                .filter(|o| o.bones.contains_key(n)),
            Target::Face(i, n) => self
                .scene
                .actors
                .get(*i)
                .map(|a| &*a.motion.overlays)
                .filter(|o| o.faces.contains_key(n)),
            _ => None,
        }
    }

    pub(crate) fn clip_bands(&self, t: &Target) -> Vec<Band> {
        fn collect<K>(track: &Track<K>, frame: impl Fn(&K) -> u32) -> Vec<Band> {
            track
                .spans
                .iter()
                .map(|s| Band {
                    lo: s.lo,
                    hi: s.hi,
                    editing_base: s.editing_base,
                    base: track.base[span(&track.base, s.lo, s.hi, &frame)]
                        .iter()
                        .map(&frame)
                        .collect(),
                    front: s.keys.iter().map(&frame).collect(),
                })
                .collect()
        }
        match (self.overlay_tracks(t), t) {
            (Some(o), Target::Bone(_, n)) => collect(&o.bones[n], |k| k.frame),
            (Some(o), Target::Face(_, n)) => collect(&o.faces[n], |k| k.frame),
            _ => vec![],
        }
    }

    pub(super) fn create_motion(&mut self) -> Result<String> {
        ensure!(
            !self.has_drafts(),
            "未登録の変更を登録または破棄してください"
        );
        if let Some(reason) = self.clip_switch_hint(self.english_ui) {
            bail!("{reason}");
        }
        ensure!(
            !self.has_selected_controls(),
            "同じモデルのボーンか表情のキーを選択してください"
        );
        let mut clip = self.capture_from(CaptureSource::SelectedKeys)?;
        // The timing is displayed separately and can change after creation.
        if let Some(lane)=clip.lanes.first(){
            clip.name=if clip.lanes.len()==1{lane.name().to_owned()}
                else{format!("{} +{}",lane.name(),clip.lanes.len()-1)};
        }
        let index = self.clips.len();
        clip.layer = Some(Overlay::default());
        let (lo, hi) = (clip.start, clip.end());
        self.commit_clips(
            vec![(index, Some(clip))],
            Some(Action::MakeMotion),
            false,
            false,
            || Ok(()),
        )?;
        Ok(if self.english_ui {
            format!(
                "Motion clip created at {lo} – {hi} F. Expand the track to edit the original keys."
            )
        } else {
            format!(
                "{lo} – {hi} F にモーションクリップを作成しました。行を展開すると元の動きも編集できます"
            )
        })
    }

    pub(crate) fn configure_blend(&mut self,index:usize,blend:Blend)->Result<()> {
        if let Some(reason)=self.clip_track_blocker(self.english_ui){bail!("{reason}");}
        let mut next=self.clips.get(index).context("クリップを選択してください")?.clone();
        ensure!(blend.fit(next.duration)==blend,"開始側と終了側の合計をクリップの長さ以内にしてください");
        let layer=next.layer.as_mut().context("モーションクリップを選択してください")?;
        if layer.blend==blend{return Ok(())}
        layer.blend=blend;
        self.commit_clips(vec![(index,Some(next))],Some(Action::TrackEdit),false,false,||Ok(()))?;
        Ok(())
    }

    pub(super) fn toggle_motion(&mut self) -> Result<String> {
        if let Some(reason) = self.clip_track_blocker(self.english_ui) {
            bail!("{reason}");
        }
        let i = self
            .clip_state
            .current
            .context("クリップを選択してください")?;
        let mut next = self
            .clips
            .get(i)
            .context("クリップを選択してください")?
            .clone();
        let layer = next
            .layer
            .as_mut()
            .context("モーションクリップを選択してください")?;
        layer.muted = !layer.muted;
        layer.base.clear();
        let muted = layer.muted;
        self.commit_clips(
            vec![(i, Some(next))],
            Some(Action::TrackEdit),
            false,
            false,
            || Ok(()),
        )?;
        Ok(match (muted, self.english_ui) {
            (true, false) => "クリップを無効にして元の動きに戻しました",
            (false, false) => "クリップを有効にしました",
            (true, true) => "Clip disabled. Original motion restored.",
            (false, true) => "Clip enabled.",
        }
        .into())
    }

    // An exact selection of all keys in a placement moves the placement.
    // Do this before ordinary overwrite handling can drop destination keys.
    pub(crate) fn translate_motion_pick(
        &mut self,
        group: &crate::sheet::Group,
        delta: i32,
        adjustment: Option<(usize,f32)>,
    ) -> Result<bool> {
        if delta == 0 || group.is_empty() {
            return Ok(false);
        }
        let Some((index, clip)) = self.clips.iter().enumerate().find(|(_, c)| {
            c.layer.is_some()
                && !c.muted()
                && c.lanes.len() == group.len()
                && c.lanes.iter().enumerate().all(|(i, l)| {
                    c.projected(i)
                        && group.get(&l.target(c.actor)).is_some_and(|frames| {
                            frames.len() == l.len()
                                && frames.iter().enumerate().all(|(j, f)| {
                                    l.frame(j).is_some_and(|offset| *f == offset + c.start)
                                })
                        })
                })
        }) else {
            return Ok(false);
        };
        if let Some(reason) = self.clip_track_blocker(self.english_ui) {
            bail!("{reason}");
        }
        let mut next = if let Some((axis,offset))=adjustment{
            use crate::track::Channel;
            let mut c=clip.from_editor(self);
            for lane in &mut c.lanes{
                if lane.target(c.actor)!=self.target{continue}
                fn apply<K:Channel>(keys:&mut [K],axis:usize,offset:f32)->Result<()>{
                    for key in keys {
                        let value=key.value(axis)+offset;
                        ensure!(value.is_finite(),"変更後の値を確認してください");
                        key.set(axis,value);
                    }
                    Ok(())
                }
                match lane{
                    Lane::Face{keys,..}=>apply(keys,axis,offset)?,
                    Lane::Bone{keys,..}=>apply(keys,axis,offset)?,
                }
            }
            c
        }else{clip.clone()};
        let start = clip
            .start
            .checked_add_signed(delta)
            .context("クリップの開始は 0 F 以降にしてください")?;
        next.reposition(start, clip.actor)?;
        self.commit_clips(
            vec![(index, Some(next))],
            Some(Action::TrackEdit),
            false,
            false,
            || Ok(()),
        )?;
        Ok(true)
    }

    // Selecting a row changes the editable projection, never the authored
    // motion, the modified indicator or the undo/redo stacks.
    pub(crate) fn original_rows(&self) -> BTreeSet<Target> {
        let mut out = BTreeSet::new();
        for clip in &self.clips {
            if let Some(layer) = &clip.layer {
                for &i in &layer.base {
                    out.insert(clip.lanes[i].target(clip.actor));
                }
            }
        }
        out
    }

    pub(crate) fn restore_motion_rows(&mut self, rows: &BTreeSet<Target>) {
        let current = self.original_rows();
        for target in current.symmetric_difference(rows) {
            self.project_row(target, rows.contains(target));
        }
    }

    fn project_row(&mut self, target: &Target, base: bool) {
        let mut track = Buffer::load(self, target);
        for clip in &mut self.clips {
            if clip.layer.is_none() || clip.muted() {
                continue;
            }
            let Some(i) = clip
                .lanes
                .iter()
                .position(|l| &l.target(clip.actor) == target)
            else {
                continue;
            };
            if base != clip.projected(i) {
                continue;
            }
            let hidden = track.segment(&clip.lanes[i], clip.start, clip.end(), !base);
            if base {
                track.restore_under(clip, i);
            } else {
                track.insert(clip, &clip.lanes[i]);
            }
            let layer = clip.layer.as_mut().unwrap();
            layer.under[i] = hidden;
            if base {
                layer.base.insert(i);
            } else {
                layer.base.remove(&i);
            }
            if let Some(draft) = &mut self.clip_state.draft
                && clip.id == draft.id
            {
                draft.layer.clone_from(&clip.layer);
            }
        }
        target.write(&mut self.scene, track.keys);
        if let Target::Bone(i, name) = target {
            let flags = &mut self.scene.actors[*i].motion.physics_off;
            if track.off.is_empty() {
                flags.remove(name);
            } else {
                flags.insert(name.clone(), track.off.into_iter().collect());
            }
        }
    }

    pub(crate) fn edit_motion_source(&mut self, target: &Target, base: bool) -> Result<()> {
        let switches = self.clips.iter().any(|c| {
            c.layer.is_some()
                && !c.muted()
                && c.lanes
                    .iter()
                    .enumerate()
                    .any(|(j, l)| &l.target(c.actor) == target && c.projected(j) == base)
        });
        if !switches {
            return Ok(());
        }
        if let Some(reason) = self.clip_track_blocker(self.english_ui) {
            bail!("{reason}");
        }
        self.project_row(target, base);
        self.timeline.clear_key_pick();
        self.sel.clear();
        self.preview_changed(true);
        refresh(&mut self.scene, &self.clips);
        Ok(())
    }

    // Flag edits are recorded after timing changes; keep them in the same
    // clip history entry even if the transform itself did not change.
    pub(crate) fn sync_motion_flags(&mut self, target: &Target) {
        if self.clip_state.editing_clip || self.overlay_tracks(target).is_none() {
            return;
        }
        let flags = self.bone_flags(target).to_vec();
        for (i, clip) in self.clips.iter_mut().enumerate() {
            if clip.layer.is_none() || clip.muted() {
                continue;
            }
            let Some(j) = clip
                .lanes
                .iter()
                .position(|l| &l.target(clip.actor) == target)
            else {
                continue;
            };
            if !clip.projected(j) {
                continue;
            }
            let Lane::Bone { keys, off, .. } = &clip.lanes[j] else {
                continue;
            };
            let new: Vec<_> = keys
                .iter()
                .filter_map(|k| {
                    flags
                        .binary_search(&(clip.start + k.frame))
                        .is_ok()
                        .then_some(k.frame)
                })
                .collect();
            if *off == new {
                continue;
            }
            let previous = clip.clone();
            if let Lane::Bone { off, .. } = &mut clip.lanes[j] {
                *off = new;
            }
            let state = &mut self.clip_state;
            if let Some(draft) = &mut state.draft
                && draft.id == clip.id
            {
                draft.lanes[j] = clip.lanes[j].clone();
            }
            let entry = state.edits.entry(self.changed).or_insert_with(|| History {
                old: vec![],
                new: vec![],
                lyrics: None,
                label: None,
                focus: state.current.map(|n| (n, state.selected_lane)),
            });
            if let Some((_, Some(next))) = entry
                .new
                .iter_mut()
                .find(|(_, c)| c.as_ref().is_some_and(|v| v.id == clip.id))
            {
                *next = clip.clone();
            } else {
                entry.old.push((i, Some(previous)));
                entry.new.push((i, Some(clip.clone())));
            }
        }
        while self.clip_state.edits.len() > crate::edit::HISTORY_LIMIT {
            self.clip_state.edits.pop_first();
        }
        refresh(&mut self.scene, &self.clips);
    }
    pub(crate) fn refresh_motion_preview(&mut self) {
        if !self.clips.iter().any(|c| c.layer.is_some()) {
            return;
        }
        let preview = self
            .clips
            .iter()
            .filter(|c| c.layer.is_some() && !c.muted())
            .map(|c| c.from_editor(self))
            .collect::<Vec<_>>();
        refresh(&mut self.scene, &preview);
    }
}

#[cfg(test)]
#[test]
fn blend_adjacent_rotations_cross_the_seam_without_sampling_hidden_keys(){
    let section=|lo,hi,x,head,tail|Section{
        lo,hi,flags:vec![],editing_base:false,
        keys:vec![BoneKey{frame:lo,pos:glam::Vec3::X*x,
            rot:Quat::from_rotation_y(x*0.1),..Default::default()}],
        blend:Blend{head,tail,smooth:true}
    };
    let track=Track{base:vec![],flags:vec![],spans:vec![section(0,9,2.,0,3),section(10,20,10.,3,0)]};
    let (p,q)=track.pose(9.5);
    assert!((p.x-6.).abs()<0.0001 && q.abs_diff_eq(Quat::from_rotation_y(0.6),0.0001));
    assert_eq!(track.pose(6.).0.x,2.);
    assert_eq!(track.pose(13.).0.x,10.);
    assert!(track.pose(9.).0.x<6. && track.pose(10.).0.x>6.);
    assert!(track.pose(7.).0.x<2.+8./7.);
    let small=Blend{head:8,tail:8,smooth:true}.fit(6);
    assert_eq!((small.head,small.tail),(3,3));
}
