use crate::{edit::Document};
use anyhow::{Result, ensure};
use std::path::Path as FilePath;

const PUBLIC: usize = usize::MAX - 2;

const NOTES: usize = PUBLIC + 1;

enum AssetInfo {
    Actor(usize),
    Placement(usize),
    Motion,
    Audio,
    Background { visible: bool, screen: bool },
}

struct AssetRow<'a> {
    role: (&'static str, &'static str),
    title: std::borrow::Cow<'a, str>,
    info: AssetInfo,
}

impl AssetRow<'_> {
    fn label(&self, english: bool) -> String {
        let kind = if english { self.role.1 } else { self.role.0 };
        format!("{kind}　{}", self.title)
    }
    // Details are for inspection only. They never go through "Insert asset names".
    fn detail(&self, d: &Document) -> String {
        let tr = |jp: &'static str, en: &'static str| if d.english_ui { en } else { jp };
        match self.info {
            AssetInfo::Actor(i) => {
                let m = &d.scene.actors[i].model;
                let mut text = m.path.file_name().map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_else(|| m.name.clone());
                if !d.credit(i).is_empty() {
                    text.push_str("\n");
                    text.push_str(d.credit(i));
                }
                if !m.comment.is_empty() {
                    text.push_str(tr("\n\nモデル内のコメント\n", "\n\nModel comment\n"));
                    text.push_str(&m.comment);
                }
                text
            }
            AssetInfo::Placement(i) => d.scene.actors[i].model.name.clone(),
            AssetInfo::Motion => tr("読み込んだときのファイル名を表示しています。同じ名前の素材は 1 件にまとめています。",
                "This is the filename used at import. Files with the same name are listed once.").into(),
            AssetInfo::Audio => tr("このシーンの音声トラックで使用しています。", "This file is on the scene’s audio track.").into(),
            AssetInfo::Background { visible, screen } => match (visible, screen) {
                (true, true) => tr("背景とステージのスクリーンに表示しています。", "This video appears in the background and on the stage screen."),
                (false, true) => tr("ステージのスクリーンにだけ表示しています。", "This video appears only on the stage screen."),
                (true, false) => tr("シーンの背景に表示しています。", "This file appears in the background of the scene."),
                (false, false) => tr("この背景は非表示です。", "This background is hidden."),
            }.into(),
        }
    }
}

impl Document {
    pub(crate) fn studio_notes(&self)->serde_json::Value{
        let info=self.scene.actors.get(self.actor).map(|actor|{
            let m=&actor.model;
            serde_json::json!({"name":m.name,"en":m.english_name,"comment":m.comment,"enComment":m.english_comment,
                "missing":m.missing_images(),"linked":m.texture_links.len(),
                "source":m.path.to_string_lossy(),"credit":self.credit(self.actor),"pending":self.unassigned_tracks(self.actor)})
        });
        let list=self.asset_rows().map(|row|(row.label(self.english_ui),row.detail(self)))
            .collect::<Vec<_>>();
        serde_json::json!({"info":info,"public":self.credit(PUBLIC),"private":self.credit(NOTES),"assets":list})
    }
    pub(crate) fn apply_studio_credit(&mut self, slot:u8, value:String,previous:&str)->Result<()>{
        let i=match slot{0=>PUBLIC,1=>NOTES,2 if self.actor<self.scene.actors.len()=>self.actor,
            _=>anyhow::bail!("記入先を選び直してください")};
        ensure!(self.credit(i)==previous,"メモの内容が変わりました。もう一度開いてください");
        ensure!(value.encode_utf16().count()<=32_000,"表記は32,000文字以内で入力してください");
        self.set_credit(i,value);
        Ok(())
    }
    pub(crate) fn credit(&self, i: usize) -> &str {
        if i >= PUBLIC {
            &self.credit_sheet[i - PUBLIC]
        } else {
            self.credits.get(&i).map_or("", String::as_str)
        }
    }
    pub(crate) fn put_credit(&mut self, i: usize, value: String) {
        if i >= PUBLIC {
            self.credit_sheet[i - PUBLIC] = value;
        } else if value.is_empty() {
            self.credits.remove(&i);
        } else {
            self.credits.insert(i, value);
        }
    }
    fn set_credit(&mut self, i: usize, value: String) -> bool {
        if self.credit(i) == value {
            return false;
        }
        let previous = self.credit(i).to_owned();
        self.remember_property_edit();
        self.put_credit(i, value.clone());
        self.credit_edits.insert(self.changed, (i, previous, value));
        while self.credit_edits.len() > crate::edit::HISTORY_LIMIT {
            self.credit_edits.pop_first();
        }
        true
    }
    pub(crate) fn remember_motion(&mut self, path: &FilePath) {
        let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
            return;
        };
        let names = &mut self.credit_sheet[2];
        if name.encode_utf16().count() > 255 || name.chars().any(char::is_control)
            || names.lines().any(|s| s.eq_ignore_ascii_case(name))
            || names.lines().count() >= 4096
        {
            return;
        }
        if !names.is_empty() {
            names.push('\n');
        }
        names.push_str(name);
    }
    pub(crate) fn write_credit(&self, path: &FilePath) -> Result<()> {
        Self::write_credit_text(path, &self.public_credit_text()?)
    }
    pub(crate) fn public_credit_text(&self) -> Result<String> {
        ensure!(
            !self.credit(PUBLIC).trim().is_empty(),
            "公開用の表記を入力してください"
        );
        Ok(self.credit(PUBLIC).to_owned())
    }
    pub(crate) fn write_credit_text(path: &FilePath, text: &str) -> Result<()> {
        use std::io::Write;
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("txt")),
            ".txt で保存してください"
        );
        let mut f = std::fs::File::create_new(crate::project::local(path, true)?)?;
        f.write_all(text.as_bytes())?;
        f.flush()?;
        Ok(())
    }
    fn asset_rows(&self) -> impl Iterator<Item = AssetRow<'_>> {
        let actors = self.scene.actors.iter().enumerate().flat_map(|(i, a)| {
            let m = &a.model;
            let role = if !a.accessory.is_empty() {
                ("アクセサリ", "Accessory")
            } else {
                ("モデル", "Model")
            };
            let title = if !m.name.is_empty() {
                m.name.as_str().into()
            } else {
                m.path.file_name().unwrap_or_default().to_string_lossy()
            };
            let row = AssetRow { role, title, info: AssetInfo::Actor(i) };
            let placement = m.vac_source.as_deref().map(|vac| AssetRow {
                role: ("配置", "Placement"), title: vac.into(), info: AssetInfo::Placement(i),
            });
            std::iter::once(row).chain(placement)
        });
        let motions = self.credit_sheet[2].lines().filter_map(|item| {
            let name = FilePath::new(item).file_name()?.to_str()?;
            let role = match FilePath::new(name)
                .extension()
                .and_then(|p| p.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "vpd" => ("ポーズ", "Pose"),
                x if crate::vsq::EXTENSIONS.contains(&x) => ("歌唱", "Vocals"),
                _ => ("モーション", "Motion"),
            };
            Some(AssetRow { role, title: name.into(), info: AssetInfo::Motion })
        });
        let j = &self.output;
        let sound = j.audio.as_deref().and_then(|p| Some(AssetRow {
            role: ("音声", "Audio"), title: p.file_name()?.to_string_lossy(), info: AssetInfo::Audio,
        }));
        let image = j.still_plate.as_ref().and_then(|v| Some(AssetRow {
            role: ("背景画像", "Background image"), title: v.path.file_name()?.to_string_lossy(),
            info: AssetInfo::Background { visible: j.use_plate && v.visible, screen: false },
        }));
        let main = j.plate.as_deref().and_then(|p| {
            let movie = crate::export::Plate::is_movie(p);
            Some(AssetRow {
                role: if movie { ("背景動画", "Background video") } else { ("背景画像", "Background image") },
                title: p.file_name()?.to_string_lossy(),
                info: AssetInfo::Background {
                    visible: j.use_plate && j.plate_visible,
                    screen: movie && j.style.screen_mode == 3,
                },
            })
        });
        actors.chain(motions).chain(sound).chain(image).chain(main)
    }
}
