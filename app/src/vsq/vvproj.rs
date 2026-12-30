//! The song and talk tabs share a file but use different clocks. Songs use
//! musical ticks. Talk lengths are seconds before speech and pause scaling.
use super::singing::{Score, Track, bpm, roman_vowel};
use super::{MAX_FRAME, MAX_NOTES, MAX_TEXT, Note, Part};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

const BAD: &str = "VVPROJ を読み取れません";
const EMPTY: &str = "VVPROJ に発音時間や歌詞のある音符がありません";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    song: Option<Song>,
    talk: Option<Talk>,
    // Early VOICEVOX versions saved the talk at the root.
    audio_keys: Option<Vec<String>>,
    audio_items: Option<HashMap<String, Line>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Song {
    tpqn: u32,
    tempos: Vec<Tempo>,
    tracks: Tracks,
    track_order: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Tempo {
    position: u32,
    bpm: f64,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Tracks {
    ById(BTreeMap<String, Lane>),
    List(Vec<Lane>),
}
#[derive(Deserialize)]
struct Lane {
    name: Option<String>,
    notes: Vec<Syllable>,
}
#[derive(Deserialize)]
struct Syllable {
    position: u32,
    duration: u32,
    lyric: Option<String>,
}

fn singing(song: Song) -> Result<Vec<Part>> {
    ensure!(
        (1..32768).contains(&song.tpqn) && song.tempos.len() <= 100_000,
        BAD
    );
    let times = song
        .tempos
        .into_iter()
        .map(|t| Ok((u64::from(t.position), bpm(t.bpm)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut score = Score::precise(song.tpqn, times)?;
    let tracks = match song.tracks {
        Tracks::List(list) => list,
        Tracks::ById(mut map) => {
            let order = song
                .track_order
                .unwrap_or_else(|| map.keys().cloned().collect());
            ensure!(order.len() == map.len(), BAD);
            order
                .into_iter()
                .map(|key| map.remove(&key).context(BAD))
                .collect::<Result<Vec<_>>>()?
        }
    };
    for (i, lane) in tracks.into_iter().enumerate() {
        let mut track = Track::default();
        for note in lane.notes {
            let Some(lyric) = note
                .lyric
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            score.note(
                &mut track,
                0,
                note.position,
                note.duration,
                lyric,
                roman_vowel(lyric),
            )?;
        }
        score.track(i, lane.name.as_deref().unwrap_or_default(), track)?;
    }
    Ok(score.into_tracks())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Talk {
    audio_keys: Vec<String>,
    audio_items: HashMap<String, Line>,
}
#[derive(Deserialize)]
struct Line {
    text: String,
    query: Option<Query>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Query {
    speed_scale: f64,
    pause_length_scale: Option<f64>,
    pre_phoneme_length: f64,
    post_phoneme_length: f64,
    accent_phrases: Vec<Accent>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accent {
    moras: Vec<Mora>,
    pause_mora: Option<Mora>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mora {
    text: String,
    vowel: String,
    vowel_length: f64,
    consonant_length: Option<f64>,
}

#[derive(Default)]
struct Clock {
    seconds: f64,
    boundary: u32,
    notes: Vec<Note>,
    text_bytes: usize,
}
impl Clock {
    fn push(&mut self, seconds: f64, text: &str, vowel: Option<usize>) -> Result<()> {
        ensure!(
            seconds >= 0. && !text.contains('\0') && text.len() <= 128,
            BAD
        );
        let start = self.boundary;
        self.seconds += seconds;
        ensure!(self.seconds * 30. <= MAX_FRAME as f64, BAD);
        // Quantize cumulative endpoints with the same 100 ns clock as LAB.
        let end = ((self.seconds * 10_000_000.).round() * 30. / 10_000_000.).round() as u32;
        self.boundary = end;
        if start < end {
            self.text_bytes += text.len();
            ensure!(
                self.notes.len() < MAX_NOTES && self.text_bytes <= MAX_TEXT,
                BAD
            );
            self.notes.push(Note {
                start,
                end,
                lyric: text.into(),
                vowel,
            });
        }
        Ok(())
    }

    fn line(&mut self, q: &Query) -> Result<()> {
        let speed = q.speed_scale;
        let pause = q.pause_length_scale.unwrap_or(1.);
        ensure!(speed > 0. && pause >= 0., BAD);
        self.push(q.pre_phoneme_length / speed, "、", None)?;
        for phrase in &q.accent_phrases {
            for m in &phrase.moras {
                let vowel = match m.vowel.as_str() {
                    "a" | "A" => Some(0),
                    "i" | "I" => Some(1),
                    "u" | "U" => Some(2),
                    "e" | "E" => Some(3),
                    "o" | "O" => Some(4),
                    "N" | "cl" | "q" | "pau" | "sil" => None,
                    _ => anyhow::bail!(BAD),
                };
                let consonant = m.consonant_length.unwrap_or(0.);
                ensure!(consonant >= 0. && m.vowel_length >= 0., BAD);
                self.push((consonant + m.vowel_length) / speed, &m.text, vowel)?;
            }
            if let Some(m) = &phrase.pause_mora {
                self.push(m.vowel_length * pause / speed, "、", None)?;
            }
        }
        self.push(q.post_phoneme_length / speed, "、", None)
    }
}

fn speech(mut talk: Talk) -> Result<Vec<Part>> {
    let mut all = Clock::default();
    let mut parts = Vec::new();
    let mut complete = true;
    for (i, key) in talk.audio_keys.into_iter().enumerate() {
        let item = talk.audio_items.remove(&key).context(BAD)?;
        if item.text.trim().is_empty() {
            continue;
        }
        let Some(query) = item.query else {
            // With no timings, concatenation would shift every following line.
            complete = false;
            continue;
        };
        let mut line = Clock::default();
        line.line(&query)?;
        all.line(&query)?;
        if !line.notes.iter().any(|n| n.vowel.is_some()) {
            continue;
        }
        parts.push(Part {
            name: item.text.trim().chars().take(48).collect(),
            notes: line.notes,
            talk: Some(i + 1),
        });
    }
    if complete && parts.len() > 1 {
        parts.insert(
            0,
            Part {
                name: String::new(),
                notes: all.notes,
                talk: Some(0),
            },
        );
    }
    Ok(parts)
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Part>> {
    let project: Project =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .context(BAD)?;
    let talk = project.talk.or_else(|| {
        Some(Talk {
            audio_keys: project.audio_keys?,
            audio_items: project.audio_items?,
        })
    });
    let mut parts = talk.map(speech).transpose()?.unwrap_or_default();
    if let Some(song) = project.song {
        parts.extend(singing(song)?);
    }
    ensure!(!parts.is_empty(), EMPTY);
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edit::Document, lip::studio, test_scene};
    use std::fs;

    const PROJECT: &str = r#"{"appVersion":"0.25.0","talk":{"audioKeys":["first","next"],"audioItems":{"next":{"text":"い","query":{"prePhonemeLength":0.1,"postPhonemeLength":0.1,"speedScale":1,"pauseLengthScale":1,"accentPhrases":[{"moras":[{"text":"イ","vowel":"i","vowelLength":0.3,"pitch":0}],"accent":1}]}},"first":{"text":"か","query":{"prePhonemeLength":0.2,"postPhonemeLength":0.2,"speedScale":2,"pauseLengthScale":2,"accentPhrases":[{"moras":[{"text":"カ","consonant":"k","consonantLength":0.2,"vowel":"a","vowelLength":0.4,"pitch":0}],"accent":1,"pauseMora":{"text":"、","vowel":"pau","vowelLength":0.1,"pitch":0}}]}}}},"song":{"tpqn":480,"tempos":[{"position":0,"bpm":120},{"position":960,"bpm":60}],"trackOrder":["main"],"tracks":{"main":{"name":"Timing","notes":[{"position":480,"duration":480,"lyric":"あ","noteNumber":60},{"position":1200,"duration":480,"lyric":"い","noteNumber":60}]}}}}"#;

    #[test]
    fn vvproj_song_and_talk_follow_document_order_and_scaled_pauses() -> Result<()> {
        let bytes = PROJECT.as_bytes();
        let parts = parse(bytes)?;
        assert_eq!(
            parts.iter().map(|s| s.talk).collect::<Vec<_>>(),
            [Some(0), Some(1), Some(2), None]
        );
        assert_eq!(parts[3].name, "Timing");
        let open = |p: &Part| {
            p.notes
                .iter()
                .filter(|n| n.vowel.is_some())
                .map(|n| (n.start, n.end, n.vowel.unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(open(&parts[0]), [(3, 12, 0), (21, 30, 1)]);
        assert_eq!(open(&parts[1]), [(3, 12, 0)]);
        assert_eq!(open(&parts[2]), [(3, 12, 1)]);
        super::super::tests::roundtrip_timing("vvproj", bytes, 3)?;
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("セリフ.vvproj");
        fs::write(&input, bytes)?;
        let mut scene = test_scene::scene();
        let _model = test_scene::ModelFile::attach(&mut scene)?;
        let mut d = Document::new(scene, None);
        d.lyrics.set_score(parts, &input)?;
        studio::edit(
            &mut d,
            None,
            studio::Control::Score {
                part: 0,
                start: 6,
                song: false,
            },
            [0; 2],
        )?;
        let line = &d.lyrics.regions[0];
        assert_eq!((line.start, line.end, line.score_timing), (6, 39, false));
        assert_eq!(
            line.notes
                .iter()
                .filter(|n| n.vowel.is_some())
                .map(|s| (s.lo, s.hi))
                .collect::<Vec<_>>(),
            [(9, 18), (27, 36)]
        );
        d.history(false);
        assert!(d.lyrics.regions.is_empty());
        d.history(true);
        let saved = input.with_extension("m3we");
        d.save(saved.clone())?;
        let again = Document::open(&saved)?;
        assert_eq!(again.lyrics.regions, d.lyrics.regions);
        assert!(again.output.audio.is_none());
        Ok(())
    }
    #[test]
    fn vvproj_legacy_talk_and_incomplete_timing() -> Result<()> {
        let mut data: serde_json::Value = serde_json::from_str(PROJECT)?;
        let talk = &mut data["talk"];
        assert_eq!(parse(&serde_json::to_vec(talk)?)?.len(), 3);
        talk["audioItems"]["first"]["query"] = serde_json::Value::Null;
        let parts = parse(&serde_json::to_vec(talk)?)?;
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].talk, Some(2));
        talk["audioItems"]["next"]["query"]["speedScale"] = 0.into();
        assert!(parse(&serde_json::to_vec(talk)?).is_err());
        assert!(parse(br#"{"audioKeys":[],"audioItems":{}}"#).is_err());
        Ok(())
    }
}
