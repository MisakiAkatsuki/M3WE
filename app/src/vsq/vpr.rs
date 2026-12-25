//! VOCALOID 5–7. Read the sequence in memory. Never extract an archive,
//! resolve its audio paths or load voices, effects or plug-in state.
use super::{
    MAX_FILE, Part,
    singing::{Score, Track},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::io::{Read, Seek};
use zip::ZipArchive;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    master_track: Master,
    tracks: Vec<Lane>,
}
#[derive(Deserialize)]
struct Master {
    tempo: Tempo,
}
#[derive(Deserialize)]
struct Tempo {
    #[serde(default)]
    events: Vec<Change>,
    global: Option<Global>,
}
#[derive(Deserialize)]
struct Global {
    #[serde(rename = "isEnabled")]
    enabled: Option<bool>,
    value: Option<f64>,
}
#[derive(Deserialize)]
struct Change {
    #[serde(default)]
    pos: u32,
    value: f64,
}
#[derive(Deserialize)]
struct Lane {
    #[serde(rename = "type")]
    kind: u32,
    name: Option<String>,
    parts: Option<Vec<Clip>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Clip {
    #[serde(default)]
    pos: i64,
    is_muted: Option<bool>,
    notes: Option<Vec<Syllable>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Syllable {
    #[serde(default)]
    pos: u32,
    duration: u32,
    lyric: Option<String>,
    phoneme: Option<String>,
    is_muted: Option<bool>,
}

fn tempo(value: f64) -> Result<u32> {
    ensure!(
        (1.0..=f64::from(u32::MAX)).contains(&value),
        "歌唱データのテンポが不正です"
    );
    Ok(value.round() as u32)
}

fn sequence(bytes: &[u8]) -> Result<Vec<Part>> {
    let data: Project =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .context("VOCALOID の歌唱データを読み取れません")?;
    let clock = data.master_track.tempo;
    let fixed = clock
        .global
        .filter(|g| g.enabled == Some(true))
        .and_then(|g| g.value);
    let times = if let Some(bpm) = fixed {
        vec![(0, tempo(bpm)?)]
    } else {
        clock
            .events
            .into_iter()
            .map(|e| Ok((e.pos, tempo(e.value)?)))
            .collect::<Result<_>>()?
    };
    let mut score = Score::new(480, times)?;
    for (i, lane) in data.tracks.into_iter().enumerate() {
        // Standard singing and AI singing. Audio clips have sample positions,
        // not singing ticks, and cannot be used to create mouth keys.
        if !matches!(lane.kind, 0 | 2) {
            continue;
        }
        let mut track = Track::default();
        for part in lane.parts.into_iter().flatten() {
            if part.is_muted == Some(true) {
                continue;
            }
            let start = u32::try_from(part.pos).context("歌唱パートの開始位置が範囲外です")?;
            for note in part.notes.into_iter().flatten() {
                if note.is_muted == Some(true) {
                    continue;
                }
                score.note(
                    &mut track,
                    start,
                    note.pos,
                    note.duration,
                    note.lyric.as_deref().unwrap_or(""),
                    note.phoneme.as_deref().unwrap_or(""),
                )?;
            }
        }
        score.track(i, lane.name.as_deref().unwrap_or(""), track)?;
    }
    score.finish()
}

pub(super) fn read(input: impl Read + Seek) -> Result<Vec<Part>> {
    let mut archive = ZipArchive::new(input).context("VPR または VPRX を開けません")?;
    ensure!(
        archive.len() <= 65536,
        "VOCALOID のファイル内の項目が多すぎます"
    );
    // Both slash conventions occur in projects from Windows. Accept only
    // this exact member, even if another directory has a sequence.json.
    let mut id = None;
    for (i, name) in archive.file_names().enumerate() {
        if name.eq_ignore_ascii_case("Project/sequence.json")
            || name.eq_ignore_ascii_case("Project\\sequence.json")
        {
            ensure!(id.replace(i).is_none(), "歌唱データが重複しています");
        }
    }
    let file = archive
        .by_index(id.context("歌唱データが見つかりません")?)
        .context("歌唱データの圧縮形式を読み取れません")?;
    let size = file.size();
    ensure!(
        file.is_file() && !file.encrypted(),
        "通常の VPR または VPRX を選んでください"
    );
    ensure!(
        size <= MAX_FILE as u64 && file.compressed_size() <= MAX_FILE as u64 * 2,
        "歌唱データ部分が 32 MB を超えています"
    );
    let mut bytes = Vec::new();
    file.take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .context("歌唱データを展開できません")?;
    ensure!(
        bytes.len() as u64 == size,
        "歌唱データのサイズが一致しません"
    );
    sequence(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    fn project(name: &str, json: &str, method: CompressionMethod) -> Result<Cursor<Vec<u8>>> {
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        let opt = SimpleFileOptions::default().compression_method(method);
        out.start_file("Project/Audio/unused.wav", opt)?;
        out.write_all(b"ignored")?;
        out.start_file(name, opt)?;
        out.write_all(json.as_bytes())?;
        Ok(out.finish()?)
    }

    #[test]
    fn vpr5_standard_tempo_and_audio_track() -> Result<()> {
        let json = r#"{"masterTrack":{"tempo":{"global":{"isEnabled":false,"value":12000},
          "events":[{"pos":0,"value":12000},{"pos":960,"value":6000}]}},
          "tracks":[{"type":1,"parts":[{"pos":-44100,"wav":{"name":"unused.wav"}}]},
          {"type":0,"name":"歌","parts":[{"pos":480,"notes":[
          {"pos":0,"duration":720,"lyric":"あ","phoneme":"a"},
          {"pos":960,"duration":480,"lyric":"い","phoneme":"i"}]}]}]}"#;
        let tracks = read(project(
            "Project\\sequence.json",
            json,
            CompressionMethod::Stored,
        )?)?;
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "歌");
        let timing: Vec<_> = tracks[0]
            .notes
            .iter()
            .map(|n| (n.start, n.end, n.vowel))
            .collect();
        assert_eq!(timing, [(15, 45, Some(0)), (60, 90, Some(1))]);
        Ok(())
    }

    #[test]
    fn vpr6_ai_and_standard_tracks_with_fixed_tempo() -> Result<()> {
        let json = r#"{"masterTrack":{"tempo":{"global":{"isEnabled":true,"value":6000},
          "events":[{"pos":0,"value":12000}]}},
          "tracks":[{"type":0,"parts":[{"notes":[{"pos":0,"duration":480,"lyric":"え"}]}]},
          {"type":2,"parts":[{"pos":480,"notes":[{"pos":0,"duration":480,"lyric":"五","phoneme":"g o"}]}]}]}"#;
        let tracks = read(project(
            "Project/sequence.json",
            json,
            CompressionMethod::Deflated,
        )?)?;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].notes[0].vowel, Some(3));
        let n = &tracks[1].notes[0];
        assert_eq!((n.start, n.end, n.vowel), (30, 60, Some(4)));
        Ok(())
    }

    #[test]
    fn vprx7_muted_notes_and_inactive_parts_preserve_rests() -> Result<()> {
        let json = r#"{"masterTrack":{"tempo":{"events":[{"pos":0,"value":12000.0}]}},
          "tracks":[{"type":2,"parts":[{"pos":0,"isMuted":true,"notes":[{"duration":480,"lyric":"か"}]},
          {"pos":480,"notes":[{"pos":0,"duration":480,"lyric":"き","isMuted":true},
          {"pos":480,"duration":480,"lyric":"く","phoneme":"k M","directPitches":[]}]}]}]}"#;
        let tracks = read(project(
            "Project/sequence.json",
            json,
            CompressionMethod::Deflated,
        )?)?;
        assert_eq!(tracks[0].notes.len(), 1);
        let n = &tracks[0].notes[0];
        assert_eq!((n.start, n.end, n.vowel), (30, 45, Some(2)));
        Ok(())
    }

    #[test]
    fn vpr_only_accepts_the_project_member_and_valid_timing() -> Result<()> {
        for (path, json) in [
            ("Other/sequence.json", "{}"),
            ("Project/sequence.json", "{"),
            (
                "Project/sequence.json",
                r#"{"masterTrack":{"tempo":{"events":[{"value":0}]}},"tracks":[]}"#,
            ),
            (
                "Project/sequence.json",
                r#"{"masterTrack":{"tempo":{}},"tracks":[{"type":1}]}"#,
            ),
        ] {
            assert!(read(project(path, json, CompressionMethod::Stored)?).is_err());
        }
        assert!(read(Cursor::new(b"not a project")).is_err());
        Ok(())
    }
}
