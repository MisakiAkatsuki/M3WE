use crate::model::Model;
use icu_normalizer::ComposingNormalizer;

/// Preserve the model's exact track names, in center / left / right order.
pub(super) fn targets(model: &Model, include_feet: bool) -> Vec<String> {
    let normalizer = ComposingNormalizer::new_nfkc();
    let mut name = String::new();
    let mut matches = [Vec::new(), Vec::new(), Vec::new()];
    for index in 0..model.bones.len() {
        // PMM may give duplicate names unique editor labels. Check the
        // source names so ambiguous tracks cannot become accidental targets.
        name.clear();
        name.extend(normalizer.normalize_iter(model.bone_source(index).chars()));
        name.make_ascii_uppercase();
        let slot = match name.trim() {
            "センター" | "CENTER" => 0,
            "左足IK" if include_feet => 1,
            "右足IK" if include_feet => 2,
            _ => continue,
        };
        matches[slot].push(index);
    }
    let [center] = matches[0].as_slice() else {
        return Vec::new();
    };
    let mut result = vec![model.bones[*center].name.clone()];
    for side in &matches[1..] {
        let [foot] = side.as_slice() else {
            continue;
        };
        // A foot below center already receives the correction. Only a valid
        // parent chain that reaches a root proves it is independent.
        let mut parent = model.bones[*foot].parent;
        for _ in 0..model.bones.len() {
            let Some(index) = parent else { break };
            if index == *center {
                break;
            }
            let Some(bone) = model.bones.get(index) else {
                break;
            };
            parent = bone.parent;
        }
        if parent.is_none() {
            result.push(model.bones[*foot].name.clone());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::targets;
    use crate::model::{Bone, Model};

    fn bone(name: &str, parent: Option<usize>) -> Bone {
        Bone {
            name: name.into(),
            parent,
            ..Default::default()
        }
    }

    #[test]
    fn center_first_then_independent_feet_in_left_right_order() {
        let mut model = Model {
            bones: vec![
                bone("全ての親", None),
                bone("右足ｉＫ", Some(0)),
                bone("　Ｃenter ", Some(0)),
                bone("左足IK親", Some(0)),
                bone("左足Ik", Some(3)),
            ],
            ..Default::default()
        };
        assert_eq!(targets(&model, false), ["　Ｃenter "]);
        assert_eq!(targets(&model, true), ["　Ｃenter ", "左足Ik", "右足ｉＫ"]);
        model.bones[3].parent = Some(2);
        assert_eq!(targets(&model, true), ["　Ｃenter ", "右足ｉＫ"]);
        model.bones[1].parent = Some(2);
        assert_eq!(targets(&model, true), ["　Ｃenter "]);
    }

    #[test]
    fn ambiguous_source_names_and_invalid_hierarchies_are_skipped() {
        let mut model = Model {
            bones: vec![
                bone("全ての親", None),
                bone("左足ＩＫ", None),
                bone("左足ＩＫ (2)", None),
                bone("右足IK", Some(3)),
            ],
            ..Default::default()
        };
        model.pmm_bone_names.insert(2, "左足ＩＫ".into());
        assert!(targets(&model, true).is_empty());
        model.bones.push(bone("ｾﾝﾀｰ", None));
        assert_eq!(targets(&model, true), ["ｾﾝﾀｰ"]);
        model.bones[3].parent = Some(99);
        assert_eq!(targets(&model, true), ["ｾﾝﾀｰ"]);
        model.bones.push(bone("center", None));
        assert!(targets(&model, false).is_empty());
        assert!(targets(&model, true).is_empty());
    }
}
