//! Import singing tracks for lip sync without changing the source.
//! Keep the pre-measure: shifting the first syllable is an editor decision.
mod musicxml;
mod singing;
mod svp;
mod utau;
mod vpr;
mod vsqx;
mod vvproj;
use anyhow::{Context, Result, bail, ensure};
use encoding_rs::SHIFT_JIS;
use std::{collections::HashMap, fs::File, io::Read, path::Path};

const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_TEXT: usize = 8 * 1024 * 1024;
const MAX_NOTES: usize = 100_000;
const MAX_TICK: u32 = i32::MAX as u32;
const MAX_FRAME: u64 = 1_000_000;
pub(crate) const EXTENSIONS: &[&str] = &[
    "vsq","vsqx","vpr","vprx","ust","ustx","svp","vvproj","musicxml","xml","mxl",
];
pub(crate) const FORMATS: &str = "VOCALOID / UTAU / OpenUtau / Synthesizer V / VOICEVOX / MusicXML";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub notes: Vec<Note>,
    /// None for singing, 0 for the whole talk and 1-based indexes for individual lines.
    pub talk: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub start: u32,
    pub end: u32,
    pub lyric: String,
    pub vowel: Option<usize>,
}

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (prefix, rest) = self
            .0
            .split_at_checked(n)
            .context("VSQ データが途中で切れています")?;
        self.0 = rest;
        Ok(prefix)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into()?))
    }
    fn chunk(&mut self, tag: &[u8; 4]) -> Result<Self> {
        ensure!(
            self.take(4)? == tag,
            "VSQ のヘッダーまたはトラックがありません"
        );
        let n = u32::from_be_bytes(self.take(4)?.try_into()?);
        Ok(Self(self.take(n as usize)?))
    }
    fn variable(&mut self) -> Result<u32> {
        let mut n = 0;
        for _ in 0..4 {
            let b = self.byte()?;
            n = (n << 7) | u32::from(b & 127);
            if b < 128 {
                return Ok(n);
            }
        }
        bail!("MIDI の可変長数値が不正です")
    }
    fn payload(&mut self) -> Result<&'a [u8]> {
        let n = self.variable()?;
        self.take(n as usize)
    }
}

#[derive(Clone, Copy)]
struct Segment {
    tick: u32,
    elapsed: u64,
    tempo: u32,
}
impl Segment {
    fn at(self, tick: u32) -> u64 {
        self.elapsed + u64::from(tick - self.tick) * u64::from(self.tempo)
    }
}
struct Timeline {
    division: u16,
    tempos: Vec<Segment>,
}
impl Timeline {
    fn new(division: u16) -> Self {
        Self {
            division,
            tempos: vec![Segment {
                tick: 0,
                elapsed: 0,
                tempo: 500_000,
            }],
        }
    }
    fn set(&mut self, tick: u32, tempo: u32) -> Result<()> {
        ensure!(
            tempo > 0 && self.tempos.len() < 100_000,
            "VSQ のテンポ情報が不正か変更が多すぎます"
        );
        let last = self.tempos.last_mut().unwrap();
        let segment = Segment {
            tick,
            tempo,
            elapsed: last.at(tick),
        };
        if tick == last.tick {
            *last = segment
        } else {
            self.tempos.push(segment)
        }
        Ok(())
    }
    fn frame(&self, tick: u32) -> Result<u32> {
        // Accumulate whole tick*microsecond units. Round only once per note
        // endpoint, including tempo changes inside a note and exact half frames.
        let i = self.tempos.partition_point(|s| s.tick <= tick) - 1;
        let num = self.tempos[i].at(tick) * 30;
        let den = u64::from(self.division) * 1_000_000;
        ensure!(
            num <= den * MAX_FRAME,
            "VSQ がシーンの上限（1,000,000 F）を超えています"
        );
        Ok(((num + den / 2) / den) as u32)
    }
}
fn decode(bytes: &[u8]) -> Result<String> {
    SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|s| s.into_owned())
        .context("VSQ の歌詞またはトラック名を Windows-31J で読み取れません")
}
pub fn read(path: &Path) -> Result<Vec<Part>> {
    let ext = crate::project::extension(path);
    ensure!(EXTENSIONS.contains(&ext.as_str()), "歌唱データを選んでください");
    let path = crate::project::local(path, false)?;
    if matches!(ext.as_str(), "vpr" | "vprx") {
        return vpr::read(std::io::BufReader::new(File::open(path)?));
    }
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_FILE, "32 MB 以内の歌唱データを選んでください");
    match ext.as_str() {
        "ust" => utau::ust(&data),
        "ustx" => utau::ustx(&data),
        "svp" => svp::parse(&data),
        "vvproj" => vvproj::parse(&data),
        "musicxml" | "xml" => musicxml::parse(&data),
        "mxl" => musicxml::compressed(&data),
        "vsqx" => vsqx::parse(&data),
        _ => parse(&data),
    }
}

struct Limit {
    events: usize,
    notes: usize,
}
fn parse(data: &[u8]) -> Result<Vec<Part>> {
    let mut input = Cursor(data);
    let mut header = input.chunk(b"MThd")?;
    let (format, count, division) = (header.word()?, header.word()?, header.word()?);
    ensure!(
        format == 1 && (2..=17).contains(&count) && (1..32768).contains(&division),
        "VSQ は SMF 形式1（歌唱トラック1〜16、拍単位）に対応しています"
    );
    let mut time = Timeline::new(division);
    let mut limit = Limit {
        events: 2_000_000,
        notes: MAX_NOTES,
    };
    let mut parts = Vec::new();
    for index in 0..count {
        let track = input.chunk(b"MTrk")?;
        if let Some(part) = track_events(track, index, &mut time, &mut limit)
            .with_context(|| format!("VSQ トラック {index}"))?
        {
            parts.push(part)
        }
    }
    ensure!(!parts.is_empty(), "VSQ に歌詞と発音を含む音符がありません");
    Ok(parts)
}

fn track_events(
    mut input: Cursor<'_>,
    index: u16,
    time: &mut Timeline,
    limit: &mut Limit,
) -> Result<Option<Part>> {
    let mut tick = 0u32;
    let mut running = 0u8;
    let mut sequence = 0u32;
    let mut name = format!("トラック {index}");
    let mut text = Vec::new();
    while !input.0.is_empty() {
        limit.events = limit
            .events
            .checked_sub(1)
            .context("MIDI イベントが200万件を超えています")?;
        tick = tick
            .checked_add(input.variable()?)
            .filter(|&n| n <= MAX_TICK)
            .context("トラック時刻が範囲外です")?;
        match input.byte()? {
            0xf0 | 0xf7 => {
                running = 0;
                input.payload()?;
            }
            0xff => {
                running = 0;
                let kind = input.byte()?;
                let bytes = input.payload()?;
                match (index, kind) {
                    (_, 0x2f) => {
                        ensure!(
                            bytes.is_empty() && input.0.is_empty(),
                            "トラック終端が不正です"
                        );
                        if index == 0 || sequence == 0 {
                            return Ok(None);
                        }
                        // CP932 lead/trail bytes can straddle adjacent DM packets.
                        return part(&decode(&text)?, name, time, limit);
                    }
                    (0, 0x51) => {
                        ensure!(bytes.len() == 3, "テンポのデータ長が不正です");
                        time.set(tick, u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]))?;
                    }
                    (1.., 3) if bytes.len() <= 512 => {
                        let value = decode(bytes)?;
                        let label = value.trim_end_matches('\0').trim();
                        if !label.is_empty() {
                            name = label.into()
                        }
                    }
                    (1.., 1) if bytes.starts_with(b"DM:") => {
                        let fragment = &bytes[3..];
                        let sep = fragment
                            .iter()
                            .position(|&b| b == b':')
                            .context("DM テキストに番号がありません")?;
                        ensure!(
                            (4..=8).contains(&sep)
                                && fragment[..sep].iter().all(u8::is_ascii_digit),
                            "DM テキスト番号が不正です"
                        );
                        let n = std::str::from_utf8(&fragment[..sep])?.parse::<u32>()?;
                        ensure!(n == sequence, "DM テキスト番号が連続していません");
                        sequence += 1;
                        let payload = &fragment[sep + 1..];
                        ensure!(
                            text.len() + payload.len() <= MAX_TEXT,
                            "1トラックのテキストが8 MBを超えています"
                        );
                        text.extend_from_slice(payload);
                    }
                    _ => {}
                }
            }
            0xf1..=0xfe => bail!("MIDI ステータスが不正です"),
            status => {
                // Channel messages are irrelevant to the lyric timing, but
                // running status consumes one fewer payload byte.
                if status >= 128 {
                    running = status
                }
                ensure!(running != 0, "MIDI メッセージの種類が不明です");
                let n = if matches!(running >> 4, 12 | 13) {
                    1
                } else {
                    2
                };
                input.take(n - usize::from(status < 128))?;
            }
        }
    }
    bail!("トラックの終端がありません")
}
fn value(raw: &str) -> Result<u32> {
    ensure!(
        raw.as_bytes().iter().all(u8::is_ascii_digit),
        "音符の開始時刻または長さが不正です"
    );
    raw.parse::<u32>()
        .ok()
        .filter(|&n| n <= MAX_TICK)
        .context("音符の開始時刻または長さが範囲外です")
}
fn letters(s: &str) -> usize {
    s.encode_utf16().count()
}

#[derive(Default)]
struct Event {
    note: bool,
    length: u32,
    handle: String,
}
fn part(text: &str, mut name: String, time: &Timeline, limit: &mut Limit) -> Result<Option<Part>> {
    let mut events = Vec::new();
    let mut ids = HashMap::<String, Event>::new();
    let mut handles = HashMap::new();
    let mut section = String::new();
    // Split CR-only files too, without counting CRLF as two lines.
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    for (i, raw) in normalized.lines().enumerate() {
        ensure!(
            i < 800_000 && letters(raw) <= 16_384,
            "トラックの行数または行の文字数が上限を超えています"
        );
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            ensure!(
                line.ends_with(']') && letters(line) <= 128,
                "セクション名が不正です"
            );
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            if section.starts_with("id#") {
                ensure!(
                    ids.len() < MAX_NOTES * 2
                        && ids.insert(section.clone(), Event::default()).is_none(),
                    "イベント数が多すぎるかIDが重複しています"
                );
            }
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            continue;
        };
        let (key, v) = (left.trim(), right.trim());
        match section.as_str() {
            "common" if key == "Name" && !v.is_empty() => {
                ensure!(letters(v) <= 512, "トラック名が長すぎます");
                name = v.into();
            }
            "eventlist" => {
                let tick = value(key)?;
                for raw_id in v.split(',').map(str::trim) {
                    if raw_id == "EOS" {
                        continue;
                    }
                    let id = raw_id.to_ascii_lowercase();
                    ensure!(
                        id.starts_with("id#") && letters(&id) <= 128,
                        "音符のイベントIDが不正です"
                    );
                    ensure!(
                        events.len() < MAX_NOTES * 2,
                        "トラックのイベント一覧が上限を超えています"
                    );
                    events.push((tick, id));
                }
            }
            id if id.starts_with("id#") => {
                let e = ids.get_mut(id).unwrap();
                match key {
                    "Type" => e.note = v.eq_ignore_ascii_case("Anote"),
                    "Length" => e.length = value(v)?,
                    "LyricHandle" => e.handle = v.to_ascii_lowercase(),
                    _ => {}
                }
            }
            id if id.starts_with("h#") && key == "L0" => {
                ensure!(
                    handles.len() < MAX_NOTES
                        && handles.insert(section.clone(), words(v)?).is_none(),
                    "歌詞数が多すぎるか歌詞の参照IDが重複しています"
                );
            }
            _ => {}
        }
    }
    events.sort_by_key(|e| e.0);
    let mut notes = Vec::new();
    let mut previous = None;
    for (tick, id) in events {
        let e = ids.get(&id).context("イベント一覧の参照先がありません")?;
        if !e.note {
            continue;
        }
        ensure!(
            e.length > 0 && e.length <= MAX_TICK - tick,
            "音符の長さが範囲外です"
        );
        let (lyric, phonetic) = handles
            .get(&e.handle)
            .context("音符に対応する歌詞情報がありません")?;
        limit.notes = limit
            .notes
            .checked_sub(1)
            .context("VSQ 全体で10万音符以内にしてください")?;
        let start = time.frame(tick)?;
        let end = time.frame(tick + e.length)?.max(start + 1);
        ensure!(end as u64 <= MAX_FRAME, "音符がシーン上限を超えます");
        previous = vowel(lyric, phonetic, previous);
        notes.push(Note {
            start,
            end,
            lyric: lyric.clone(),
            vowel: previous,
        });
    }
    Ok((!notes.is_empty()).then_some(Part { name, notes, talk: None }))
}
fn words(line: &str) -> Result<(String, String)> {
    fn field(input: &str) -> Result<(String, &str)> {
        let s = input.trim_start();
        let Some(mut tail) = s.strip_prefix('"') else {
            let end = s.find(',').unwrap_or(s.len());
            return Ok((s[..end].trim().into(), &s[end..]));
        };
        let mut result = String::new();
        loop {
            let i = tail.find('"').context("歌詞の引用符が閉じていません")?;
            result.push_str(&tail[..i]);
            tail = &tail[i + 1..];
            if let Some(rest) = tail.strip_prefix('"') {
                result.push('"');
                tail = rest;
            } else {
                return Ok((result, tail.trim_start()));
            }
        }
    }
    let (lyric, tail) = field(line)?;
    let (phonetic, tail) = field(
        tail.strip_prefix(',')
            .context("歌詞と発音記号の区切りがありません")?,
    )?;
    ensure!(
        letters(&lyric) <= 512
            && letters(&phonetic) <= 512
            && (tail.is_empty() || tail.starts_with(',')),
        "歌詞または発音記号が長すぎるか形式が不正です"
    );
    Ok((lyric, phonetic))
}

fn vowel(lyric: &str, phonetic: &str, previous: Option<usize>) -> Option<usize> {
    let lyric = lyric.trim();
    match lyric {
        "-" | "ー" | "−" | "ｰ" | "－" => return previous,
        "ん" | "ン" | "っ" | "ッ" | "ﾝ" | "ｯ" | "sil" | "br" => return None,
        _ => {}
    }
    for token in phonetic.split_whitespace().rev() {
        match token.trim_end_matches(':') {
            "a" => return Some(0),
            "i" => return Some(1),
            "M" | "u" => return Some(2),
            "e" => return Some(3),
            "o" => return Some(4),
            _ => {}
        }
    }
    let kana = lyric
        .trim_end_matches(['ﾞ', 'ﾟ', '\u{3099}', '\u{309a}'])
        .chars()
        .next_back()?;
    crate::express::sounds(&kana.to_string())
        .ok()?
        .last()
        .copied()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    // Compare formats at the editor boundary, including the actual saved regions.
    pub(super) fn roundtrip_timing(ext: &str, bytes: &[u8], part: usize) -> Result<()> {
        use crate::{edit::Document, lip::studio, test_scene};
        use std::fs;
        let dir = tempfile::tempdir()?;
        let input = dir.path().join(format!("試験.{ext}"));
        fs::write(&input, bytes)?;
        let scores = read(&input)?;
        let mut scene = test_scene::scene();
        let _model = test_scene::ModelFile::attach(&mut scene)?;
        let mut d = Document::new(scene, None);
        d.lyrics.set_score(scores, &input)?;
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
        Ok(())
    }
    #[test]
    fn dm_join_tempo_and_parts() -> Result<()> {
        fn chunk(data: &mut Vec<u8>, tag: &[u8; 4], bytes: &[u8]) {
            data.extend_from_slice(tag);
            data.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            data.extend_from_slice(bytes);
        }
        let mut file = Vec::new();
        chunk(&mut file, b"MThd", &[0, 1, 0, 3, 1, 224]);
        chunk(
            &mut file,
            b"MTrk",
            &[
                0, 0xff, 0x51, 3, 7, 0xa1, 0x20, 0x92, 0x60, 0xff, 0x51, 3, 15, 0x42, 0x40, 0,
                0xff, 0x2f, 0,
            ],
        );
        for (name, kanji, phonetic) in [("主旋律", "愛", "a:"), ("副旋律", "す", "s M")] {
            let source = format!(
                "[Common]\nName={name}\n[EventList]\n2640=ID#2\n1920=ID#1\n2880=EOS\n[ID#1]\nType=Anote\nLength=720\nLyricHandle=h#1\n[ID#2]\nType=Anote\nLength=240\nLyricHandle=h#2\n[h#1]\nL0=\"{kanji}\",\"{phonetic}\",0,64,0,0\n[h#2]\nL0=\"ー\",\"\",0\n"
            );
            let (bytes, _, error) = SHIFT_JIS.encode(&source);
            assert!(!error);
            let mut track = Vec::new();
            let mut k = 0;
            let mut seq = 0;
            while k < bytes.len() {
                let first = bytes.windows(3).position(|b| b == b"L0=").unwrap() + 5;
                let end =
                    (k + 96)
                        .min(bytes.len())
                        .min(if k < first { first } else { bytes.len() });
                track.extend_from_slice(&[0, 0xff, 1, (8 + end - k) as u8]);
                track.extend_from_slice(format!("DM:{seq:04}:").as_bytes());
                track.extend_from_slice(&bytes[k..end]);
                k = end;
                seq += 1;
            }
            track.extend_from_slice(&[0, 0xb0, 99, 0, 0, 98, 0, 0, 0xff, 0x2f, 0]);
            chunk(&mut file, b"MTrk", &track);
        }
        let parts = parse(&file)?;
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "主旋律");
        assert_eq!(
            parts[0].notes[0],
            Note {
                start: 60,
                end: 90,
                lyric: "愛".into(),
                vowel: Some(0)
            }
        );
        assert_eq!(
            parts[1].notes[1],
            Note {
                start: 90,
                end: 105,
                lyric: "ー".into(),
                vowel: Some(2)
            }
        );
        assert_eq!(vowel("ん", "n a", None), None);
        assert_eq!(vowel("きゃ", "", None), Some(0));
        assert_eq!(words("\"あ,\"\"い\"\"\",\"k' i\",0")?.0, "あ,\"い\"");
        file.pop();
        assert!(parse(&file).is_err());
        Ok(())
    }
}
