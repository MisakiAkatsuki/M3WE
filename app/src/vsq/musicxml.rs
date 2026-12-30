//! Lyric-bearing MusicXML parts. Read a compressed score in memory only.
//! Follow the written measures, without expanding performance repeats.
use super::singing::{Score, Track, bpm, roman_vowel};
use super::{MAX_FILE, MAX_NOTES, MAX_TEXT, Part};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use zip::ZipArchive;

const BAD: &str = "MusicXML を読み取れません";
const EMPTY: &str = "MusicXML に歌詞のある音符がありません";
const QUARTER: u32 = 705_600_000;

fn xml(data: &[u8]) -> Result<Document<'_>> {
    let text = std::str::from_utf8(data).context(BAD)?;
    // Exporters normally include a PUBLIC identifier. Never resolve it,
    // allow custom entities, or open files referenced by the document.
    if let Some((_, rest)) = text.split_once("<!DOCTYPE") {
        let (decl, _) = rest.split_once('>').context(BAD)?;
        ensure!(
            !decl.contains(['[', '<']) && !text.contains("<!ENTITY"),
            BAD
        );
    }
    Document::parse_with_options(
        text,
        ParsingOptions {
            allow_dtd: true,
            nodes_limit: 1_500_000,
            entity_resolver: None,
            ..Default::default()
        },
    )
    .context(BAD)
}

fn member(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        !name.contains(['\\', ':', '\0']) && name.split('/').all(|s| !matches!(s, "" | "." | "..")),
        BAD
    );
    let file = zip.by_name(name).context(BAD)?;
    ensure!(
        file.is_file() && !file.encrypted() && file.size() <= limit as u64,
        BAD
    );
    let size = file.size();
    let mut buf = Vec::new();
    file.take(size + 1).read_to_end(&mut buf).context(BAD)?;
    ensure!(buf.len() as u64 == size, BAD);
    Ok(buf)
}
pub(super) fn compressed(data: &[u8]) -> Result<Vec<Part>> {
    let mut archive = ZipArchive::new(Cursor::new(data)).context(BAD)?;
    ensure!(archive.len() <= 4096, BAD);
    let manifest = member(&mut archive, "META-INF/container.xml", 256 * 1024)?;
    let doc = xml(&manifest)?;
    let path = doc
        .root_element()
        .descendants()
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .context(BAD)?;
    parse(&member(&mut archive, path, MAX_FILE)?)
}

fn child<'a, 'd>(node: Node<'a, 'd>, tag: &str) -> Option<Node<'a, 'd>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
}
fn field<'a, 'd>(node: Node<'a, 'd>, tag: &str) -> Option<&'a str> {
    child(node, tag)?.text().map(str::trim)
}
fn number(value: &str) -> Result<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .context(BAD)
}
fn tempo(direction: Node<'_, '_>) -> Result<Option<u64>> {
    if let Some(t) = direction.descendants().find_map(|n| {
        (n.tag_name().name() == "sound")
            .then(|| n.attribute("tempo"))
            .flatten()
    }) {
        let rate = number(t)?;
        if rate > 0. {
            return Ok(Some(bpm(rate)?));
        }
    }
    let Some(m) = direction
        .descendants()
        .find(|n| n.tag_name().name() == "metronome")
    else {
        return Ok(None);
    };
    let Some(rate) = field(m, "per-minute").and_then(|s| s.parse::<f64>().ok()) else {
        return Ok(None);
    };
    let mut multiplier = match field(m, "beat-unit") {
        Some("whole") => 4.,
        Some("half") => 2.,
        Some("quarter") => 1.,
        Some("eighth") => 0.5,
        Some("16th") => 0.25,
        Some("32nd") => 0.125,
        _ => return Ok(None),
    };
    let mut increment = multiplier;
    for _ in m
        .children()
        .filter(|n| n.tag_name().name() == "beat-unit-dot")
    {
        increment *= 0.5;
        multiplier += increment;
    }
    Ok(Some(bpm(rate * multiplier)?))
}

#[derive(Default)]
struct Voice {
    syllables: Vec<(u64, u64, String)>,
    extend: bool,
}
struct Staff {
    name: String,
    divisions: f64,
    voices: BTreeMap<(String, String), Voice>,
}
impl Staff {
    fn ticks(&self, text: &str) -> Result<i64> {
        let ticks = (number(text)? * f64::from(QUARTER) / self.divisions).round();
        ensure!(ticks.abs() <= (1u64 << 53) as f64, BAD);
        Ok(ticks as i64)
    }
    fn measure(&mut self, bar: Node<'_, '_>, start: u64, clock: &mut Clock) -> Result<u64> {
        let (mut cursor, mut last, mut furthest) = (start, start, start);
        for e in bar.children().filter(Node::is_element) {
            match e.tag_name().name() {
                "attributes" => {
                    if let Some(value) = field(e, "divisions") {
                        self.divisions = number(value)?;
                        ensure!(self.divisions > 0., BAD);
                    }
                }
                "direction" | "sound" => {
                    if let Some(rate) = tempo(e)? {
                        let shift = field(e, "offset")
                            .map(|s| self.ticks(s))
                            .transpose()?
                            .unwrap_or(0);
                        let at = cursor.checked_add_signed(shift).context(BAD)?;
                        ensure!(clock.times.len() < 100_000, BAD);
                        clock.times.push((at, rate));
                    }
                }
                "note" | "backup" | "forward" => {
                    if child(e, "grace").is_some() {
                        continue;
                    }
                    let length = self.ticks(field(e, "duration").context(BAD)?)?;
                    ensure!(length > 0, BAD);
                    if e.tag_name().name() == "backup" {
                        cursor = cursor
                            .checked_sub(length as u64)
                            .filter(|at| *at >= start)
                            .context(BAD)?;
                        continue;
                    }
                    let chord = child(e, "chord").is_some();
                    let at = if chord { last } else { cursor };
                    let end = at.checked_add(length as u64).context(BAD)?;
                    if !chord {
                        last = at;
                        cursor = end;
                    }
                    furthest = furthest.max(end);
                    if e.tag_name().name() == "note" && child(e, "rest").is_none() {
                        self.lyrics(e, at, end, clock)?;
                    }
                }
                _ => {}
            }
        }
        Ok(furthest)
    }

    fn lyrics(&mut self, node: Node<'_, '_>, at: u64, end: u64, clock: &mut Clock) -> Result<()> {
        let voice = field(node, "voice").unwrap_or("1");
        ensure!(voice.len() <= 128, BAD);
        let tie = node.descendants().any(|n| {
            matches!(n.tag_name().name(), "tie" | "tied") && n.attribute("type") == Some("stop")
        });
        // A tied pitch or an extended lyric must not create a second mouth attack.
        let mut marked = Vec::new();
        for lyric in node.children().filter(|n| n.tag_name().name() == "lyric") {
            let verse = lyric.attribute("number").unwrap_or("1");
            ensure!(verse.len() <= 128, BAD);
            let text = lyric
                .children()
                .filter(|n| n.tag_name().name() == "text")
                .filter_map(|n| n.text())
                .collect::<String>();
            let text = text.trim();
            let ext = child(lyric, "extend");
            if text.is_empty() && ext.is_none() {
                continue;
            }
            let key = (voice.to_owned(), verse.to_owned());
            let line = self.voices.entry(key).or_default();
            if !text.is_empty() {
                ensure!(text.len() <= 2048, BAD);
                clock.notes += 1;
                clock.bytes += text.len();
                ensure!(clock.notes <= MAX_NOTES && clock.bytes <= MAX_TEXT, BAD);
                if let Some(prev) = line.syllables.last_mut()
                    && prev.1 == at
                    && (tie || text == "ー" || text == "-")
                {
                    prev.1 = end;
                } else {
                    line.syllables.push((at, end, text.to_owned()));
                }
            } else if let Some(prev) = line.syllables.last_mut()
                && prev.1 == at
            {
                prev.1 = end;
            }
            line.extend = ext.is_some_and(|n| n.attribute("type") != Some("stop"));
            marked.push(verse);
            ensure!(marked.len() <= 256, BAD);
        }
        ensure!(self.voices.len() <= 256, BAD);
        for ((v, verse), line) in &mut self.voices {
            if v == voice
                && !marked.contains(&verse.as_str())
                && (tie || line.extend)
                && let Some(prev) = line.syllables.last_mut()
                && prev.1 == at
            {
                prev.1 = end;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Clock {
    notes: usize,
    bytes: usize,
    times: Vec<(u64, u64)>,
}

pub(super) fn parse(data: &[u8]) -> Result<Vec<Part>> {
    let doc = xml(data)?;
    let root = doc.root_element();
    let mut index = HashMap::new();
    let mut parts = Vec::new();
    for p in child(root, "part-list")
        .context(BAD)?
        .children()
        .filter(|n| n.tag_name().name() == "score-part")
    {
        let id = p.attribute("id").context(BAD)?;
        ensure!(
            parts.len() < 256 && index.insert(id, parts.len()).is_none(),
            BAD
        );
        let name = field(p, "part-name")
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        ensure!(name.len() <= 2048, BAD);
        parts.push(Staff {
            name: name.into(),
            divisions: 1.,
            voices: BTreeMap::new(),
        });
    }
    let part_index = |n: Node<'_, '_>| {
        index
            .get(n.attribute("id").context(BAD)?)
            .copied()
            .context(BAD)
    };
    let mut clock = Clock::default();
    let mut start = 0;
    match root.tag_name().name() {
        "score-partwise" => {
            let mut rows = Vec::new();
            for p in root.children().filter(|n| n.tag_name().name() == "part") {
                let i = part_index(p)?;
                ensure!(!rows.iter().any(|(k, _)| *k == i), BAD);
                rows.push((i, p.children().filter(|n| n.tag_name().name() == "measure")));
            }
            // Advance at the end of the longest voice, including pickup bars.
            loop {
                let mut next = None;
                for (i, bars) in &mut rows {
                    if let Some(bar) = bars.next() {
                        let end = parts[*i].measure(bar, start, &mut clock)?;
                        next = Some(end.max(next.unwrap_or(start)));
                    }
                }
                let Some(end) = next else { break };
                start = end;
            }
        }
        "score-timewise" => {
            for bar in root.children().filter(|n| n.tag_name().name() == "measure") {
                let mut next = start;
                for p in bar.children().filter(|n| n.tag_name().name() == "part") {
                    next = next.max(parts[part_index(p)?].measure(p, start, &mut clock)?);
                }
                start = next;
            }
        }
        _ => anyhow::bail!(BAD),
    }
    ensure!(clock.notes > 0, EMPTY);
    let mut score = Score::precise(QUARTER, clock.times)?;
    for (i, staff) in parts.into_iter().enumerate() {
        let multiple = staff.voices.len() > 1;
        for ((voice, verse), lane) in staff.voices {
            let mut track = Track::default();
            for (at, end, text) in lane.syllables {
                score.span(&mut track, at, end, &text, roman_vowel(&text))?;
            }
            let name = if multiple {
                format!("{} · {voice}/{verse}", staff.name)
            } else {
                staff.name.clone()
            };
            score.track(i, &name, track)?;
        }
    }
    score.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};
    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE score-partwise PUBLIC "-//Recordare//DTD MusicXML 4.0 Partwise//EN" "http://www.musicxml.org/dtds/partwise.dtd">
<score-partwise version="4.0">
<part-list><score-part id="P1"><part-name>Timing</part-name></score-part></part-list>
<part id="P1">
<measure number="1">
<attributes><divisions>4</divisions><time><beats>2</beats><beat-type>4</beat-type></time></attributes>
<direction><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>120</per-minute></metronome></direction-type><sound tempo="120"/></direction>
<note><rest/><duration>4</duration></note>
<note><pitch><step>C</step><octave>4</octave></pitch><duration>4</duration><lyric><text>あ</text></lyric></note>
</measure>
<measure number="2">
<direction><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>60</per-minute></metronome></direction-type></direction>
<note><rest/><duration>2</duration></note>
<note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><tie type="start"/><lyric><text>い</text></lyric></note>
<note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration><tie type="stop"/></note>
<note><rest/><duration>2</duration></note>
</measure>
</part>
</score-partwise>"#;
    const CONTAINER: &str = r#"<?xml version="1.0" encoding="UTF-8"?><container><rootfiles><rootfile full-path="score/Timing.musicxml" media-type="application/vnd.recordare.musicxml+xml"/></rootfiles></container>"#;

    #[test]
    fn musicxml_uncompressed_and_mxl_keep_ties_rests_and_metronome() -> Result<()> {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        archive.start_file("META-INF/container.xml", SimpleFileOptions::default())?;
        archive.write_all(CONTAINER.as_bytes())?;
        archive.start_file("score/Timing.musicxml", SimpleFileOptions::default())?;
        archive.write_all(XML.as_bytes())?;
        let zipped = archive.finish()?.into_inner();
        assert_eq!(parse(XML.as_bytes())?, compressed(&zipped)?);
        for ext in ["xml", "musicxml"] {
            super::super::tests::roundtrip_timing(ext, XML.as_bytes(), 0)?;
        }
        super::super::tests::roundtrip_timing("mxl", &zipped, 0)?;
        Ok(())
    }

    #[test]
    fn musicxml_separates_voices_and_rejects_invalid_containers() -> Result<()> {
        let xml = r#"<score-timewise><part-list><score-part id="x"><part-name>Voice</part-name></score-part></part-list>
        <measure><part id="x"><attributes><divisions>2</divisions></attributes>
        <note><duration>2</duration><lyric><text>う</text></lyric></note><backup><duration>2</duration></backup>
        <forward><duration>1</duration></forward><note><duration>1</duration><voice>2</voice><lyric><text>え</text></lyric></note>
        </part></measure></score-timewise>"#;
        let voices = parse(xml.as_bytes())?;
        assert_eq!(voices.len(), 2);
        assert_eq!((voices[0].notes[0].start, voices[1].notes[0].start), (0, 8));
        assert!(parse(xml.replace("<divisions>2", "<divisions>0").as_bytes()).is_err());
        assert!(parse(b"<!DOCTYPE x [<!ENTITY t 'bad'>]><x/>").is_err());
        assert!(compressed(b"not a zip file").is_err());
        Ok(())
    }
}
