//! Receiver masks share a pose, camera, depth test and material cutouts with
//! the main image. RGB channels hold independent, premultiplied coverages.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelShadows {
    #[default]
    None,
    Together,
    Separate,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShadowOutput {
    pub ground: bool,
    pub split_ground: bool,
    pub caster: Option<usize>,
    pub models: ModelShadows,
    pub clean: bool,
    pub stages: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ShadowPass {
    Ground,
    GroundBy(usize),
    Stage,
    Models,
    Model(usize),
}
impl ShadowOutput {
    pub(crate) fn check(&self, s: &Scene) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        ensure!(
            self.stages
                .iter()
                .all(|&i| i < s.actors.len() && seen.insert(i)),
            "ステージに含めるモデルを選び直してください"
        );
        ensure!(
            self.caster
                .is_none_or(|i| i < s.actors.len() && self.is_model(s, i)),
            "影を落とすモデルを選び直してください"
        );
        Ok(())
    }
    fn is_model(&self, s: &Scene, i: usize) -> bool {
        let a = &s.actors[i];
        !a.model.vertices.is_empty()
            && !self.stages.contains(&i)
            && !a
                .model
                .path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("x"))
    }
    pub(crate) fn layers(&self, s: &Scene) -> Vec<ShadowPass> {
        let mut layers = Vec::new();
        if self.ground && !s.actors.is_empty() {
            if self.split_ground {
                for i in 0..s.actors.len() {
                    if self.is_model(s, i) && self.caster.is_none_or(|id| id == i) {
                        layers.push(ShadowPass::GroundBy(i))
                    }
                }
                if self.caster.is_none()
                    && s.actors
                        .iter()
                        .enumerate()
                        .any(|(i, a)| !a.model.vertices.is_empty() && !self.is_model(s, i))
                {
                    layers.push(ShadowPass::Stage);
                }
            } else {
                layers.push(ShadowPass::Ground)
            }
        }
        if self.models != ModelShadows::None {
            for i in 0..s.actors.len() {
                if !self.is_model(s, i) {
                    continue;
                }
                if self.models == ModelShadows::Together {
                    layers.push(ShadowPass::Models);
                    break;
                }
                layers.push(ShadowPass::Model(i));
            }
        }
        layers
    }
}

impl ShadowPass {
    pub(super) fn casters(self) -> crate::render::ShadowCasters {
        use crate::render::ShadowCasters;
        match self {
            Self::GroundBy(i) => ShadowCasters::Model(i),
            Self::Stage => ShadowCasters::Stage,
            _ => ShadowCasters::All,
        }
    }
    pub(super) fn channel(self) -> f32 {
        match self {
            Self::Ground | Self::GroundBy(_) | Self::Stage => 1.,
            Self::Models => 2.,
            Self::Model(i) => (i + 3) as f32,
        }
    }
    pub(super) fn label(self, s: &Scene) -> String {
        match self {
            Self::Ground => "影　地面・ステージ".into(),
            Self::GroundBy(i) => format!(
                "影　{:03}  {} → 地面・ステージ",
                i + 1,
                s.actors[i].model.name
            ),
            Self::Stage => "影　ステージ自身".into(),
            Self::Models => "影　モデル全体".into(),
            Self::Model(i) => format!("影　{:03}  {}", i + 1, s.actors[i].model.name),
        }
    }
    pub(super) fn path(
        self,
        s: &Scene,
        job: &Job,
        path: &Path,
        number: u32,
        digits: usize,
        folder: bool,
    ) -> PathBuf {
        let key = match self {
            Self::Ground => "ground".into(),
            Self::GroundBy(i) => format!(
                "ground_{:03}_{}",
                i + 1,
                matte_name(&s.actors[i].model.name)
            ),
            Self::Stage => "ground_stage".into(),
            Self::Models => "models".into(),
            Self::Model(i) => format!("{:03}_{}", i + 1, matte_name(&s.actors[i].model.name)),
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        if job.still() {
            return path.with_file_name(format!("{stem}_shadow_{key}.png"));
        }
        let dir = if folder {
            path.join("shadows")
        } else {
            path.with_file_name(format!("{stem}_shadows"))
        };
        dir.join(&key)
            .join(format!("shadow_{key}_{number:0digits$}.png"))
    }
}

impl Surface {
    pub(super) fn shadow_masks(
        &mut self,
        pose: &[scene::Pose],
        camera: &scene::Camera,
        layers: &[ShadowPass],
        upload: bool,
    ) -> Result<MaskChannels> {
        let renderer = self
            .renderer
            .as_mut()
            .context("影を受けるモデルがありません")?;
        // Receiver channels may share a pass only when they look up the
        // same shadow maps. The rest of the scene still occludes the floor.
        let casters = layers
            .first()
            .context("影の対象を選択してください")?
            .casters();
        let count = layers
            .iter()
            .take_while(|l| l.casters() == casters)
            .count()
            .min(if self.width * self.height > 8_388_608 {
                1
            } else {
                3
            });
        ensure!(count > 0, "シャドウマットの対象を選択してください");
        let ids = std::array::from_fn(|k| layers[k.min(count - 1)].channel());
        let mut view = *camera;
        view.aspect = self.width as f32 / self.height as f32;
        let cpu = if renderer.gpu_reduction {
            1
        } else {
            self.scale
        };
        let pixels = renderer.draw_shadow_channels(
            pose,
            &view,
            (self.width * cpu, self.height * cpu),
            self.scale / cpu,
            ids,
            casters,
            upload,
        )?;
        Ok(MaskChannels {
            pixels: media_image::resolve(pixels, self.width, self.height, cpu),
            count,
            channel: 2,
        })
    }
}

impl MaskChannels {
    // Opaque luma avoids applying coverage twice when the compositor uses
    // both alpha and luminance. The source is already depth/alpha weighted.
    pub(super) fn take_shadow(&mut self) -> Result<Vec<u8>> {
        let mut pixels = self.take().context("シャドウマットを取得できません")?;
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(pixels)
    }
}
