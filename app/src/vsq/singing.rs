//! Shared tempo map for vocal tracks, including high-resolution note groups.
//! Positions are absolute in the project and relative inside a singing part.
use super::{MAX_FRAME, MAX_NOTES, MAX_TEXT, MAX_TICK, Note, Part, letters, vowel};
use anyhow::{Context, Result, ensure};

// Accumulate in subframes × ticks per quarter. Rounding each section to a
// frame (or each beat to a whole microsecond) makes long tracks drift.
const SCALE: u128 = 1_000_000_000_000;
const BPM_UNIT: u64 = 1_000_000;
const MAX_POSITION: u64 = (1 << 53) - 1;

pub(super) fn roman_vowel(text: &str) -> &'static str {
    match text.trim().as_bytes().last() {
        Some(b'a' | b'A') => "a",
        Some(b'i' | b'I') => "i",
        Some(b'u' | b'U') => "u",
        Some(b'e' | b'E') => "e",
        Some(b'o' | b'O') => "o",
        _ => "",
    }
}

pub(super) fn bpm(value: f64) -> Result<u64> {
    let units = (value * BPM_UNIT as f64).round();
    ensure!(
        (1.0..=MAX_POSITION as f64).contains(&units),
        "歌唱データのテンポが不正です"
    );
    Ok(units as u64)
}

struct Tempo {
    at: u64,
    rate: u64,
    elapsed: u128,
}
impl Tempo {
    fn time(&self, at: u64) -> u128 {
        let ticks = u128::from(at - self.at);
        let bpm = u128::from(self.rate);
        self.elapsed + (ticks * 30 * 60 * u128::from(BPM_UNIT) * SCALE + bpm / 2) / bpm
    }
}

pub(super) struct Score {
    resolution: u32,
    changes: Vec<Tempo>,
    tracks: Vec<Part>,
    remaining: usize,
    text: usize,
}

#[derive(Default)]
pub(super) struct Track(Vec<(u64, u64, String, String)>);

impl Score {
    pub(super) fn new(resolution: u32, times: Vec<(u32, u32)>) -> Result<Self> {
        ensure!(
            (1..32768).contains(&resolution),
            "歌唱データの時間分解能が不正です"
        );
        ensure!(
            times.iter().all(|&(tick, _)| tick <= MAX_TICK),
            "歌唱データのテンポが不正です"
        );
        // VOCALOID stores BPM in hundredths.
        Self::precise(
            resolution,
            times
                .into_iter()
                .map(|(at, rate)| (u64::from(at), u64::from(rate) * (BPM_UNIT / 100)))
                .collect(),
        )
    }
    pub(super) fn precise(resolution: u32, mut times: Vec<(u64, u64)>) -> Result<Self> {
        ensure!(resolution != 0, "歌唱データの時間分解能が不正です");
        ensure!(times.len() <= 100_000, "テンポの変更が多すぎます");
        times.sort_by_key(|t| t.0);
        let mut changes = vec![Tempo {
            at: 0,
            rate: 120 * BPM_UNIT,
            elapsed: 0,
        }];
        for (at, rate) in times {
            ensure!(
                at <= MAX_POSITION && rate > 0,
                "歌唱データのテンポが不正です"
            );
            let previous = changes.last_mut().unwrap();
            if at == previous.at {
                previous.rate = rate;
            } else {
                let elapsed = previous.time(at);
                changes.push(Tempo { at, rate, elapsed });
            }
        }
        Ok(Self {
            resolution,
            changes,
            tracks: vec![],
            remaining: MAX_NOTES,
            text: MAX_TEXT,
        })
    }
    fn frame(&self, at: u64) -> Result<u32> {
        let i = self.changes.partition_point(|c| c.at <= at) - 1;
        let elapsed = self.changes[i].time(at);
        let unit = u128::from(self.resolution) * SCALE;
        // Each section can lose at most half a unit of subframe precision.
        let rounded = (elapsed + unit / 2 + i as u128) / unit;
        ensure!(
            rounded <= u128::from(MAX_FRAME),
            "歌唱データがシーンの上限を超えています"
        );
        Ok(rounded as u32)
    }
    pub(super) fn note(
        &mut self,
        track: &mut Track,
        offset: u32,
        pos: u32,
        length: u32,
        lyric: &str,
        phonetic: &str,
    ) -> Result<()> {
        let tick = offset.checked_add(pos).context("音符の位置が範囲外です")?;
        ensure!(
            length > 0 && tick < MAX_TICK && length <= MAX_TICK - tick,
            "音符の長さが範囲外です"
        );
        self.span(
            track,
            u64::from(tick),
            u64::from(tick + length),
            lyric,
            phonetic,
        )
    }
    pub(super) fn span(
        &mut self,
        track: &mut Track,
        tick: u64,
        end: u64,
        lyric: &str,
        phonetic: &str,
    ) -> Result<()> {
        ensure!(tick < end && end <= MAX_POSITION, "音符の長さが範囲外です");
        ensure!(
            letters(lyric) <= 512 && letters(phonetic) <= 512,
            "歌詞または発音記号が長すぎます"
        );
        self.remaining = self
            .remaining
            .checked_sub(1)
            .context("10万音符以内のファイルを選んでください")?;
        self.text = self
            .text
            .checked_sub(lyric.len() + phonetic.len())
            .context("歌詞データが大きすぎます")?;
        track
            .0
            .push((tick, end, lyric.to_owned(), phonetic.to_owned()));
        Ok(())
    }
    pub(super) fn track(&mut self, index: usize, name: &str, mut track: Track) -> Result<()> {
        if track.0.is_empty() {
            return Ok(());
        }
        ensure!(
            self.tracks.len() < 256 && letters(name) <= 512,
            "歌唱トラックの数または名前が上限を超えています"
        );
        let name = if name.trim().is_empty() {
            format!("#{}", index + 1)
        } else {
            name.trim().to_owned()
        };
        track.0.sort_by_key(|n| n.0);
        let mut previous = None;
        let mut notes = Vec::with_capacity(track.0.len());
        for (tick, until, lyric, phonetic) in track.0 {
            let start = self.frame(tick)?;
            let end = self.frame(until)?.max(start + 1);
            ensure!(
                u64::from(end) <= MAX_FRAME,
                "音符がシーンの上限を超えています"
            );
            previous = vowel(&lyric, &phonetic, previous);
            notes.push(Note {
                start,
                end,
                lyric,
                vowel: previous,
            });
        }
        self.tracks.push(Part {
            name,
            notes,
            talk: None,
        });
        Ok(())
    }
    pub(super) fn into_tracks(self) -> Vec<Part> {
        self.tracks
    }
    pub(super) fn finish(self) -> Result<Vec<Part>> {
        ensure!(
            !self.tracks.is_empty(),
            "歌唱トラックに読み込める音符がありません"
        );
        Ok(self.tracks)
    }
}
