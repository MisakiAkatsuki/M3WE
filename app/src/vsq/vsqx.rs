//! Read singing tracks only. WAV tracks, control lanes and plug-in data do
//! not supply syllables and must not change the timing of the singing parts.
use super::Part;
use super::singing::{Score, Track};
use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node, ParsingOptions};

fn elements<'a, 'd>(n: Node<'a, 'd>, name: &'static str) -> impl Iterator<Item = Node<'a, 'd>> {
    n.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}
fn field<'a>(node: Node<'a, '_>, name: &'static str) -> Option<&'a str> {
    elements(node, name).next()?.text().map(str::trim)
}
fn number(node: Node<'_, '_>, name: &'static str) -> Result<u32> {
    let value = field(node, name).with_context(|| format!("VSQX に {name} がありません"))?;
    super::value(value)
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Part>> {
    let xml = std::str::from_utf8(bytes).context("VSQX を UTF-8 で読み取れません")?;
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 1_500_000,
            ..Default::default()
        },
    )
    .context("VSQX の XML を読み取れません")?;
    let root = doc.root_element();
    let (pos, bpm, track_name, part_tag, duration, lyric, phoneme) = match root.tag_name().name() {
        "vsq3" => (
            "posTick",
            "bpm",
            "trackName",
            "musicalPart",
            "durTick",
            "lyric",
            "phnms",
        ),
        "vsq4" => ("t", "v", "name", "vsPart", "dur", "y", "p"),
        _ => bail!("VOCALOID3 または 4 の VSQX を選んでください"),
    };
    let master = elements(root, "masterTrack")
        .next()
        .context("VSQX にマスタートラックがありません")?;
    let tempos = elements(master, "tempo")
        .map(|t| Ok((number(t, pos)?, number(t, bpm)?)))
        .collect::<Result<Vec<_>>>()?;
    let mut score = Score::new(number(master, "resolution")?, tempos)?;
    for (i, voice) in elements(root, "vsTrack").enumerate() {
        let mut track = Track::default();
        // The part's position already includes the pre-measure. The editor
        // can either retain it or align the first note to the playhead.
        for part in elements(voice, part_tag) {
            let offset = number(part, pos)?;
            for note in elements(part, "note") {
                score.note(
                    &mut track,
                    offset,
                    number(note, pos)?,
                    number(note, duration)?,
                    field(note, lyric).unwrap_or(""),
                    field(note, phoneme).unwrap_or(""),
                )?;
            }
        }
        score.track(i, field(voice, track_name).unwrap_or(""), track)?;
    }
    score.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vsqx3_namespace_cdata_and_tempo_inside_note() -> Result<()> {
        let xml = r#"<vsq3 xmlns="http://www.yamaha.co.jp/vocaloid/schema/vsq3/">
          <masterTrack><resolution>480</resolution><preMeasure>1</preMeasure>
          <tempo><posTick>0</posTick><bpm>12000</bpm></tempo>
          <tempo><posTick>2400</posTick><bpm>6000</bpm></tempo></masterTrack>
          <vsTrack><trackName><![CDATA[主声]]></trackName><musicalPart>
          <posTick>1920</posTick><note><posTick>240</posTick><durTick>480</durTick>
          <lyric><![CDATA[日]]></lyric><phnms lock="1"><![CDATA[h i]]></phnms></note>
          </musicalPart></vsTrack></vsq3>"#;
        let tracks = parse(xml.as_bytes())?;
        let n = &tracks[0].notes[0];
        assert_eq!(tracks[0].name, "主声");
        assert_eq!(
            (n.start, n.end, n.lyric.as_str(), n.vowel),
            (68, 90, "日", Some(1))
        );
        Ok(())
    }
    #[test]
    fn vsqx4_separate_tracks_ordered_parts_and_rests() -> Result<()> {
        let xml = r#"<vsq4><masterTrack><resolution>960</resolution></masterTrack>
          <vsTrack><name>A &amp; B</name>
          <vsPart><t>1920</t><note><t>0</t><dur>960</dur><y>ー</y></note></vsPart>
          <vsPart><t>0</t><note><t>0</t><dur>960</dur><y>う</y><p>M</p></note></vsPart></vsTrack>
          <vsTrack/><vsTrack><vsPart><t>0</t><note><t>0</t><dur>1</dur><y>ん</y></note></vsPart></vsTrack>
          </vsq4>"#;
        let tracks = parse(xml.as_bytes())?;
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].name, "A & B");
        let times = tracks[0]
            .notes
            .iter()
            .map(|n| (n.start, n.end, n.vowel))
            .collect::<Vec<_>>();
        assert_eq!(times, [(0, 15, Some(2)), (30, 45, Some(2))]);
        assert_eq!(tracks[1].notes[0].vowel, None);
        assert_eq!(tracks[1].notes[0].end, 1);
        Ok(())
    }
    #[test]
    fn vsqx_rejects_unsafe_and_invalid_input() {
        for xml in [
            "<!DOCTYPE vsq3 [<!ENTITY a 'test'>]><vsq3><masterTrack><resolution>480</resolution></masterTrack><vsTrack><musicalPart><posTick>0</posTick><note><posTick>0</posTick><durTick>2</durTick><lyric>&a;</lyric></note></musicalPart></vsTrack></vsq3>",
            "<vsq4><masterTrack><resolution>0</resolution></masterTrack></vsq4>",
            "<vsq4><masterTrack><resolution>480</resolution></masterTrack><vsTrack><vsPart><t>2147483647</t><note><t>2</t><dur>1</dur></note></vsPart></vsTrack></vsq4>",
        ] {
            assert!(parse(xml.as_bytes()).is_err());
        }
    }
}
