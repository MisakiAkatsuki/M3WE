use crate::{motion::Scene, scene::Camera};
use glam::Vec3;

/// Fallback for the first camera only. A loaded motion, even a single key,
/// takes precedence; the initial framing never appears as an editable key.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Framing {
    pub target: Vec3,
    pub distance: f32,
}

const FILL: f32 = 0.88;

fn fit_distance(half: Vec3, aspect: f32, tan: f32) -> f32 {
    // The nearest face of a deep or wide model must fit too.
    half.z + half.y.max(half.x / aspect) / (tan * FILL)
}

impl Scene {
    /// Called once on raw model import, never when opening a saved scene.
    pub(crate) fn frame_first_model(&mut self) {
        let [actor] = self.actors.as_slice() else { return };
        if !actor.accessory.is_empty() || !self.camera.is_empty() || self.rig.cameras.len() != 1
            || !self.rig.targets.is_empty() || !self.rig.motion.is_empty() || !self.rig.cuts.is_empty()
        {
            return;
        }
        let aspect = self.width.max(1) as f32 / self.height.max(1) as f32;
        let camera = Camera::default();
        let tan = (camera.fov.to_radians() * 0.5).tan();
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        let mut fits = true;
        let model = &actor.model;
        let mut first = 0;
        // Ignore unused vertices and hidden outfits. Test the actual points
        // against the default camera, not the corners of an oversized box.
        for mat in &model.materials {
            let end = first + mat.count as usize;
            let Some(indices) = model.indices.get(first..end) else { return };
            first = end;
            if mat.diffuse.w <= 0. { continue; }
            for &index in indices {
                let Some(vertex) = model.vertices.get(index as usize) else { return };
                let p = vertex.pos;
                if !p.is_finite() { continue; }
                lo = lo.min(p);
                hi = hi.max(p);
                let offset = p - camera.target;
                let depth = offset.z - camera.distance;
                fits &= depth > 0.1 && depth < 10000.
                    && offset.y.abs().max(offset.x.abs() / aspect) <= 0.9 * depth * tan;
            }
        }
        let half = (hi - lo) * 0.5;
        if !half.is_finite() || half.x.max(half.y) < 0.0001 { return; }
        let target = lo + half;
        let distance = fit_distance(half, aspect, tan).max(1.);
        // Keep the familiar default composition for regular-sized models.
        // A short character or a small prop would occupy too little of it.
        let depth = target.z - camera.target.z - camera.distance;
        if fits && half.y.max(half.x / aspect) >= 0.55 * depth * tan { return; }
        if target.is_finite() && distance + half.z < 10000. {
            self.rig.framing = Some(Framing { target, distance: -distance });
        }
    }
}

/// Match the work camera's first fit to the posed geometry without ever
/// modifying the authored output camera or sampling the animation twice.
pub(crate) fn initial_work_camera(
    poses: &[crate::scene::Pose],
    doc: &crate::edit::Document,
    aspect: f32,
) -> Option<crate::scene::Camera> {
    let visible = poses
        .iter()
        .enumerate()
        .filter(|(i, p)| p.opacity > 0. && !doc.hidden_in_work_view(*i));
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for p in visible
        .clone()
        .flat_map(|(_, p)| &p.positions)
        .filter(|p| p.is_finite())
    {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    if !lo.is_finite() {
        for p in visible
            .flat_map(|(_, p)| &p.joints)
            .filter(|p| p.is_finite())
        {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
    }
    let size = hi - lo;
    if !size.is_finite() {
        return None;
    }
    let distance = (size.max_element().max(0.001) * 0.8)
        .max(size.y + size.z * 0.12)
        .max((size.x + size.z * 0.22) / aspect.max(0.25))
        * 2.12;
    let tan = (Camera::default().fov.to_radians() * 0.5).tan();
    let distance = distance.max(fit_distance(size * 0.5, aspect.max(0.001), tan));
    Some(crate::scene::Camera {
        target: (lo + hi) * 0.5,
        rotation: Vec3::ZERO,
        distance: -distance.clamp(1., 9999.),
        aspect,
        ..Default::default()
    })
}
pub(crate) fn widen(camera: &mut crate::scene::Camera, overscan: f32) {
    camera.output_fov = camera.fov;
    let half_angle = camera.fov.clamp(0.1, 179.0).to_radians() * 0.5;
    camera.fov = 2.0 * (half_angle.tan() * overscan).atan().to_degrees();
}

#[cfg(test)]
mod tests {
    use crate::{edit::Document, model::{Material, Model, Vertex}, motion::Actor, scene, track::Target};
    use glam::Vec3;

    fn model(lo: Vec3, hi: Vec3) -> Actor {
        let mut model = Model::default();
        for pos in [lo, hi, Vec3::new(hi.x, hi.y, lo.z), Vec3::splat(500.)] {
            model.vertices.push(Vertex { pos, ..Default::default() });
        }
        model.indices = vec![0, 1, 2, 3, 3, 3];
        model.materials = vec![
            Material { count: 3, diffuse: glam::Vec4::ONE, ..Default::default() },
            Material { count: 3, ..Default::default() },
        ];
        Actor { model, motion: Default::default(), accessory: vec![] }
    }

    #[test]
    fn initial_camera_fits_tall_wide_small_and_offset_models() {
        for (width, height, size) in [
            (1920, 1080, Vec3::new(2., 32., 5.)),
            (720,  1280, Vec3::new(18., 8., 8.)),
            (1920, 1080, Vec3::new(0.5, 1., 0.4)),
        ] {
            let mut s = scene::new_project();
            s.width = width;
            s.height = height;
            let lo = Vec3::new(-4., 1., -2.);
            s.actors.push(model(lo, lo + size));
            s.frame_first_model();
            assert!(s.camera.is_empty());
            let cam = scene::view(&s, 0.);
            assert_eq!(cam.target, lo + size * 0.5);
            let matrix = crate::render::camera_matrix(&cam, cam.aspect);
            for v in s.actors[0].model.vertices.iter().take(3) {
                let p = matrix.project_point3(v.pos);
                assert!(p.x.abs().max(p.y.abs()) < 0.9 && (0.0..1.0).contains(&p.z), "{p:?}");
            }
        }
    }

    #[test]
    fn initial_camera_preserves_existing_composition_and_empty_tracks() {
        let mut s = scene::new_project();
        s.actors.push(model(Vec3::ZERO, Vec3::new(2., 20., 2.)));
        s.frame_first_model();
        assert!(s.rig.framing.is_none());
        let mut d = Document::new_blank();
        let large = model(Vec3::ZERO, Vec3::new(6., 40., 6.));
        d.append_actor(large.clone(), true, false);
        let view = scene::view(&d.scene, 0.);
        assert_eq!(view.target.y, 20.);
        assert!(d.scene.camera.is_empty());
        assert_eq!(Target::Camera.values_at(&d.scene, 15)[6], view.distance);
        d.history(false);
        assert!(d.scene.rig.framing.is_none());
        d.history(true);
        assert_eq!(scene::view(&d.scene, 0.).distance, view.distance);
        d.append_actor(model(Vec3::ZERO, Vec3::splat(0.5)), true, false);
        assert_eq!(scene::view(&d.scene, 0.).distance, view.distance);
        Target::Camera.insert_key(&mut d.scene, 15, 0, 3., crate::track::Insertion::Linear).unwrap();
        assert_eq!(d.scene.camera.len(), 1);
        let key = d.scene.camera.pop().unwrap();
        assert_eq!((key.frame, key.target.y, key.distance), (15, 20., view.distance));
        let mut authored = Document::new_blank();
        authored.scene.camera.push(key.clone());
        authored.append_actor(large, true, false);
        assert!(authored.scene.rig.framing.is_none());
        assert_eq!(authored.scene.camera, [key]);
    }

    #[test]
    fn first_work_view_faces_forward_without_changing_output() {
        let mut scene = crate::test_scene::scene();
        let rotation = glam::Vec3::new(0.2, 0.3, 0.1);
        scene.camera = vec![crate::motion::CameraKey { rotation, ..Default::default() }];
        let doc = crate::edit::Document::new(scene, None);
        let poses = scene::pose(&doc.scene, 0.);
        let work = super::initial_work_camera(&poses, &doc, 16. / 9.).unwrap();
        assert_eq!(work.rotation, glam::Vec3::ZERO);
        assert!(work.target.is_finite() && work.distance < 0.);
        assert_eq!(doc.scene.camera[0].rotation, rotation);
    }
}
