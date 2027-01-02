//! Read-only PMM exercise. Only the scene in memory is modified.
use super::*;
use crate::motion::{AccessoryKey, Actor, FaceKey};

fn rows(a: &Actor, p: &scene::Pose, ty: &str, item: &str) -> [[f32; 4]; 4] {
    let c = Control {
        origin: None,
        offscreen_owner: None,
        file: String::new(),
        item: item.into(),
        scalar: ty == "float",
        visible: ty == "bool",
        owner: false,
        current: false,
    };
    let mut data = [[f32::NAN; 4]; 4];
    c.actor(a, p, 30., &mut data);
    data
}

#[test]
#[ignore = "Set M3WE_MME_TEST_SCENE to a multi-model PMM with repeated accessories"]
fn pmmspec_control_values() -> Result<()> {
    let path = std::env::var_os("M3WE_MME_TEST_SCENE").context("M3WE_MME_TEST_SCENE")?;
    let mut s = project::open(Path::new(&path))?.0;
    let model = s
        .actors
        .iter()
        .position(|a| {
            !a.model.vertices.is_empty() && !a.model.morphs.is_empty() && !a.model.bones.is_empty()
        })
        .context("model")?;
    let prop = s
        .actors
        .iter()
        .position(|a| !a.accessory.is_empty())
        .context("accessory")?;
    let bone = s.actors[model]
        .model
        .bones
        .iter()
        .position(|b| b.pos.length() > 0.1)
        .context("joint")?;
    let bone_name = s.actors[model].model.bones[bone].name.clone();
    let morph = s.actors[model]
        .model
        .morphs
        .last()
        .context("expression")?
        .name
        .clone();
    s.actors[model].motion.faces.insert(
        morph.clone(),
        vec![FaceKey {
            frame: 30,
            value: 0.625,
        }],
    );
    let position = Vec3::new(-1.25, 2.75, -0.5);
    let angles = Vec3::new(-0.125, 0.5, -1.0);
    s.actors[prop].motion.hidden_all = false;
    s.actors[prop].accessory = vec![AccessoryKey {
        pos: position,
        rotation: angles,
        scale: -0.5,
        parent: Some((model, bone)),
        opacity: 0.,
        ..Default::default()
    }];
    let poses = scene::pose(&s, 30.);
    let read = |i: usize, ty: &str, item: &str| rows(&s.actors[i], &poses[i], ty, item);
    let xyz = |v: [f32; 4]| Vec3::new(v[0], v[1], v[2]);
    let parent = &poses[model];
    assert_eq!(read(model, "float", &morph)[0][0], 0.625);
    assert_eq!(read(model, "matrix", ""), Mat4::IDENTITY.to_cols_array_2d());
    let joint = Mat4::from_rotation_translation(parent.orientations[bone], parent.joints[bone]);
    assert_eq!(read(model, "matrix", &bone_name), joint.to_cols_array_2d());
    assert_eq!(
        xyz(read(model, "vector", &bone_name)[3]),
        parent.joints[bone]
    );
    for (name, value) in [
        ("X", position.x),
        ("Y", position.y),
        ("Z", position.z),
        ("Rx", angles.x),
        ("Ry", angles.y),
        ("Rz", angles.z),
        ("Si", -5.),
        ("", 5.),
        ("Tr", 0.),
    ] {
        assert!(
            (read(prop, "float", name)[0][0] - value).abs() < 0.00001,
            "{name}"
        );
    }
    assert_eq!(read(prop, "bool", "")[3][3], 1.);
    assert_eq!(xyz(read(prop, "vector", "XYZ")[3]), position);
    assert!(xyz(read(prop, "vector", "Rxyz")[3]).abs_diff_eq(angles, 1e-5));
    let world = Mat4::from_cols_array_2d(&read(prop, "matrix", ""));
    assert!(
        world
            .w_axis
            .truncate()
            .abs_diff_eq(joint.transform_point3(position), 1e-5)
    );
    assert_eq!(read(prop, "vector", "")[3], world.w_axis.to_array());
    for axis in [world.x_axis, world.y_axis, world.z_axis] {
        assert!((axis.length() - 5.).abs() < 0.0001);
    }
    let dummy = s
        .actors
        .iter()
        .position(|a| a.model.vertices.is_empty() && !a.model.bones.is_empty())
        .context("dummy")?;
    assert_eq!(
        read(dummy, "matrix", &s.actors[dummy].model.bones[0].name),
        Mat4::IDENTITY.to_cols_array_2d()
    );

    let name = |i: usize| {
        s.actors[i]
            .model
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let mut order = s.draw_order.clone();
    for i in 0..s.actors.len() {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    let (idx, file) = order
        .iter()
        .copied()
        .enumerate()
        .find_map(|(i, n)| {
            let key = name(n);
            order[..i]
                .iter()
                .any(|j| name(*j) == key)
                .then_some((i, key))
        })
        .context("repeated accessory")?;
    let prior = order[..idx].iter().copied().rfind(|i| name(*i) == file);
    let last = order.iter().copied().rfind(|i| name(*i) == file);
    assert_ne!(prior, last);
    assert_eq!(control_target(&s, &file, Some(order[idx])), prior);
    assert_eq!(control_target(&s, &file, Some(order[0])), last);
    s.actors[prop].accessory[0].hidden = true;
    s.actors[prop].accessory[0].opacity = 0.75;
    let pose = scene::pose(&s, 30.);
    assert_eq!(rows(&s.actors[prop], &pose[prop], "bool", "")[3][3], 0.);
    assert_eq!(
        rows(&s.actors[prop], &pose[prop], "float", "Tr")[0][0],
        0.75
    );
    Ok(())
}
