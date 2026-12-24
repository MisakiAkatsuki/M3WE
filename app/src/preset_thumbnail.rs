//! Compact, non-destructive drawings for the preset browser.
use super::*;

use glam::{Quat, Vec3};
type Point2 = (f32, f32);
type Stroke = Vec<Point2>;

#[derive(Debug)]
pub(crate) struct Cached {
    key: (u64, usize, u64, u32),
    strokes: Arc<Vec<Stroke>>,
}

impl Item {
    pub(crate) fn thumbnail(&self, d: &Document, gain: f32) -> Arc<Vec<Stroke>> {
        let strength = self.trial_strength(gain);
        let key = (d.mcp_id, d.actor, d.version, strength.to_bits());
        if let Ok(guard) = self.thumbnail.lock()
            && let Some(cached) = guard.as_ref().filter(|c| c.key == key)
        {
            return cached.strokes.clone();
        }
        let strokes = Arc::new(self.build_thumbnail(d, strength));
        if let Ok(mut cache) = self.thumbnail.lock() {
            *cache = Some(Cached { key, strokes: strokes.clone() });
        }
        strokes
    }

    fn build_thumbnail(&self, d: &Document, gain: f32) -> Vec<Stroke> {
        let data = &self.data;
        let (start, end, anchor) = self.span();
        let mut bones = HashMap::new();
        let mut face = None;
        if let Some(clip) = self.source_clip() {
            for lane in &clip.lanes {
                match lane {
                    Lane::Bone { name, keys, .. } => {
                        bones.insert(name.as_str(), keys.as_slice());
                    }
                    Lane::Face { keys, .. } if face.is_none() => {
                        face = Some(keys.as_slice());
                    }
                    _ => {}
                }
            }
        } else {
            for (name, key) in &data.bones {
                bones.insert(name.as_str(), std::slice::from_ref(key));
            }
            face = data.faces.values().next().map(Vec::as_slice);
        }
        if !bones.is_empty() && let Some(actor) = d.scene.actors.get(d.actor) {
            let figure = if data.vmd_fields {
                let table = crate::motion::VmdNames::new(&actor.model);
                let resolved = bones.iter().filter_map(|(name, keys)| {
                    table.lookup(false, name).map(|name| (name, *keys))
                }).collect();
                pose(&actor.model, &resolved, |_| anchor as f32, gain)
            } else {
                pose(&actor.model, &bones, |_| anchor as f32, gain)
            };
            if let Some(figure) = figure {
                return figure;
            }
        }
        if let Some(keys) = face {
            let value = |f: f32| (scene::face(keys, f) * gain).clamp(0., 1.);
            if start < end && keys.len() > 1 {
                let points = plot_samples(keys, |k| (k.frame, (k.value * gain).clamp(0., 1.)));
                return vec![points.into_iter().map(|(f, v)| {
                    let t = f.saturating_sub(start) as f32 / (end - start) as f32;
                    (0.07 + 0.86 * t, 0.86 - 0.72 * v)
                }).collect()];
            }
            return vec![curve(start, end, value)];
        }
        // Unmatched skeletons can still show the first track's motion.
        if let Some(keys) = bones.iter().min_by_key(|(name, _)| *name).map(|(_, keys)| *keys) {
            return vec![curve(start, end, |f| {
                let (p, q) = scene::bone(keys, f);
                (p.length().max((1. - q.w.abs()).abs().sqrt()) * gain).clamp(0., 1.)
            })];
        }
        Vec::new()
    }
}

fn curve(start: u32, end: u32, sample: impl Fn(f32) -> f32) -> Stroke {
    let steps = (end - start).clamp(1, 64);
    (0..=steps).map(|i| {
        let t = i as f32 / steps as f32;
        (0.07 + 0.86 * t, 0.86 - 0.72 * sample(start as f32 + t * (end - start) as f32))
    }).collect()
}

pub(super) struct PoseSample {
    key: (u64, usize, u64, u32, u32),
    strokes: Option<Arc<Vec<Stroke>>>,
}

impl PlotCache {
    // Cache just the active sample. The catalog's anchor drawing stays intact.
    pub(crate) fn figure(
        &self, item: &Item, d: &Document, gain: f32, frames: u32, at: u32,
    ) -> Option<Arc<Vec<Stroke>>> {
        let actor = d.scene.actors.get(d.actor)?;
        let clip = item.source_clip()?;
        self.rows(item, gain);
        let mut cache = self.0.borrow_mut();
        let plot = cache.as_mut()?;
        let key = (d.mcp_id, d.actor, d.version, frames, at);
        if let Some(sample) = &plot.figure && sample.key == key {
            return sample.strokes.clone();
        }
        let bones = clip.lanes.iter().filter_map(|lane| match lane {
            Lane::Bone { name, keys, .. } if !keys.is_empty() =>
                Some((name.as_str(), keys.as_slice())),
            _ => None,
        }).collect();
        let scale = |f| scaled_frame(f, clip.duration, frames);
        let strokes = pose(&actor.model, &bones, |keys| {
            source_frame(keys, |k| k.frame, scale, at as f32)
        }, plot.strength).map(Arc::new);
        plot.figure = Some(PoseSample { key, strokes: strokes.clone() });
        strokes
    }
}

// Project just the relevant parent chains. This is independent of the live
// scene's playback, IK solver and physics cache. No mesh is skinned here.
fn pose(
    model: &crate::model::Model,
    tracks: &HashMap<&str, &[BoneKey]>,
    sample: impl Fn(&[BoneKey]) -> f32,
    gain: f32,
) -> Option<Vec<Stroke>> {
    let bones = &model.bones;
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    let mut world = HashMap::<usize, (Vec3, Quat)>::new();
    let mut edges = Vec::new();
    let mut matched = false;
    let mut head = None;
    for (i, b) in bones.iter().enumerate() {
        let landmark = matches!(b.name.as_str(), "頭" | "首" | "左手首" | "右手首" | "左足首" | "右足首");
        if !landmark && !tracks.contains_key(b.name.as_str()) {
            continue;
        }
        let mut cursor = Some(i);
        while let Some(j) = cursor.filter(|&j| j < bones.len() && seen.insert(j)) {
            chain.push(j);
            cursor = bones[j].parent;
        }
        while let Some(j) = chain.pop() {
            let bone = &bones[j];
            let mut pos = bone.pos;
            let mut rot = Quat::IDENTITY;
            if let Some(keys) = tracks.get(bone.name.as_str()) {
                let (offset, q) = scene::bone(keys, sample(keys));
                pos += offset * gain;
                rot = Quat::IDENTITY.slerp(q, gain).normalize();
                matched = true;
            }
            if let Some(p) = bone.parent
                && let Some(&(parent, rotation)) = world.get(&p)
            {
                pos = parent + rotation * (pos - bones[p].pos);
                rot = rotation * rot;
                // A control from the floor origin to the pelvis otherwise
                // reads as a third leg. Keep its transform for descendants.
                let control = matches!(bone.name.as_str(), "センター" | "グルーブ")
                    && matches!(bones[p].name.as_str(), "全ての親" | "センター" | "親");
                if !control {
                    edges.push((parent, pos));
                }
            }
            if !pos.is_finite() || !rot.is_finite() {
                return None;
            }
            if bone.name == "頭" {
                head = Some(pos);
            }
            world.insert(j, (pos, rot));
        }
    }
    if !matched || edges.is_empty() {
        return None;
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for &(a, b) in &edges {
        min = min.min(a).min(b);
        max = max.max(a).max(b);
    }
    let mid = (max + min) * 0.5;
    let scale = (56. / (max.x - min.x).max(0.1)).min(29. / (max.y - min.y).max(0.1));
    let project = |v: Vec3| (0.5 + (v.x - mid.x) * scale / 64., 0.55 - (v.y - mid.y) * scale / 38.);
    let mut lines: Vec<_> = edges.into_iter().map(|(a,b)| vec![project(a), project(b)]).collect();
    if let Some(h) = head {
        let (x, y) = project(h);
        lines.push((0..=12).map(|i| {
            let t = i as f32 * std::f32::consts::TAU / 12.;
            (x + 0.041 * t.cos(), y - 0.064 + 0.069 * t.sin())
        }).collect());
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_follow_blink_strength_and_model_pose_without_editing() -> Result<()> {
        let d = Document::new(crate::test_scene::scene(), None);
        let blink = blink()?;
        let closed = blink.thumbnail(&d, 1.);
        // Expression thumbnails use a single weight curve, including blinks.
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].len(), 4);
        assert!(closed[0][1].1 < closed[0][0].1);
        assert_eq!(closed[0][1].1, closed[0][2].1);
        assert!(Arc::ptr_eq(&closed, &blink.thumbnail(&d, 1.)));
        let partial = blink.thumbnail(&d, 0.3);
        assert!(!Arc::ptr_eq(&partial, &closed));
        assert_eq!(partial.len(), 1);
        assert!(partial[0][1].1 > closed[0][1].1 && partial[0][1].1 < partial[0][0].1);
        let clip = d.capture_current_preset_pose()?;
        let item = from_clip(clip, "検証モデル".into(), String::new(), false)?;
        let figure = item.thumbnail(&d, 1.);
        assert!(figure.len() > 5);
        let graph = PlotCache::default();
        let preview = graph.figure(&item, &d, 1., 0, 0).unwrap();
        assert_eq!(preview, figure);
        assert!(Arc::ptr_eq(&preview, &graph.figure(&item, &d, 1., 0, 0).unwrap()));
        assert!(Arc::ptr_eq(&figure, &item.thumbnail(&d, 1.)));
        assert!(figure.iter().flatten().all(|&(x,y)| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)));
        assert!(d.undo.is_empty());
        Ok(())
    }
}
