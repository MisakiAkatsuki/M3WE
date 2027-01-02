//! Material values are evaluated after morphs at the requested PMM time.
//! No project data, paths or textures are changed on disk.
use super::*;
use crate::model::{Material, MaterialDelta, Morph};
use crate::motion::FaceKey;
use crate::render::{SurfaceOptions, ToonSource};
use glam::{Vec3, Vec4};

#[test]
fn light_and_material_semantics_follow_the_draw_type() {
    // Same inputs as the MMD 9.32 + MME 0.37 numeric color probes.
    let mut u = [[0.; 4]; ROWS];
    u[4] = [0.1, 0.55, 0.9, 1.];
    u[21] = [0.1, 0.2, 0.8, 0.9];
    u[22] = [0.6, 0.7, 0.8, 1.];
    u[23] = [0.3, 0.4, 0.5, 10.];
    bind_light(&mut u, true);
    bind_material(&mut u, true, false);
    assert_eq!(u[LAMP_DIFFUSE], [0., 0., 0., 1.]);
    assert_eq!(u[LAMP_AMBIENT], u[4]);
    assert_eq!(u[SURFACE_SPECULAR], [0.3, 0.4, 0.5, 0.]);
    assert_eq!(u[SURFACE_EMISSION], [0.6, 0.7, 0.8, 0.]);
    assert_eq!(u[SURFACE_POWER][0], 10.);
    bind_light(&mut u, false);
    bind_material(&mut u, false, false);
    assert_eq!(u[LAMP_DIFFUSE], [1.; 4]);
    assert!(Vec4::from(u[LAMP_AMBIENT]).abs_diff_eq(Vec4::new(-0.2, 0.25, 0.6, 1.), 1e-6));
    assert!(Vec4::from(u[SURFACE_SPECULAR]).abs_diff_eq(Vec4::new(0.03, 0.04, 0.05, 1.), 1e-6));
    assert_eq!(u[SURFACE_DIFFUSE], u[21]);
    assert_eq!(u[SURFACE_EMISSION], [0.6, 0.7, 0.8, 1.]);
    assert_eq!(u[SURFACE_POWER][0], 0.);
    bind_material(&mut u, false, true);
    assert_eq!(u[SURFACE_DIFFUSE], [0.5, 0.5, 0.5, 0.]);
    assert_eq!(u[SURFACE_SPECULAR], [0.05, 0.05, 0.05, 0.]);
    assert_eq!(u[SURFACE_POWER][0], 0.1);
}

#[test]
#[ignore = "Set M3WE_MME_TEST_SCENE to the reference PMM"]
fn pmmspec_material_scope() -> Result<()> {
    let path = std::env::var_os("M3WE_MME_TEST_SCENE").context("M3WE_MME_TEST_SCENE")?;
    let mut scene = project::open(Path::new(&path))?.0;
    let idx = scene
        .actors
        .iter()
        .position(|a| {
            a.accessory.is_empty() && !a.model.materials.is_empty() && !a.model.vertices.is_empty()
        })
        .context("model")?;
    let a = &mut scene.actors[idx];
    let slot = 0;
    let name = "material coefficients".to_owned();
    a.motion.hidden_all = false;
    a.motion.switches.clear();
    a.motion.faces.insert(
        name.clone(),
        vec![FaceKey {
            frame: 30,
            value: 0.5,
        }],
    );
    let delta = |add: bool| {
        let k = if add { 0. } else { 1. };
        MaterialDelta {
            target: Some(slot),
            add,
            diffuse: Vec4::splat(k),
            specular: Vec3::splat(k),
            power: k,
            ambient: Vec3::splat(k),
            edge_color: Vec4::splat(k),
            edge_size: k,
            tint: Vec4::new(0.25, 0.5, 0.75, 1.),
            sphere_tint: Vec4::new(0.5, 1., 0., 0.25),
            toon_tint: Vec4::new(0.75, 0.25, 0.5, 0.),
        }
    };
    a.model.morphs.push(Morph {
        name,
        kind: 8,
        materials: vec![delta(true), delta(false)],
        ..Morph::default()
    });
    let mat = &mut a.model.materials[slot];
    mat.diffuse = Vec4::new(0.125, 0.25, 0.75, 0.5);
    mat.ambient = Vec3::new(0.25, 0.125, 0.375);
    mat.specular = Vec3::new(0.375, 0.25, 0.625);
    mat.power = 33.;
    mat.edge = true;
    mat.edge_color = Vec4::new(0.25, 0.5, 0.75, 0.25);
    mat.edge_size = 2.;
    mat.neutral_toon = true;
    mat.shared_toon = 1;
    mat.texture = Some(a.model.path.clone());
    mat.sphere = Some(a.model.path.clone());
    mat.sphere_add = false;
    mat.sphere_mode = 3;
    mat.receive_shadow = true;
    assert_eq!(ToonSource::Automatic.fx_ramp(mat), (None, [255; 4]));
    let mut poses = scene::pose(&scene, 30.);
    let model = &scene.actors[idx].model;
    let pose = &mut poses[idx];
    pose.opacity = 0.5;
    let mut data = [[0.; 4]; ROWS];
    data[61][3] = 2.;
    data[STROKE][0] = 1.;
    data[GROUND] = [0.25, 0.25, 0.25, 0.5];
    data[FLAGS][3] = 1.;
    let style = SurfaceOptions {
        width: 1.5,
        additive: true,
        ..Default::default()
    };
    let scope = Scope {
        actor: idx,
        slot,
        role: Role::Object,
        toon: [0.1, 0.2, 0.3, 1.],
    };
    let input = scope.constants(&data, model, pose, true, style);
    assert_eq!(input[21], [0.125, 0.25, 0.75, 0.25]);
    assert_eq!(input[22], [0.25, 0.125, 0.375, 1.]);
    assert_eq!(input[23], [0.375, 0.25, 0.625, 33.]);
    assert_eq!(input[55], scope.toon);
    assert_eq!(input[60], [1., 1., 1., 0.]);
    assert_eq!(
        input[61],
        [
            model.vertices.len() as f32,
            model.materials.len() as f32,
            0.,
            2.
        ]
    );
    assert_eq!(input[FLAGS], [1., 1., 1., 1.]);
    for (k, v) in [
        (25, [0.625, 0.75, 0.875, 1.]),
        (26, [0.125, 0.25, 0.375, 0.5]),
        (56, [0.75, 1., 0.5, 0.625]),
        (57, [0.25, 0.5, 0., 0.125]),
    ] {
        assert_eq!(input[k], v);
    }
    let edge = Scope {
        role: Role::Edge,
        ..scope
    }
    .constants(&data, model, pose, true, style);
    assert_eq!(edge[24], [0.25, 0.5, 0.75, 0.125]);
    assert_eq!(edge[STROKE][0], 3.);
    let ground = Scope {
        role: Role::Ground,
        ..scope
    }
    .constants(&data, model, pose, true, style);
    assert_eq!(ground[GROUND], [0.25, 0.25, 0.25, 0.0625]);
    let mat = &mut pose.materials[slot];
    mat.sphere_mode = 2;
    mat.sphere_add = true;
    mat.texture = None;
    let acc = scope.constants(&data, model, pose, false, SurfaceOptions::for_actor(true));
    assert_eq!(acc[60], [0., 1., 0., 1.]);
    assert_eq!(acc[FLAGS][..2], [0., 0.]);
    for k in [25, 56, 58] {
        assert_eq!(acc[k], [1.; 4]);
    }
    for k in [26, 57, 59] {
        assert_eq!(acc[k], [0.; 4]);
    }
    Ok(())
}

#[test]
fn material_predicates_and_priority() -> Result<()> {
    let src = r#"
    technique Both < string MMDPass = "object" ; bool UseTexture = true ; bool UseSphereMap = true ; bool UseToon = true ; string Subset = "2-3,7" ; > { pass A { } }
    technique Map < string MMDPass = "object" ; bool UseSphereMap = true ; > { }
    technique Neither < string MMDPass = "object" ; bool UseTexture = false ; > { pass B { } }
    technique Either { pass C { } }
    technique Ground < string MMDPass = "shadow" ; bool UseSphereMap = false ; > { pass D { } }
    technique Glow < string MMDPass = "object_ss" ; bool UseTexture = true ; bool UseToon = false ; > { pass E { } }
    "#;
    let fx = Effect::parse(
        src,
        &Options {
            w: 32,
            h: 32,
            ..Default::default()
        },
    )?;
    let mut m = Material::default();
    let chosen =
        |role: &str, slot, mat: &Material, model| select(&fx, role, slot, mat, model).unwrap();
    assert_eq!(chosen("object", 2, &m, true), 1..2);
    m.sphere = Some("a.bmp".into());
    assert!(chosen("object", 2, &m, true).is_empty());
    m.texture = Some("b.bmp".into());
    for slot in [2, 3, 7] {
        assert_eq!(chosen("object", slot, &m, true), 0..1);
    }
    for slot in [0, 1, 4, 6, 8] {
        assert!(chosen("object", slot, &m, true).is_empty());
    }
    assert!(chosen("object", 2, &m, false).is_empty());
    assert_eq!(chosen("shadow", 2, &m, true), 3..4);
    assert_eq!(chosen("object_ss", 2, &m, false), 4..5);
    assert_eq!(chosen("object_ss", 2, &m, true), fx.defaults["object_ss"]);
    m.sphere = None;
    assert_eq!(chosen("object", 2, &m, true), 2..3);
    Ok(())
}

#[test]
fn emd_partitions_materials_in_file_order() -> Result<()> {
    let src=b"\xef\xbb\xbf[Info]\r\nVersion = 3\r\n[Effect]\r\nObj = none\r\nObj[2] = .\\mme-inputs.fx\r\nObj[4]=hide\r\nObj[5]=mme-inputs.fx\r\nObj[20]=absent.fx\r\n";
    let a = Assignment::parse(src)?;
    let root = local(&Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts"))?;
    let model = root.join("input.pmd");
    let m = vec![
        Material {
            count: 3,
            ..Material::default()
        };
        6
    ];
    let entries = a.partition(&model, &root, &m)?;
    let pick = |slot| {
        entries
            .iter()
            .find(|(_, s)| s.contains(slot))
            .map(|(file, _)| file.clone())
    };
    for i in [0, 1, 3] {
        assert_eq!(pick(i), Some(None));
    }
    assert_eq!(pick(4), None);
    for i in [2, 5] {
        assert_eq!(pick(i), Some(Some(root.join("mme-inputs.fx"))));
    }
    let disallowed = Assignment::parse(b"[Effect]\nObj = ..\\Cargo.toml")?;
    assert!(disallowed.partition(&model, &root, &m).is_err());
    Ok(())
}

#[test]
fn reference_shadow_subsets() -> Result<()> {
    let effect = Effect::parse(
        r#"
        technique First < string MMDPass = "object_ss" ; string Subset = "0-6,8" ; > { pass A { } }
        technique Second < string MMDPass = "object_ss" ; string Subset = "7,9-" ; > { pass B { } }
        technique Third < string MMDPass = "object" ; > { pass C { } }
    "#,
        &Options {
            w: 64,
            h: 64,
            ..Default::default()
        },
    )?;
    let m = Material::default();
    for i in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 200] {
        assert_eq!(select(&effect, "object", i, &m, true), Some(2..3));
        let expected = if i == 7 || i >= 9 { 1..2 } else { 0..1 };
        assert_eq!(select(&effect, "object_ss", i, &m, true), Some(expected));
    }
    Ok(())
}
