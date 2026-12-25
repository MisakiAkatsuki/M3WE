//! VSQX and newer VOCALOID projects store tempo as hundredths of a BPM.
//! Positions are absolute in the project and relative inside a singing part.
use super::{MAX_FRAME, MAX_NOTES, MAX_TEXT, MAX_TICK, Note, Part, letters, vowel};
use anyhow::{Context, Result, ensure};

// Accumulate in subframes × ticks per quarter. Rounding each section to a
// frame (or each beat to a whole microsecond) makes long tracks drift.
const SCALE: u128 = 1_000_000_000_000;

struct Tempo {
    at: u32,
    bpm100: u32,
    elapsed: u128,
}
impl Tempo {
    fn time(&self, at: u32) -> u128 {
        let ticks = u128::from(at - self.at);
        let bpm = u128::from(self.bpm100);
        self.elapsed + (ticks * 30 * 60 * 100 * SCALE + bpm / 2) / bpm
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
pub(super) struct Track(Vec<(u32, u32, String, String)>);

impl Score {
    pub(super) fn new(resolution: u32, mut times: Vec<(u32, u32)>) -> Result<Self> {
        ensure!(
            (1..32768).contains(&resolution),
            "歌唱データの時間分解能が不正です"
        );
        ensure!(times.len() <= 100_000, "テンポの変更が多すぎます");
        times.sort_by_key(|t| t.0);
        let mut changes = vec![Tempo {
            at: 0,
            bpm100: 12_000,
            elapsed: 0,
        }];
        for (at, bpm100) in times {
            ensure!(at <= MAX_TICK && bpm100 > 0, "歌唱データのテンポが不正です");
            let previous = changes.last_mut().unwrap();
            if at == previous.at {
                previous.bpm100 = bpm100;
            } else {
                let elapsed = previous.time(at);
                changes.push(Tempo {
                    at,
                    bpm100,
                    elapsed,
                });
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
    fn frame(&self, at: u32) -> Result<u32> {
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
            .push((tick, length, lyric.to_owned(), phonetic.to_owned()));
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
        for (tick, length, lyric, phonetic) in track.0 {
            let start = self.frame(tick)?;
            let end = self.frame(tick + length)?.max(start + 1);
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
        self.tracks.push(Part { name, notes });
        Ok(())
    }
    pub(super) fn finish(self) -> Result<Vec<Part>> {
        ensure!(
            !self.tracks.is_empty(),
            "歌唱トラックに読み込める音符がありません"
        );
        Ok(self.tracks)
    }
}
