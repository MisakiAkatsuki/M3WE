//! Synthesizer V Studio. Keep the native 705,600,000 blicks per quarter
//! until frame conversion so shared groups and tempo changes stay in sync.
use super::singing::{Score, Track, bpm, roman_vowel};
use super::{MAX_NOTES, Part};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::HashMap;

const QUARTER: u32 = 705_600_000;
const BAD: &str = "SVP を読み取れません";

#[derive(Deserialize)]
struct Project {
    time: Clock,
    #[serde(default)]
    library: Vec<Group>,
    tracks: Vec<Lane>,
}
#[derive(Deserialize)]
struct Clock {
    #[serde(default)]
    tempo: Vec<Tempo>,
}
#[derive(Deserialize)]
struct Tempo {
    position: u64,
    bpm: f64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lane {
    #[serde(default)]
    name: String,
    disp_order: Option<usize>,
    main_group: Option<Group>,
    #[serde(default)]
    main_ref: Reference,
    #[serde(default)]
    groups: Vec<Reference>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Reference {
    #[serde(rename = "groupID")]
    id: String,
    blick_offset: i64,
    blick_absolute_begin: Option<i64>,
    blick_absolute_end: Option<i64>,
    is_instrumental: bool,
    mute: bool,
}
#[derive(Deserialize)]
struct Group {
    uuid: Option<String>,
    #[serde(default)]
    notes: Vec<Syllable>,
}
#[derive(Deserialize)]
struct Syllable {
    onset: i64,
    duration: i64,
    #[serde(default)]
    lyrics: String,
    #[serde(default)]
    phonemes: String,
}

fn include(
    score: &mut Score,
    track: &mut Track,
    group: &Group,
    reference: &Reference,
    remaining: &mut usize,
) -> Result<()> {
    // Bound work after expanding references, even when a group is clipped.
    *remaining = remaining
        .checked_sub(group.notes.len())
        .context("10万音符以内のファイルを選んでください")?;
    for n in &group.notes {
        ensure!(n.duration > 0, BAD);
        let at = reference.blick_offset.checked_add(n.onset).context(BAD)?;
        let end = at.checked_add(n.duration).context(BAD)?;
        let start = at.max(reference.blick_absolute_begin.unwrap_or(0)).max(0);
        let end = match reference.blick_absolute_end {
            Some(limit) if limit > 0 => end.min(limit),
            _ => end,
        };
        if end <= start {
            continue;
        }
        let lyric = n.lyrics.trim().trim_start_matches('\'');
        let phones = if n.phonemes.is_empty() {
            roman_vowel(lyric)
        } else {
            &n.phonemes
        };
        score.span(track, start as u64, end as u64, lyric, phones)?;
    }
    Ok(())
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Part>> {
    // Version 1 projects can carry a trailing NUL after the JSON document.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut project: Project =
        serde_json::from_slice(bytes.strip_suffix(&[0]).unwrap_or(bytes)).context(BAD)?;
    ensure!(
        project.tracks.len() <= 256 && project.time.tempo.len() <= 100_000,
        BAD
    );
    let times = project
        .time
        .tempo
        .into_iter()
        .map(|t| Ok((t.position, bpm(t.bpm)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut score = Score::precise(QUARTER, times)?;
    let mut library = HashMap::new();
    for group in &project.library {
        let id = group
            .uuid
            .as_deref()
            .filter(|id| !id.is_empty())
            .context(BAD)?;
        ensure!(library.insert(id, group).is_none(), BAD);
    }
    let mut remaining = MAX_NOTES;
    project
        .tracks
        .sort_by_key(|t| t.disp_order.unwrap_or(usize::MAX));
    for (i, lane) in project.tracks.into_iter().enumerate() {
        if lane.main_ref.is_instrumental {
            continue;
        }
        let mut track = Track::default();
        if !lane.main_ref.mute {
            if let Some(main) = lane.main_group.as_ref() {
                include(&mut score, &mut track, main, &lane.main_ref, &mut remaining)?;
            } else if !lane.main_ref.id.is_empty() {
                let main = library.get(lane.main_ref.id.as_str()).context(BAD)?;
                include(&mut score, &mut track, main, &lane.main_ref, &mut remaining)?;
            }
        }
        for r in lane.groups {
            if r.is_instrumental || r.mute {
                continue;
            }
            let group = library.get(r.id.as_str()).context(BAD)?;
            include(&mut score, &mut track, group, &r, &mut remaining)?;
        }
        score.track(i, &lane.name, track)?;
    }
    score.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIRST: &str = r#"{"version":100,"time":{"tempo":[{"position":0,"bpm":120},{"position":1411200000,"bpm":60}]},"library":[{"uuid":"group-A","notes":[{"onset":352800000,"duration":705600000,"lyrics":"い","pitch":60}]}],"tracks":[{"name":"Timing","mainGroup":{"uuid":"main","notes":[{"onset":705600000,"duration":705600000,"lyrics":"あ","pitch":60}]},"mainRef":{"groupID":"main","blickOffset":0},"groups":[{"groupID":"group-A","blickOffset":1411200000}]}]}"#;
    const SECOND: &str = r#"{"version":182,"time":{"tempo":[{"position":0,"bpm":120},{"position":1411200000,"bpm":60}]},"library":[{"uuid":"group-B","notes":[{"onset":0,"duration":705600000,"lyrics":"い","phonemes":"i","pitch":60,"musicalType":"singing"}]}],"tracks":[{"name":"Timing","mainGroup":{"uuid":"main-2","notes":[{"onset":705600000,"duration":705600000,"lyrics":"あ","pitch":60,"musicalType":"singing"}]},"mainRef":{"groupID":"main-2","blickOffset":0},"groups":[{"groupID":"group-B","blickOffset":1764000000,"blickAbsoluteBegin":0,"blickAbsoluteEnd":-1},{"groupID":"group-B","blickOffset":0,"mute":true}]},{"name":"Backing","mainRef":{"isInstrumental":true}}]}"#;

    #[test]
    fn svp_groups_keep_offsets_tempo_and_file_endings() -> Result<()> {
        let a = format!("\u{feff}{FIRST}\0");
        let b = SECOND.as_bytes();
        assert_eq!(parse(a.as_bytes())?, parse(b)?);
        for bytes in [a.as_bytes(), b] {
            super::super::tests::roundtrip_timing("svp", bytes, 0)?;
        }
        Ok(())
    }
    #[test]
    fn svp_group_reuse_and_invalid_references() -> Result<()> {
        let repeated = SECOND.replace("\"mute\":true", "\"mute\":false");
        let t = parse(repeated.as_bytes())?;
        assert_eq!(t[0].notes.len(), 3);
        let n = &t[0].notes[0];
        assert_eq!((n.start, n.end, n.vowel), (0, 15, Some(1)));
        assert!(
            parse(
                FIRST
                    .replace("groupID\":\"group-A", "groupID\":\"missing")
                    .as_bytes()
            )
            .is_err()
        );
        assert!(
            parse(
                FIRST
                    .replace("1411200000", "9223372036854775807")
                    .as_bytes()
            )
            .is_err()
        );
        Ok(())
    }
}
