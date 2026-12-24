//! Synthetic channels and a flat test surface for editor and rendering tests.
//! Compiled only for tests. No character or sample project is embedded.
use crate::{model::*, motion::*, scene};
use glam::{Quat, Vec3, vec3};
use std::{fs, io::Write, path::PathBuf};

fn bone(model: &mut Model, name: &str, parent: Option<usize>, pos: Vec3) -> usize {
    let id = model.bones.len();
    model.bones.push(Bone {
        name: name.into(),
        pos,
        parent,
        movable: id <= 1,
        ..Default::default()
    });
    id
}

fn model() -> Model {
    let mut m = Model {
        name: "検証モデル".into(),
        english_name: "Test rig".into(),
        ..Default::default()
    };
    let root = bone(&mut m, "全ての親", None, Vec3::ZERO);
    let center = bone(&mut m, "センター", Some(root), Vec3::Y * 6.);
    let lower = bone(&mut m, "下半身", Some(center), Vec3::Y * 6.5);
    let upper = bone(&mut m, "上半身", Some(center), Vec3::Y * 7.);
    let neck = bone(&mut m, "首", Some(upper), Vec3::Y * 10.);
    let head = bone(&mut m, "頭", Some(neck), Vec3::Y * 11.);
    for (side, sign) in [("左", 1.), ("右", -1.)] {
        let mut joint = upper;
        for (name, x, y) in [
            ("肩", 1., 9.),
            ("腕", 2., 9.),
            ("ひじ", 3., 8.),
            ("手首", 4., 7.),
        ] {
            joint = bone(
                &mut m,
                &format!("{side}{name}"),
                Some(joint),
                vec3(sign * x, y, 0.),
            );
        }
        for (i, name) in ["親指", "人指", "中指", "薬指", "小指"].iter().enumerate() {
            let digits = if i == 0 {
                ["０", "１"]
            } else {
                ["１", "２"]
            };
            let mut parent = joint;
            for (j, digit) in digits.iter().enumerate() {
                let p = vec3(sign * (4.2 + 0.3 * j as f32), 6.5 + 0.1 * i as f32, 0.);
                parent = bone(&mut m, &format!("{side}{name}{digit}"), Some(parent), p);
            }
        }
        let leg = bone(
            &mut m,
            &format!("{side}足"),
            Some(lower),
            vec3(sign, 6., 0.),
        );
        let knee = bone(
            &mut m,
            &format!("{side}ひざ"),
            Some(leg),
            vec3(sign, 3., -0.1),
        );
        bone(
            &mut m,
            &format!("{side}足首"),
            Some(knee),
            vec3(sign, 1., 0.),
        );
    }
    for (x, y, id) in [
        (-2., 1., lower),
        (2., 1., lower),
        (2., 13., head),
        (-2., 13., head),
    ] {
        m.vertices.push(Vertex {
            pos: vec3(x, y, 0.),
            normal: -Vec3::Z,
            bones: [id, 0, 0, 0],
            weights: [1., 0., 0., 0.],
            edge_scale: 1.,
            ..Default::default()
        });
    }
    m.indices.extend([0, 2, 1, 0, 3, 2]);
    for i in 0..2 {
        m.materials.push(Material {
            name: format!("材質{i}"),
            count: 3,
            diffuse: Vec3::splat(0.8).extend(1.),
            ambient: Vec3::splat(0.3),
            edge: true,
            edge_size: 0.5,
            edge_color: Vec3::ZERO.extend(1.),
            double_sided: true,
            ..Default::default()
        });
    }
    for (panel, name) in [
        (2, "まばたき"),
        (2, "笑い"),
        (2, "ウィンク"),
        (2, "ウィンク右"),
        (3, "あ"),
        (3, "い"),
        (3, "う"),
        (3, "え"),
        (3, "お"),
        (1, "怒り"),
        (1, "困る"),
    ] {
        m.morphs.push(Morph {
            name: name.into(),
            kind: 1,
            panel,
            offsets: vec![(2, Vec3::Y * -0.25)],
            ..Default::default()
        });
    }
    m.morph_order = (0..m.morphs.len()).collect();
    m.hierarchy = (0..m.bones.len()).collect();
    m.deform_order = m.hierarchy.clone();
    for (name, lo, hi) in [
        ("体", 0, 6),
        ("左腕", 6, 10),
        ("左手", 10, 20),
        ("左足", 20, 23),
        ("右腕", 23, 27),
        ("右手", 27, 37),
        ("右足", 37, 40),
    ] {
        m.groups.push(DisplayGroup {
            name: name.into(),
            bones: (lo..hi).collect(),
            ..Default::default()
        });
    }
    m.groups.push(DisplayGroup {
        name: "表情".into(),
        faces: m.morph_order.clone(),
        ..Default::default()
    });

    m
}

// Tests of file-backed projects must exercise the real PMX reference path.
// Only channel metadata is needed when reloading the saved motion.
pub struct ModelFile(PathBuf);
impl ModelFile {
    pub fn attach(scene: &mut Scene) -> anyhow::Result<Self> {
        fn text(out: &mut Vec<u8>, s: &str) {
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.as_bytes());
        }
        let model = &mut scene.actors[0].model;
        let mut pmx = b"PMX ".to_vec();
        pmx.extend(2.0_f32.to_le_bytes());
        pmx.extend([8, 1, 0, 1, 1, 1, 1, 1, 1]);
        for value in [model.name.as_str(), model.english_name.as_str(), "", ""] {
            text(&mut pmx, value);
        }
        pmx.extend([0; 16]);
        pmx.extend((model.bones.len() as u32).to_le_bytes());
        for b in &model.bones {
            text(&mut pmx, &b.name);
            text(&mut pmx, "");
            for v in b.pos.to_array() {
                pmx.extend(v.to_le_bytes());
            }
            pmx.push(b.parent.map_or(255, |i| i as u8));
            pmx.extend([0, 0, 0, 0, if b.movable { 30 } else { 26 }, 0]);
            pmx.extend([0; 12]);
        }
        pmx.extend((model.morphs.len() as u32).to_le_bytes());
        for m in &model.morphs {
            text(&mut pmx, &m.name);
            text(&mut pmx, "");
            pmx.extend([m.panel, 1, 0, 0, 0, 0]);
        }
        pmx.extend([0; 12]);
        let dir = std::env::temp_dir().join(format!("m3we-rig-{}", crate::project::guid()?));
        fs::create_dir(&dir)?;
        let file = Self(dir.join("channels.pmx"));
        fs::File::create_new(&file.0)?.write_all(&pmx)?;
        model.path = file.0.clone();
        Ok(file)
    }
}
impl Drop for ModelFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

pub fn scene() -> Scene {
    let mut s = scene::blank();
    s.end = 120;
    let model = model();
    let mut motion = Motion {
        name: model.name.clone(),
        ..Default::default()
    };
    for (name, axis, angles) in [
        ("頭", Vec3::Z, [0., -11., 0., 11., 0.]),
        ("上半身", Vec3::Y, [0., -16., 0., 16., 0.]),
        ("左腕", Vec3::Z, [15., 93., 87., 94., 15.]),
        ("左ひじ", Vec3::Z, [15., 46., 78., 43., 15.]),
        ("左手首", Vec3::Z, [0., -4., 25., -4., 0.]),
        ("右腕", Vec3::Z, [18., 26., 18., 31., 18.]),
    ] {
        motion.bones.insert(
            name.into(),
            angles
                .into_iter()
                .enumerate()
                .map(|(i, a): (usize, f32)| BoneKey {
                    frame: i as u32 * 30,
                    rot: Quat::from_axis_angle(axis, a.to_radians()),
                    pos: Vec3::ZERO,
                    curves: [[42, 0, 85, 127]; 4],
                    ..Default::default()
                })
                .collect(),
        );
    }
    for (name, keys) in [
        (
            "まばたき",
            vec![
                (0, 0.),
                (18, 0.),
                (21, 1.),
                (25, 0.),
                (91, 0.),
                (94, 1.),
                (98, 0.),
            ],
        ),
        ("あ", vec![(0, 0.), (30, 0.), (45, 0.8), (54, 0.)]),
        (
            "笑い",
            vec![(0, 0.), (41, 0.), (50, 1.), (77, 1.), (88, 0.)],
        ),
    ] {
        motion.faces.insert(
            name.into(),
            keys.into_iter()
                .map(|(frame, value)| FaceKey { frame, value })
                .collect(),
        );
    }
    s.actors.push(Actor {
        model,
        motion,
        accessory: vec![],
    });
    s.camera.push(CameraKey {
        target: Vec3::Y * 7.5,
        distance: -29.8,
        fov: 32.,
        perspective: true,
        curves: [scene::LINE; 6],
        ..Default::default()
    });
    s
}
