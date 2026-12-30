//! Local VOICEVOX export. One timed mora becomes one editable sound.
//! LAB uses 100 ns ticks. Quantize absolute boundaries, never accumulate rounded lengths.
use super::{Document, Join, Note, OPEN, Region};
use crate::{compositing::Stack, project, sound::Prepared};
use anyhow::{Context, Result, bail, ensure};
use std::{fs::File, io::Read, path::{Path, PathBuf}, sync::Arc};

const TICKS: u64 = 10_000_000;
const MAX_FRAME: u32 = 1_000_000;

fn frame(t: u64) -> u32 {
    ((t * 30 + TICKS / 2) / TICKS) as u32
}

// Keep an editable kana reading even if the optional subtitle contains kanji.
fn kana(consonant: &str, vowel: usize) -> Option<&'static str> {
    let row = match consonant {
        "" => super::VOWELS,
        "k" => ["か","き","く","け","こ"],
        "g" => ["が","ぎ","ぐ","げ","ご"],
        "s" => ["さ","すぃ","す","せ","そ"],
        "z" => ["ざ","ずぃ","ず","ぜ","ぞ"],
        "t" => ["た","てぃ","とぅ","て","と"],
        "d" => ["だ","でぃ","どぅ","で","ど"],
        "n" => ["な","に","ぬ","ね","の"],
        "h" => ["は","ひ","ふ","へ","ほ"],
        "b" => ["ば","び","ぶ","べ","ぼ"],
        "p" => ["ぱ","ぴ","ぷ","ぺ","ぽ"],
        "m" => ["ま","み","む","め","も"],
        "y" => ["や","い","ゆ","いぇ","よ"],
        "r" => ["ら","り","る","れ","ろ"],
        "w" => ["わ","うぃ","う","うぇ","を"],
        "v" => ["ゔぁ","ゔぃ","ゔ","ゔぇ","ゔぉ"],
        "ky" => ["きゃ","き","きゅ","きぇ","きょ"],
        "gy" => ["ぎゃ","ぎ","ぎゅ","ぎぇ","ぎょ"],
        "kw" => ["くぁ","くぃ","く","くぇ","くぉ"],
        "gw" => ["ぐぁ","ぐぃ","ぐ","ぐぇ","ぐぉ"],
        "sh" => ["しゃ","し","しゅ","しぇ","しょ"],
        "j" => ["じゃ","じ","じゅ","じぇ","じょ"],
        "ch" => ["ちゃ","ち","ちゅ","ちぇ","ちょ"],
        "ts" => ["つぁ","つぃ","つ","つぇ","つぉ"],
        "ty" => ["てゃ","てぃ","てゅ","てぇ","てょ"],
        "dy" => ["でゃ","でぃ","でゅ","でぇ","でょ"],
        "ny" => ["にゃ","に","にゅ","にぇ","にょ"],
        "hy" => ["ひゃ","ひ","ひゅ","ひぇ","ひょ"],
        "f" => ["ふぁ","ふぃ","ふ","ふぇ","ふぉ"],
        "by" => ["びゃ","び","びゅ","びぇ","びょ"],
        "py" => ["ぴゃ","ぴ","ぴゅ","ぴぇ","ぴょ"],
        "my" => ["みゃ","み","みゅ","みぇ","みょ"],
        "ry" => ["りゃ","り","りゅ","りぇ","りょ"],
        _ => return None,
    };
    Some(row[vowel])
}

fn parse(lab: &str, en: bool) -> Result<(Vec<Note>, u64)> {
    let mut notes = Vec::new();
    let mut previous = 0;
    let mut onset = None;
    let mut add = |label: &str, vowel: Option<usize>, start, end| {
        let (lo, hi) = (frame(start), frame(end));
        if lo < hi {
            notes.push(Note {
                text: label.into(), lo, hi, vowel, level: vowel.map_or(0., |v| OPEN[v]),
                shape: None, parts: vec![], close: None, ease: [0; 2], join: Join::Auto,
                overlap: Default::default(), lock: false,
            });
        }
    };
    for (i, line) in lab.trim_start_matches('\u{feff}').lines().enumerate() {
        if line.trim().is_empty() { continue; }
        let invalid = || if en {
            format!("Check the times and phoneme on LAB line {}.", i+1)
        } else {
            format!("LABの{}行目の時刻と音素を確認してください。", i+1)
        };
        let mut fields = line.split_whitespace();
        let mut time = || fields.next().and_then(|s| s.parse::<u64>().ok()).with_context(invalid);
        let start = time()?;
        let end = time()?;
        let phoneme = fields.next().with_context(invalid)?;
        ensure!(fields.next().is_none() && start >= previous && end >= start
            && end <= TICKS * u64::from(MAX_FRAME) / 30, "{}", invalid());
        if start > previous {
            ensure!(onset.is_none(), "{}", invalid());
            add("、", None, previous, start);
        }
        previous = end;
        let vowel = match phoneme {
            "a"|"A" => Some(0), "i"|"I" => Some(1), "u"|"U" => Some(2),
            "e"|"E" => Some(3), "o"|"O" => Some(4), _ => None,
        };
        if let Some(v) = vowel {
            let (from, consonant) = onset.take().unwrap_or((start, ""));
            add(kana(consonant, v).with_context(invalid)?, vowel, from, end);
        } else {
            ensure!(onset.is_none(), "{}", invalid());
            match phoneme {
                "pau"|"sil"|"silB"|"silE" => add("、", None, start, end),
                "N" => add("ん", None, start, end),
                "cl"|"q" => add("っ", None, start, end),
                c if kana(c,0).is_some() => onset = Some((start, c)),
                _ => bail!("{}", invalid()),
            }
        }
    }
    ensure!(onset.is_none() && notes.iter().any(Note::is_open) && notes.len() <= 100_000,
        if en { "Check the vowels and length of the VOICEVOX LAB file." }
        else { "VOICEVOXのLABの母音と長さを確認してください。" });
    Ok((notes, previous))
}

fn read_text(path: &Path, limit: u64, en: bool) -> Result<String> {
    let mut bytes = vec![];
    File::open(project::local(path, false)?)?.take(limit+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, if en {"File is too large."} else {"ファイルが大きすぎます。"});
    let text = if let Ok(s) = std::str::from_utf8(&bytes) {
        s.trim_start_matches('\u{feff}').to_owned()
    } else {
        encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&bytes)
            .context(if en {"Use UTF-8 or Shift JIS."} else {"UTF-8またはShift JISで保存してください。"})?.into_owned()
    };
    Ok(text.replace("\r\n","\n").trim().to_owned())
}

pub(crate) struct Take {
    pub txt: PathBuf,
    notes: Vec<Note>,
    frames: u32,
    audio: Option<(PathBuf, Prepared)>,
}

impl Take {
    pub(crate) fn read(path: &Path, en: bool) -> Result<Self> {
        // The selected extension determines whether the scene audio is edited.
        let (lab, wav) = match project::extension(path).as_str() {
            "lab" => (path.to_owned(), None),
            "wav" => (path.with_extension("lab"), Some(project::local(path, false)?)),
            _ => bail!(if en {"Choose a LAB or WAV file."} else {"LABまたはWAVを選んでください。"}),
        };
        let data = read_text(&lab, 4 * 1024 * 1024, en).with_context(|| match (wav.is_some(), en) {
            (true, true) => "Check that the WAV has a matching LAB file in the same folder.",
            (true, false) => "WAVと同じフォルダーに同名のLABファイルがあるか確認してください。",
            (false, true) => "Could not read the LAB file.",
            (false, false) => "LABファイルを読み込めません。",
        })?;
        let (notes, end) = parse(&data, en)?;
        let mut frames = frame(end);
        let audio = if let Some(wav) = wav {
            let track = Prepared::open(&wav)?;
            let length = track.frame_count();
            // Synthesis may add a short final inflection. Reject mismatched takes.
            ensure!(length.abs_diff(frames) <= 6,
                if en {"The WAV and LAB durations do not match."} else {"WAVとLABの長さが一致しません。"});
            frames = frames.max(length);
            Some((wav, track))
        } else { None };
        Ok(Self { txt: lab.with_extension("txt"), notes, frames, audio })
    }

    pub(crate) fn wav(&self) -> Option<&Path> {
        self.audio.as_ref().map(|(path, _)| path.as_path())
    }

    pub(crate) fn place(self, d: &mut Document, start: u32, subtitle: bool, ease: [u8; 2]) -> Result<(usize, Option<Prepared>)> {
        let en = d.english_ui;
        let end = start.checked_add(self.frames).filter(|&f| f <= MAX_FRAME)
            .context(if en {"Import would exceed the frame limit."} else {"読み込むセリフがフレームの上限を超えます。"})?;
        let mut notes = self.notes;
        let mapping = d.new_lyric_mapping()?;
        for sound in &mut notes {
            if let Some(v) = sound.vowel && mapping[v].is_empty() {
                let name = super::VOWELS[v];
                bail!(if en {format!("Assign a morph for {name} in the lip sync editor.")}
                    else {format!("表情エディターで「{name}」の表情を割り当ててください。")});
            }
            sound.lo += start;
            sound.hi += start;
            sound.ease = ease;
        }
        let text = notes.iter().map(|n| n.text.as_str()).collect();
        let blends = d.mouth_blends(None, &mapping);
        let region = Region { actor: d.actor, layer: Some(true), score_timing: false,
            start, end, notes, text, gain: 0.85, mapping, blends };
        let stack = if subtitle {
            let body = read_text(&self.txt, 64 * 1024, en)?;
            ensure!(!body.is_empty() && body.chars().count() <= 4096 && body.lines().count() <= 128 && !body.contains('\0'),
                if en {"Check the subtitle text (1–4096 characters, up to 128 lines)."}
                else {"字幕の本文を確認してください。1～4096文字、128行まで使用できます。"});
            let mut stack = d.output.compositing.clone();
            insert_subtitle(Arc::make_mut(&mut stack), d, body, start, end-1)?;
            Some(stack)
        } else { None };
        let (path, track) = self.audio.unzip();
        let audio = path.map(|p| (Some(p), start as i32));
        let media = (audio.is_some() || stack.is_some()).then(|| Box::new(Media { audio, stack }));
        let slot = d.set_phrase_with_media(None, Some(region), media)?;
        Ok((slot, track))
    }
}

// Only swap what this import edited. Decoded samples never enter history.
#[derive(Clone)]
pub(crate) struct Media {
    audio: Option<(Option<PathBuf>, i32)>,
    stack: Option<Arc<Stack>>,
}

impl Media {
    pub(crate) fn exchange(&mut self, d: &mut Document) {
        if let Some((path, offset)) = &mut self.audio {
            std::mem::swap(path, &mut d.output.audio);
            std::mem::swap(offset, &mut d.output.offset);
        }
        if let Some(stack) = &mut self.stack {
            std::mem::swap(stack, &mut d.output.compositing);
        }
    }
}

fn insert_subtitle(stack: &mut Stack, d: &Document, body: String, start: u32, end: u32) -> Result<()> {
    use crate::compositing::{Blend, Channel, Layer, SCENE, Title};
    let size = d.output.size(&d.scene);
    let columns = body.lines().map(|s| s.chars().count() as u32).max().unwrap_or(1).max(1);
    let lines = body.lines().count().max(1) as u32;
    let mut title = Title::new(size, body);
    // Preserve the original copy and line breaks. Leave room for the outline.
    title.size = title.size.min(size.0 * 9 / 10 / columns).min(size.1 / 4 / lines).max(4);
    title.stroke = ((title.size + 14) / 28).max(1);
    stack.layers.insert(0, Layer {
        id: stack.next_id()?,
        name: if d.english_ui {"Subtitle"} else {"字幕"}.into(),
        enabled: true, start, end, target: SCENE, mode: Blend::Normal,
        opacity: Channel { value: 100., keys: vec![] }, effects: vec![],
        color: 0, text: Some(title), fade_in: 0, fade_out: 0, join: None,
    });
    stack.preset = None;
    stack.validate(d.scene.actors.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::studio;
    use crate::{motion, test_scene};
    use std::fs;

    const LAB: &str = "0 1000000 pau\n1000000 2000000 k\n2000000 4000000 a\n\
        4000000 5000000 N\n5000000 6000000 pau\n6000000 8000000 I\n8000000 10000000 pau\n";

    #[test]
    fn voicevox_timing_keeps_closures_gaps_and_absolute_boundaries() -> Result<()> {
        let (notes, end) = parse(LAB, false)?;
        assert_eq!(end, TICKS);
        assert_eq!(notes.iter().map(|n| (n.text.as_str(), n.lo, n.hi)).collect::<Vec<_>>(),
            [("、",0,3), ("か",3,12), ("ん",12,15), ("、",15,18), ("い",18,24), ("、",24,30)]);
        let (v, _) = parse("\u{feff}0 0 pau\r\n0 333333 ky\r\n333333 1111111 U\n\
            1111111 2222222 cl\n3333333 4444444 o\n4444444 5555555 e", true)?;
        assert_eq!(v.iter().map(|n| (n.text.as_str(), n.vowel, n.hi)).collect::<Vec<_>>(),
            [("きゅ",Some(2),3),("っ",None,7),("、",None,10),("お",Some(4),13),("え",Some(3),17)]);
        for bad in ["", "0 1000000 pau", "0 1000000 z", "0 2000000 a\n1999999 3000000 e",
            "0 1234567 abc", "0 18446744073709551615 a", "0 1000000 a e", "20 10 a"] {
            assert!(parse(bad,true).is_err());
        }
        Ok(())
    }

    #[test]
    fn voicevox_lab_alone_places_only_the_timed_phrase() -> Result<()> {
        let mut scene = test_scene::scene();
        let _model = test_scene::ModelFile::attach(&mut scene)?;
        let dir = tempfile::tempdir()?;
        let lab = dir.path().join("台詞.lab");
        fs::write(&lab, LAB)?;
        let mut d = Document::new(scene, None);
        let take = Take::read(&lab, false)?;
        assert!(take.wav().is_none());
        let (_, track) = take.place(&mut d, 6, false, [0;2])?;
        assert!(track.is_none() && d.output.audio.is_none());
        let phrase = &d.lyrics.regions[0];
        assert_eq!((phrase.start, phrase.end, phrase.text.as_str()), (6,36,"、かん、い、"));
        assert_eq!(phrase.notes[1].lo, 9);
        d.history(false);
        assert!(d.lyrics.regions.is_empty());
        d.history(true);
        let save = lab.with_extension("m3we");
        d.save(save.clone())?;
        let reopened = Document::open(&save)?;
        assert!(reopened.output.audio.is_none());
        assert_eq!(reopened.lyrics.regions,d.lyrics.regions);
        Ok(())
    }

    #[test]
    fn voicevox_lab_with_subtitle_does_not_touch_scene_audio() -> Result<()> {
        let mut scene = test_scene::scene();
        let _model = test_scene::ModelFile::attach(&mut scene)?;
        let dir = tempfile::tempdir()?;
        let lab = dir.path().join("line.lab");
        let original = dir.path().join("scene.wav");
        fs::write(&lab, LAB)?;
        fs::write(lab.with_extension("txt"), "簡易")?;
        // Even a broken WAV next to the selected LAB must not be decoded.
        fs::write(lab.with_extension("wav"), b"not audio")?;
        let mut d = Document::new(scene, None);
        d.output.audio = Some(original.clone());
        d.output.offset = 17;
        let (_, track) = Take::read(&lab, true)?.place(&mut d, 6, true, [0;2])?;
        assert!(track.is_none());
        let layer = &d.output.compositing.layers[0];
        assert_eq!((layer.start,layer.end),(6,35));
        for step in [None, Some(false), Some(true)] {
            if let Some(redo)=step { d.history(redo); }
            assert_eq!(d.output.audio.as_ref(), Some(&original));
            assert_eq!(d.output.offset, 17);
            assert_eq!(d.lyrics.regions.is_empty(), step==Some(false));
            assert_eq!(d.output.compositing.layers.is_empty(), step==Some(false));
        }
        Ok(())
    }

    #[test]
    fn voicevox_one_edit_roundtrips_audio_subtitle_and_vmd() -> Result<()> {
        let mut scene = test_scene::scene();
        let _model = test_scene::ModelFile::attach(&mut scene)?;
        let dir = tempfile::tempdir()?;
        let wav = dir.path().join("テスト.wav");
        let lab = wav.with_extension("lab");
        let txt = wav.with_extension("txt");
        let save = wav.with_extension("m3we");
        let vmd = wav.with_extension("vmd");
        // One second of mono PCM at 24 kHz.
        let mut pcm = b"RIFF".to_vec();
        pcm.extend(48036u32.to_le_bytes());
        pcm.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        pcm.extend(24000u32.to_le_bytes());
        pcm.extend(48000u32.to_le_bytes());
        pcm.extend(b"\x02\0\x10\0data");
        pcm.extend(48000u32.to_le_bytes());
        pcm.resize(48044,0);
        fs::write(&wav, pcm)?;
        assert!(Take::read(&wav,true).is_err());
        fs::write(&lab,"0 3000000 a")?;
        assert!(Take::read(&wav,false).is_err());
        assert_eq!(Take::read(&lab,false)?.frames, 9);
        fs::write(&lab,LAB)?;
        fs::write(&txt,encoding_rs::SHIFT_JIS.encode("簡易").0)?;
        let mut d = Document::new(scene,None);
        d.output.offset = -4;
        let original = d.changed;
        let (i, track) = Take::read(&wav,false)?.place(&mut d, 105, true, [0;2])?;
        assert!(track.is_some());
        let revision = d.changed;
        assert_eq!((i,d.output.offset,d.scene.end), (0,105,135));
        let layer = &d.output.compositing.layers[0];
        assert_eq!((layer.start,layer.end,layer.text.as_ref().unwrap().body.as_str()), (105,134,"簡易"));
        assert!(Take::read(&wav,false)?.place(&mut d, 120, true, [0;2]).is_err());
        assert_eq!((d.changed, d.output.offset, d.output.compositing.layers.len()),(revision,105,1));
        d.history(false);
        assert_eq!((d.changed,d.scene.end,d.output.offset),(original,120,-4));
        assert!(d.output.audio.is_none() && d.output.compositing.layers.is_empty() && d.lyrics.regions.is_empty());
        d.history(true);
        assert_eq!(d.output.audio,Some(wav.clone()));
        studio::edit(&mut d,Some(i),studio::Control::Level{note:1,level:0.5},[0;2])?;
        d.save(save.clone())?;
        let opened = Document::open(&save)?;
        assert_eq!(opened.lyrics.regions,d.lyrics.regions);
        assert_eq!(opened.output.compositing,d.output.compositing);
        assert_eq!(opened.output.audio,d.output.audio);
        assert_eq!(opened.output.offset,105);
        let actor = &opened.scene.actors[0];
        let mut out = actor.motion.clone();
        crate::corrections::bake(actor,&mut out,opened.scene.end)?;
        motion::save_vmd(&vmd,&out)?;
        let motion = motion::load_vmd(&vmd)?;
        for (name, at) in [("あ",112),("い",126)] {
            assert!(crate::scene::face(&motion.faces[name],at as f32)>0.3);
            for f in (105..108).chain(117..123).chain(129..135) {
                assert_eq!(crate::scene::face(&motion.faces[name],f as f32),0.);
            }
        }
        Ok(())
    }
}
