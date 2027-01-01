//! Plan private screen targets from the pass graph. A clear is a full
//! definition. A draw may blend, discard pixels or mask channels, so a
//! draw alone never makes the previous contents disposable.
use super::effect::{Effect, Step};
use super::iteration::Repeat;
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use wgpu as g;

#[derive(Default)]
pub(super) struct Storage {
    pub idle: BTreeSet<String>,
    pub reuse: BTreeMap<String, String>,
}

#[derive(Clone, Copy)]
struct Interval {
    start: usize,
    end: usize,
    private: bool,
}

impl Storage {
    pub fn plan(
        fx: &Effect,
        compiled: &[(usize, Result<String>)],
        companion: bool,
        format: impl Fn(&str) -> g::TextureFormat,
    ) -> Self {
        // Material commands can be reordered by subset. Shared targets and
        // child effects can be observed from outside this script.
        if fx.material
            || companion
            || fx.passes.iter().any(|p| p.mesh)
            || compiled.iter().any(|(_, shader)| shader.is_err())
        {
            return Self::default();
        }
        let mut pinned: BTreeSet<&str> = fx.shared.iter().map(String::as_str).collect();
        pinned.insert(&fx.scene);
        pinned.extend(fx.scenes.iter().map(|sub| sub.target.as_str()));
        pinned.extend(
            fx.samplers
                .iter()
                .filter(|s| s.load_only)
                .map(|s| s.texture.as_str()),
        );
        let mut ranges = BTreeMap::<&str, Interval>::new();
        let mut looping = 0;
        for (pc, step) in fx.steps.iter().enumerate() {
            let mut touch = |name: &str, clear| {
                let Some((key, _)) = fx.textures.get_key_value(name) else {
                    return;
                };
                let item = ranges.entry(key).or_insert(Interval {
                    start: pc,
                    end: pc,
                    private: clear,
                });
                item.end = pc;
                // A later iteration can read a value written by an earlier one.
                item.private &= looping == 0;
            };
            match step {
                Step::Color(names, _) => {
                    for name in names {
                        touch(name, true);
                    }
                }
                Step::Draw(i) => {
                    let pass = &fx.passes[*i];
                    touch(&pass.target, false);
                    for name in &pass.extra {
                        touch(name, false);
                    }
                    // Screen-only passes retain their original index. Use the
                    // bindings of these entry points, not all declarations.
                    let Some((index, Ok(code))) = compiled.get(*i) else {
                        return Self::default();
                    };
                    if i != index {
                        return Self::default();
                    }
                    for (slot, sampler) in fx.samplers.iter().enumerate() {
                        if code.contains(&format!("@binding({})", slot * 2 + 1)) {
                            touch(&sampler.texture, false);
                        }
                    }
                }
                Step::Repeat(Repeat::End) => looping -= 1,
                Step::Repeat(_) => looping += 1,
                Step::External | Step::Depth(..) => {}
            }
        }

        let mut plan = Self::default();
        let mut work = Vec::new();
        for name in fx.textures.keys() {
            if pinned.contains(name.as_str()) {
                continue;
            }
            match ranges.get(name.as_str()) {
                None => {
                    plan.idle.insert(name.clone());
                }
                Some(span) if span.private => work.push((span.start, span.end, name)),
                _ => {}
            }
        }
        work.sort_unstable();
        // Reuse by last use. Never alias two targets used in the same
        // pass, including a texture sampled from one of the render targets.
        let mut slots = HashMap::<_, BTreeSet<(usize, &str)>>::new();
        for (start, end, name) in work {
            let t = fx.textures[name];
            let levels = fx.levels.get(name).copied().unwrap_or(1);
            let key = (t.w, t.h, t.color.name, format(name), levels);
            let pool = slots.entry(key).or_default();
            let owner = if let Some(&(last, source)) = pool.first()
                && last < start
            {
                pool.pop_first();
                plan.reuse.insert(name.clone(), source.to_owned());
                source
            } else {
                name
            };
            pool.insert((end, owner));
        }
        plan
    }
}
