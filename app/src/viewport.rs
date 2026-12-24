/// Match the work camera's first fit to the posed geometry without ever
/// modifying the authored output camera or sampling the animation twice.
pub(crate) fn initial_work_camera(
    poses: &[crate::scene::Pose],
    doc: &crate::edit::Document,
    aspect: f32,
) -> Option<crate::scene::Camera> {
    use glam::Vec3;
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
    use crate::scene;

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
