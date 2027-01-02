//! GPU storage for logical render targets longer than a texture edge.
//! FX scripts, uniforms and diagnostics retain the declared dimensions.
use super::effect::{Effect, Sample, Texture};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pages {
    logical: [u32; 2],
    axis: usize,
    length: u32,
    pub(super) count: u32,
}

impl Pages {
    fn plan(logical: [u32; 2], limit: u32) -> Option<Self> {
        let axis = usize::from(logical[1] > logical[0]);
        if limit == 0 || logical[axis] <= limit || logical[1 - axis] == 0 {
            return None;
        }
        let count = logical[axis].div_ceil(limit);
        if logical[1 - axis].checked_mul(count)? > limit {
            return None;
        }
        Some(Self {
            logical,
            axis,
            length: logical[axis].div_ceil(count),
            count,
        })
    }

    fn physical(self) -> [u32; 2] {
        let mut size = self.logical;
        size[self.axis] = self.length;
        size[1 - self.axis] *= self.count;
        size
    }

    // Quad positions cover one page of the physical surface. Interpolate
    // the original UVs over that rectangle, omitting padding in the tail.
    pub(super) fn corner(self, page: u32, mut p: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        let (a, b) = (self.axis, 1 - self.axis);
        let start = page * self.length;
        let len = self.length.min(self.logical[a] - start);
        let mut uv = p;
        uv[a] = (start as f32 + p[a] * len as f32 - 0.5) / self.logical[a] as f32;
        uv[b] -= 0.5 / self.logical[b] as f32;
        p[a] *= len as f32 / self.length as f32;
        p[b] = (page as f32 + p[b]) / self.count as f32;
        (p, uv)
    }

    fn read(self, i: usize, sampler: &Sample) -> String {
        use wgpu::AddressMode::*;
        let mut code = format!("float2 mmeUV{i}(float2 uv){{");
        for (coord, mode) in ["x", "y"].into_iter().zip(sampler.address) {
            let x = format!("uv.{coord}");
            match mode {
                Repeat => code += &format!("{x}=frac({x});"),
                MirrorRepeat => code += &format!("{x}=1-abs(frac({x}*0.5)*2-1);"),
                // The sampler wrapper calculates border coverage separately.
                _ => code += &format!("{x}=saturate({x});"),
            }
        }
        let [w, h] = self.logical;
        let [sw, sh] = self.physical();
        let (a, b) = if self.axis == 1 {
            ("y", "x")
        } else {
            ("x", "y")
        };
        let len = self.length;
        let stride = self.logical[1 - self.axis];
        code += &format!(
            "uint2 n=min(uint2(uv*float2({w},{h})),uint2({w}-1,{h}-1));\
            n.{b}+=(n.{a}/{len}u)*{stride}u;n.{a}=n.{a}%{len}u;\
            return (float2(n)+0.5)/float2({sw},{sh});}}\n"
        );
        code
    }
}

impl Effect {
    pub(super) fn page_buffers(&mut self, limit: u32) {
        for (name, t) in &self.textures {
            let Some(layout) = Pages::plan([t.w, t.h], limit) else {
                continue;
            };
            // This layout is exact for point reads and Draw=Buffer updates.
            // Native sampling across tiles would mix unrelated edges for
            // bilinear or mipmapped images. Keep those on the normal path
            // with its explicit hardware error, never resize the image.
            if self.shared.contains(name)
                || self.scene == *name
                || self.levels.get(name).copied().unwrap_or(1) != 1
                || self.scenes.iter().any(|s| s.target == *name)
                || !self.samplers.iter().any(|s| s.texture == *name)
                || self
                    .samplers
                    .iter()
                    .any(|s| s.texture == *name && (s.filtering() || s.load_only))
            {
                continue;
            }
            let mut draws = self
                .passes
                .iter()
                .filter(|p| p.target == *name || p.extra.contains(name))
                .peekable();
            if draws.peek().is_none() || draws.any(|p| p.mesh) {
                continue;
            }
            self.pages.insert(name.clone(), layout);
        }
    }

    pub(super) fn physical_target(&self, name: &str, t: Texture) -> Texture {
        if let Some(layout) = self.pages.get(name) {
            let [w, h] = layout.physical();
            Texture { w, h, ..t }
        } else {
            t
        }
    }

    pub(super) fn physical_depth(&self, w: u32, h: u32) -> (u32, u32) {
        self.pages
            .values()
            .find(|layout| layout.logical == [w, h])
            .map_or((w, h), |layout| layout.physical().into())
    }

    pub(super) fn uv_prelude(&self, i: usize, sampler: &Sample) -> String {
        self.pages.get(&sampler.texture).map_or_else(
            || format!("#define mmeUV{i}(p) (p)\n"),
            |layout| layout.read(i, sampler),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Pages;

    #[test]
    fn page_layout_preserves_pixel_centers_and_partial_pages() {
        for (size, limit, storage) in [
            ([1, 30000], 16384, [2, 15000]),
            ([33, 2], 16, [11, 6]),
            ([3, 38], 13, [9, 13]),
        ] {
            let p = Pages::plan(size, limit).unwrap();
            assert_eq!(p.physical(), storage);
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let mut n = [x, y];
                    let tile = n[p.axis] / p.length;
                    n[p.axis] %= p.length;
                    n[1 - p.axis] += tile * size[1 - p.axis];
                    let (lo, uv0) = p.corner(tile, [0., 0.]);
                    let (hi, uv1) = p.corner(tile, [1., 1.]);
                    for a in 0..2 {
                        let center = (n[a] as f32 + 0.5) / storage[a] as f32;
                        assert!(lo[a] < center && center < hi[a]);
                        let t = (center - lo[a]) / (hi[a] - lo[a]);
                        let idx = (uv0[a] + (uv1[a] - uv0[a]) * t) * size[a] as f32;
                        assert_eq!(idx.round() as u32, [x, y][a]);
                    }
                }
            }
        }
        assert_eq!(Pages::plan([1, 16384], 16384), None);
        assert_eq!(Pages::plan([u32::MAX, u32::MAX], 16384), None);
    }
}
