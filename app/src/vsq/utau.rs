//! Read the score only. Voicebanks, plug-ins and backing tracks are external
//! references and are never opened when importing a vocal track.
use super::singing::{Score, Track};
use super::{MAX_NOTES, MAX_TICK, Part, SHIFT_JIS};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::borrow::Cow;

const BAD_UST: &str = "UST を読み取れません";
const BAD_USTX: &str = "USTX を読み取れません";
const BAD_TEMPO: &str = "歌唱データのテンポが不正です";

fn bpm100(value: f64) -> Result<u32> {
    let rate = (value * 100.).round();
    ensure!((1.0..=u32::MAX as f64).contains(&rate), BAD_TEMPO);
    Ok(rate as u32)
}

fn add(
    score: &mut Score,
    track: &mut Track,
    position: u32,
    length: u32,
    lyric: &str,
) -> Result<()> {
    let lyric = lyric.trim().trim_start_matches('?').trim();
    if lyric.is_empty() || lyric.eq_ignore_ascii_case("R") {
        return Ok(());
    }
    // A VCV alias starts with the preceding sound (e.g. "a い").
    // A leading '+' extends a syllable across notes in OpenUtau.
    let alias = lyric.split_whitespace().next_back().unwrap_or(lyric);
    let syllable = if alias.starts_with('+') { "ー" } else { alias };
    let vowel = match syllable.as_bytes().last() {
        Some(b'a' | b'A') => "a",
        Some(b'i' | b'I') => "i",
        Some(b'u' | b'U') => "u",
        Some(b'e' | b'E') => "e",
        Some(b'o' | b'O') => "o",
        _ => "",
    };
    score.note(track, 0, position, length, syllable, vowel)
}

fn ticks(value: &str) -> Result<u32> {
    let n = value.parse::<f64>().ok().context(BAD_UST)?;
    ensure!((0.0..=MAX_TICK as f64).contains(&n), BAD_UST);
    Ok(n as u32)
}

pub(super) fn ust(bytes: &[u8]) -> Result<Vec<Part>> {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => Cow::Borrowed(s.trim_start_matches('\u{feff}')),
        Err(_) => SHIFT_JIS
            .decode_without_bom_handling_and_without_replacement(bytes)
            .context(BAD_UST)?,
    };
    let mut lines = text.lines().map(str::trim).peekable();
    let mut title = "";
    let mut tempi = Vec::new();
    let mut notes = Vec::new();
    let (mut start, mut end) = (0u32, 0u32);
    while let Some(header) = lines.next() {
        let Some(section) = header.strip_prefix("[#").and_then(|s| s.strip_suffix(']')) else {
            continue;
        };
        if section == "TRACKEND" {
            break;
        }
        let setting = section == "SETTING";
        if !setting && section.parse::<u32>().is_err() {
            continue;
        }
        let (mut length, mut delta, mut duration) = (None, None, None);
        let (mut lyric, mut tempo) = (None, None);
        while let Some(line) = lines.next_if(|s| !s.starts_with("[#")) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "ProjectName" if setting => title = value,
                "Tempo" if !value.is_empty() => {
                    tempo = Some(bpm100(value.parse().ok().context(BAD_TEMPO)?)?)
                }
                "Length" => length = Some(ticks(value)?),
                "Delta" => delta = Some(ticks(value)?),
                "Duration" => duration = Some(ticks(value)?),
                "Lyric" => lyric = Some(value),
                _ => {}
            }
        }
        if setting {
            if let Some(bpm) = tempo {
                tempi.push((0, bpm));
            }
            continue;
        }
        ensure!(
            notes.len() < MAX_NOTES,
            "10万音符以内のファイルを選んでください"
        );
        // UST 1.x advances from the preceding end, including rests.
        // With Delta and Duration, offsets are between successive starts.
        let mut len = length.context(BAD_UST)?;
        if let (Some(delta), Some(duration)) = (delta, duration) {
            start = start.checked_add(delta).context(BAD_UST)?;
            len = duration;
        } else {
            start = end;
        }
        end = start.checked_add(len).context(BAD_UST)?;
        ensure!(len > 0 && end <= MAX_TICK, BAD_UST);
        if let Some(bpm) = tempo {
            tempi.push((start, bpm));
        }
        notes.push((start, len, lyric.context(BAD_UST)?));
    }
    let mut score = Score::new(480, tempi)?;
    let mut track = Track::default();
    for (at, len, lyric) in notes {
        add(&mut score, &mut track, at, len, lyric)?;
    }
    score.track(0, title, track)?;
    score.finish()
}

#[derive(Deserialize)]
struct Project {
    resolution: Option<u32>,
    bpm: Option<f64>,
    #[serde(default)]
    tempos: Vec<Tempo>,
    #[serde(default)]
    tracks: Vec<TrackInfo>,
    #[serde(alias = "parts")]
    voice_parts: Vec<VoicePart>,
}
#[derive(Deserialize)]
struct Tempo {
    position: u32,
    bpm: f64,
}
#[derive(Deserialize)]
struct TrackInfo {
    track_name: Option<String>,
}
#[derive(Deserialize)]
struct VoicePart {
    #[serde(default)]
    track_no: usize,
    #[serde(default)]
    position: u32,
    #[serde(default)]
    notes: Vec<Syllable>,
}
#[derive(Deserialize)]
struct Syllable {
    position: u32,
    duration: u32,
    lyric: String,
}

pub(super) fn ustx(bytes: &[u8]) -> Result<Vec<Part>> {
    let text = std::str::from_utf8(bytes).context(BAD_USTX)?;
    let mut budget = serde_saphyr::Budget::default();
    budget.max_depth = 32;
    budget.max_documents = 1;
    budget.max_anchors = 0;
    budget.max_aliases = 0;
    budget.max_merge_keys = 0;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    let file: Project =
        serde_saphyr::from_str_with_options(text.trim_start_matches('\u{feff}'), options)
            .map_err(|_| anyhow::anyhow!(BAD_USTX))?;
    ensure!(
        file.tracks.len() <= 256 && file.tempos.len() <= 100_000,
        BAD_USTX
    );
    let mut tempi = Vec::new();
    if file.tempos.is_empty() {
        if let Some(bpm) = file.bpm {
            tempi.push((0, bpm100(bpm)?));
        }
    } else {
        for tempo in file.tempos {
            tempi.push((tempo.position, bpm100(tempo.bpm)?));
        }
    }
    let mut score = Score::new(file.resolution.unwrap_or(480), tempi)?;
    let mut tracks = std::collections::BTreeMap::<usize, Track>::new();
    // A singer's parts need not be contiguous or stored in playback order.
    // Score::track orders their absolute onsets before quantizing to frames.
    for part in file.voice_parts {
        if part.notes.is_empty() {
            continue;
        }
        ensure!(
            part.track_no < 256 && (file.tracks.is_empty() || part.track_no < file.tracks.len()),
            BAD_USTX
        );
        let track = tracks.entry(part.track_no).or_default();
        for n in part.notes {
            let at = part.position.checked_add(n.position).context(BAD_USTX)?;
            ensure!(
                n.duration > 0 && at <= MAX_TICK && n.duration <= MAX_TICK - at,
                BAD_USTX
            );
            add(&mut score, track, at, n.duration, &n.lyric)?;
        }
    }
    for (i, track) in tracks {
        let name = file
            .tracks
            .get(i)
            .and_then(|info| info.track_name.as_deref());
        score.track(i, name.unwrap_or_default(), track)?;
    }
    score.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edit::Document, lip::studio, test_scene};
    use std::fs;

    const UST: &str = r#"[#VERSION]
UST Version1.2
[#SETTING]
Tempo=120.00
ProjectName=Timing
Tracks=1
[#0000]
Length=480
Lyric=R
NoteNum=60
[#0001]
Length=480
Lyric=- あ
NoteNum=60
[#0002]
Length=240
Lyric=R
NoteNum=60
Tempo=60.00
[#0003]
Length=480
Lyric=a い
NoteNum=60
[#TRACKEND]
"#;
    const USTX: &str = r#"name: Timing
ustx_version: '0.6'
resolution: 480
tempos:
- {position: 0, bpm: 120}
- {position: 960, bpm: 60}
tracks:
- track_name: First
- track_name: Second
voice_parts:
- name: Opening
  track_no: 0
  position: 0
  notes:
  - position: 0
    duration: 480
    tone: 60
    lyric: う
- name: Late
  track_no: 1
  position: 960
  notes:
  - {position: 240, duration: 480, tone: 60, lyric: い}
- name: Early
  track_no: 1
  position: 480
  notes:
  - {position: 0, duration: 480, tone: 60, lyric: あ}
wave_parts: []
"#;

    #[test]
    fn utau_score_import_matches_openutau_across_rests_and_tempo_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("試験.UST");
        let cp932 = SHIFT_JIS.encode(&UST.replace('\n', "\r\n")).0.into_owned();
        fs::write(&input, cp932)?;
        fs::write(input.with_extension("ustx"), USTX)?;
        let parts = super::super::read(&input)?;
        assert_eq!(parts, ust(format!("\u{feff}{UST}").as_bytes())?);
        assert_eq!(parts[0].name, "Timing");
        let other = super::super::read(&input.with_extension("ustx"))?;
        assert_eq!(
            (other.len(), other[0].name.as_str(), other[1].name.as_str()),
            (2, "First", "Second")
        );
        let first = &other[0].notes[0];
        assert_eq!((first.start, first.end, first.vowel), (0, 15, Some(2)));
        assert_eq!(parts[0].notes, other[1].notes);
        for (ext, scores, part) in [("UST", parts, 0), ("ustx", other, 1)] {
            let mut scene = test_scene::scene();
            let _model = test_scene::ModelFile::attach(&mut scene)?;
            let mut d = Document::new(scene, None);
            d.lyrics.set_score(scores, &input.with_extension(ext))?;
            studio::edit(
                &mut d,
                None,
                studio::Control::Score {
                    part,
                    start: 0,
                    song: true,
                },
                [0; 2],
            )?;
            let line = &d.lyrics.regions[0];
            assert_eq!(line.text, "あい");
            let spans: Vec<_> = line.notes.iter().map(|n| (n.lo, n.hi, n.vowel)).collect();
            assert_eq!(spans, [(15, 30, Some(0)), (45, 75, Some(1))]);
            d.history(false);
            assert!(d.lyrics.regions.is_empty());
            d.history(true);
            let saved = dir.path().join(format!("{ext}.m3we"));
            d.save(saved.clone())?;
            let reopened = Document::open(&saved)?;
            assert_eq!(reopened.lyrics.regions, d.lyrics.regions);
            assert!(reopened.output.audio.is_none());
        }
        Ok(())
    }

    #[test]
    fn utau_relative_starts_continuations_and_invalid_data() -> Result<()> {
        let source = "[#0000]\nLength=480\nLyric=?ka\n[#0001]\nLength=480\nDelta=480\nDuration=240\nLyric=+~";
        let score = ust(source.as_bytes())?;
        let second = &score[0].notes[1];
        assert_eq!((second.start, second.end, second.vowel), (15, 23, Some(0)));
        assert!(ust(UST.replace("Tempo=60.00", "Tempo=NaN").as_bytes()).is_err());
        assert!(ust(b"[#0000]\nLength=480\nLyric=R").is_err());
        assert!(ustx(USTX.replace("track_no: 1", "track_no: 9").as_bytes()).is_err());
        assert!(
            ustx(
                USTX.replace("position: 240", "position: 4294967295")
                    .as_bytes()
            )
            .is_err()
        );
        assert!(ustx(USTX.replace("bpm: 60", "bpm: 0").as_bytes()).is_err());
        assert!(ustx(b"voice_parts: [").is_err());
        Ok(())
    }
}
