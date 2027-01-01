//! MME animated resources use absolute time. Selecting the frame by its
//! presentation interval keeps scrubbing, reordering and random access stable.
use super::*;
#[path = "apng.rs"]
mod apng;
use wgpu as g;

#[derive(Clone, Copy, Default)]
pub(super) enum Clock {
    #[default]
    Timeline,
    Constant(f32),
    Bound(iteration::Scalar),
}
#[derive(Clone)]
pub(super) struct Playback {
    pub seek: String,
    pub clock: Clock,
    pub offset: f32,
    pub speed: f32,
}
impl Playback {
    fn instant(&self, data: &FrameData) -> Result<f64> {
        let t = match self.clock {
            Clock::Timeline => data[0][2],
            Clock::Constant(v) => v,
            Clock::Bound(value) => value.value(data),
        };
        ensure!(
            t.is_finite() && self.offset.is_finite() && self.speed.is_finite(),
            "アニメーションの再生時刻が不正です"
        );
        Ok((f64::from(t) - f64::from(self.offset)).max(0.) * f64::from(self.speed))
    }
}

fn index(ends: &[f64], t: f64) -> usize {
    let duration = *ends.last().unwrap();
    // Frame times passed by the host are f32. Keep a boundary stable even
    // for an exact multiple such as the sixth 100 ms sample.
    let t = (t + 1e-7).rem_euclid(duration);
    ends.partition_point(|end| *end <= t).min(ends.len() - 1)
}

struct Movie {
    play: Playback,
    ends: Vec<f64>,
    player: apng::Player,
    texture: g::Texture,
    max_buffer: u64,
    current: std::sync::Mutex<Option<usize>>,
}
#[derive(Default)]
pub(super) struct Resources {
    movies: HashMap<(usize, String), Movie>,
}
impl Resources {
    pub(super) fn bind(
        &mut self,
        device: &g::Device,
        compiler: &compiler::Slang,
        fx: &effect::Effect,
        id: usize,
        name: &str,
    ) -> Result<(g::Texture, g::TextureView)> {
        let key = (id, name.to_owned());
        if let Some(movie) = self.movies.get(&key) {
            return Ok((
                movie.texture.clone(),
                movie.texture.create_view(&Default::default()),
            ));
        }
        self.movies.try_reserve(1)?;
        let path = &fx.resources[name];
        let input = fs::File::open(path)?;
        let length = input.metadata()?.len();
        let (player, ends) = apng::Player::open(
            input,
            length,
            device.limits().max_texture_dimension_2d,
            |bytes| compiler.identify(path, bytes),
        )
        .with_context(|| format!("ANIMATEDTEXTURE {name}"))?;
        let (width, height) = (player.width, player.height);
        let max = 1 + width.max(height).ilog2();
        let levels = match fx.levels[name] {
            0 => max,
            n => n.min(max),
        };
        let texture = asset::allocate(
            device,
            &g::TextureDescriptor {
                label: Some(name),
                size: g::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format: g::TextureFormat::Rgba8Unorm,
                usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )?;
        let view = texture.create_view(&Default::default());
        self.movies.insert(
            key,
            Movie {
                play: fx.animations[name].clone(),
                player,
                ends,
                texture: texture.clone(),
                max_buffer: device.limits().max_buffer_size,
                current: Default::default(),
            },
        );
        Ok((texture, view))
    }
    pub(super) fn update(&self, q: &g::Queue, data: &FrameData) -> Result<()> {
        for m in self.movies.values() {
            let i = index(&m.ends, m.play.instant(data)?);
            let mut current = m
                .current
                .lock()
                .map_err(|_| anyhow::anyhow!("FX animation"))?;
            if *current == Some(i) {
                continue;
            }
            let mut mip = m.player.at(i)?;
            for level in 0..m.texture.mip_level_count() {
                let (width, height) = mip.dimensions();
                asset::upload(
                    q,
                    &m.texture,
                    level,
                    [width, height, 1],
                    mip.as_raw(),
                    m.max_buffer,
                )?;
                if level + 1 < m.texture.mip_level_count() {
                    mip = image::imageops::thumbnail(&mip, (width / 2).max(1), (height / 2).max(1));
                }
            }
            *current = Some(i);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animation_checks_clock_inputs() {
        let mut play = Playback {
            seek: String::new(),
            clock: Clock::Constant(f32::MAX),
            offset: -f32::MAX,
            speed: f32::MAX,
        };
        let data = [[0.; 4]; ROWS];
        assert!(play.instant(&data).unwrap().is_finite());
        play.clock = Clock::Constant(f32::NAN);
        assert!(play.instant(&data).is_err());
    }

    #[test]
    fn variable_delays_and_reverse_seeks() {
        let ends = [0.1, 0.25, 0.5];
        assert_eq!(
            [0., 0.1, 0.25, 0.5, 0.49, -0.1, 0.60000002].map(|t| index(&ends, t)),
            [0, 1, 2, 0, 2, 2, 1]
        );
    }
}
