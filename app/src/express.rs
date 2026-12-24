//! Kana timing to ordinary, independently editable MMD face keys.
use crate::motion::FaceKey;
use anyhow::{Result, ensure};

const VOWELS: [&str; 5] = ["あ", "い", "う", "え", "お"];
const MAX_FRAME: u32 = 1_000_000;
type Shape = Option<usize>;

fn hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        'ｦ'..='ﾝ' => "をぁぃぅぇぉゃゅょっーあいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわん"
            .chars().nth(c as usize - 'ｦ' as usize).unwrap_or(c),
        _ => c,
    }
}

// Compose e.g. ｷﾞ and き + combining dakuten before assigning one timing
// slot per sound. The original reading remains untouched in the text field.
fn reading_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    let input = text.chars().map(|c| match c {
        '゛' => '\u{3099}',
        '゜' => '\u{309A}',
        _ => c,
    });
    icu_normalizer::ComposingNormalizer::new_nfkc().normalize_iter(input)
}

pub(crate) fn sound_key(text: &str) -> std::borrow::Cow<'_, str> {
    if text == "休" || text.chars().all(char::is_whitespace) {
        return " ".into();
    }
    if text.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー' | '-' | '〜' | '~' | '−')) {
        return text.into();
    }
    reading_chars(text).map(hiragana).collect::<String>().into()
}

// Small vowels and contracted syllables modify the preceding sound. A
// closure or length mark takes one beat, just like a full-sized kana.
pub fn sounds(text: &str) -> Result<Vec<Option<usize>>> {
    Ok(tokens(text.chars(), false)?.into_iter().map(|(_, v)| v).collect())
}
pub fn tokenize(text: &str) -> Result<Vec<(String, Shape)>> {
    tokens(reading_chars(text.trim()), true)
}

/// Map the parsed sounds back to byte positions in the original reading.
/// Keep the parser's grouping (e.g. きゃー) and never search by occurrence.
/// An ambiguous normalization must not point an edit at a different sound.
pub(crate) fn reading_spans(
    text: &str, sounds: &[(String, Shape)],
) -> Option<Vec<std::ops::Range<usize>>> {
    let mut spans = Vec::with_capacity(sounds.len());
    let mut rest = text;
    for (kana, _) in sounds {
        let space = kana.chars().all(char::is_whitespace);
        if !space {
            // Spaces directly after a closure do not add another sound.
            rest = rest.trim_start();
        }
        let start = text.len() - rest.len();
        if space {
            rest = rest.trim_start();
        } else if let Some(tail) = rest.strip_prefix(kana) {
            rest = tail;
        } else {
            // Half-width kana, spacing marks and combining dakuten can
            // consume a different number of bytes from the shaped token.
            let mut expected = kana.chars().peekable();
            while expected.peek().is_some() {
                let mut input = rest.char_indices();
                input.next()?;
                let end = input.find(|(_, ch)| !matches!(ch, '゛' | '゜' | 'ﾞ' | 'ﾟ' | '\u{3099}' | '\u{309a}'))
                    .map_or(rest.len(), |(i, _)| i);
                for ch in reading_chars(&rest[..end]) {
                    if expected.next() != Some(ch) { return None; }
                }
                rest = &rest[end..];
            }
        }
        let end = text.len() - rest.len();
        if start == end { return None; }
        spans.push(start..end);
    }
    rest.trim().is_empty().then_some(spans)
}

#[cfg(test)]
#[test]
fn reading_spans_follow_original_kana_and_spaces() -> Result<()> {
    for (source, expected) in [
        ("きゃーきゃー、きゃー", vec!["きゃー", "きゃー", "、", "きゃー"]),
        ("ｷﾞｬｰあ 　お､  き\u{3099}ゃ", vec!["ｷﾞｬｰ", "あ", " 　", "お", "､", "き\u{3099}ゃ"]),
        ("あん   まっ  て", vec!["あ", "ん", "ま", "っ", "て"]),
    ] {
        let spans = reading_spans(source, &tokenize(source)?).unwrap();
        assert_eq!(spans.into_iter().map(|r| &source[r]).collect::<Vec<_>>(), expected);
    }
    assert!(reading_spans("あいう", &tokenize("あう")?).is_none());
    Ok(())
}

// Lyrics need one sustained opening for a length mark. The simple beat
// generator and VSQ conversion keep the original one-beat-per-kana API.
fn tokens(input: impl Iterator<Item = char>, sustain: bool) -> Result<Vec<(String, Shape)>> {
    let mut kana = Vec::<String>::new();
    let mut beats = Vec::new();
    for original in input {
        let c = hiragana(original);
        let display = if sustain { original } else { c };
        if matches!(c, '\u{3099}' | '\u{309A}' | '゛' | '゜' | 'ﾞ' | 'ﾟ') {
            if let Some(last) = kana.last_mut() {
                last.push(c);
            }
            continue;
        }
        let shape = match c {
            'あ' | 'か' | 'が' | 'さ' | 'ざ' | 'た' | 'だ' | 'な' | 'は' | 'ば' | 'ぱ' | 'ま'
            | 'や' | 'ら' | 'わ' | 'ぁ' | 'ゃ' | 'ゎ' | 'ゕ' => Some(0),
            'い' | 'き' | 'ぎ' | 'し' | 'じ' | 'ち' | 'ぢ' | 'に' | 'ひ' | 'び' | 'ぴ' | 'み'
            | 'り' | 'ゐ' | 'ぃ' => Some(1),
            'う' | 'く' | 'ぐ' | 'す' | 'ず' | 'つ' | 'づ' | 'ぬ' | 'ふ' | 'ぶ' | 'ぷ' | 'む'
            | 'ゆ' | 'る' | 'ゔ' | 'ぅ' | 'ゅ' => Some(2),
            'え' | 'け' | 'げ' | 'せ' | 'ぜ' | 'て' | 'で' | 'ね' | 'へ' | 'べ' | 'ぺ' | 'め'
            | 'れ' | 'ゑ' | 'ぇ' | 'ゖ' => Some(3),
            'お' | 'こ' | 'ご' | 'そ' | 'ぞ' | 'と' | 'ど' | 'の' | 'ほ' | 'ぼ' | 'ぽ' | 'も'
            | 'よ' | 'ろ' | 'を' | 'ぉ' | 'ょ' => Some(4),
            'ん' | 'っ' | '。' | '、' | '？' | '！' | '.' | ',' | '?' | '!' | '・' | '…' | '/'
            | '／' | '|' | ':' | ';' | '：' | '；' => None,
            'ー' | '〜' | '～' | '-' | '−' | '~' => {
                let vowel = beats.last().copied().flatten();
                if sustain {
                    ensure!(vowel.is_some(), "長音は母音の後に入力してください");
                    if let Some(token) = kana.last_mut() {
                        token.push(display);
                    }
                    continue;
                }
                vowel
            }
            c if c.is_whitespace() => {
                if c == '\r' || beats.last().is_none_or(Option::is_none) {
                    continue;
                }
                None
            }
            _ => anyhow::bail!("「{c}」の読みをひらがな、またはカタカナで入力してください"),
        };
        if matches!(
            c,
            'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
        ) {
            if let Some(previous @ Some(_)) = beats.last_mut() {
                *previous = shape;
                if let Some(last) = kana.last_mut() {
                    last.push(display);
                }
                continue;
            }
        }
        beats.push(shape);
        kana.push(display.to_string());
        ensure!(
            beats.len() <= 100_000,
            "読みが長すぎます。区間を分けてください"
        );
    }
    // A draft can start with just a closure, e.g. ん. Its mouth shape can
    // be assigned before placement. The simple generator still needs a vowel.
    if sustain {
        ensure!(!beats.is_empty(), "読みを入力してください");
    } else {
        ensure!(beats.iter().any(Option::is_some), "母音を含む読みを入力してください");
    }
    Ok(kana.into_iter().zip(beats).collect())
}

fn add(keys: &mut Vec<FaceKey>, frame: u32, value: f32) {
    if let Some(last) = keys.last_mut() {
        if last.frame == frame {
            last.value = value;
            return;
        }
    }
    // Drop interior plateaus but retain both endpoints of each hold.
    let n = keys.len();
    if n >= 2 && keys[n - 2].value == value && keys[n - 1].value == value {
        keys[n - 1].frame = frame;
    } else {
        keys.push(FaceKey { frame, value });
    }
}

pub fn lyrics(
    text: &str,
    start: u32,
    end: u32,
    amplitude: f32,
) -> Result<Vec<(String, Vec<FaceKey>)>> {
    ensure!(
        end > start && end <= MAX_FRAME,
        "開始・終了フレームを確認してください"
    );
    ensure!(amplitude.is_finite(), "口の開きが不正です");
    let amplitude = amplitude.clamp(0., 1.);
    let beats = sounds(text.trim())?;
    let count = beats.len() as u32;
    let span = end - start;
    ensure!(
        span > count,
        "この読みには開始から終了まで最低 {} F 必要です",
        count + 1
    );
    // Reserve the start and end for a closed mouth. Integer division uses
    // the original span for every sound to avoid accumulating rounding drift.
    let mut result = Vec::with_capacity(VOWELS.len());
    for (lane, name) in VOWELS.iter().enumerate() {
        let mut keys = vec![FaceKey {
            frame: start,
            value: 0.,
        }];
        let mut previous = start;
        for (i, shape) in beats.iter().enumerate() {
            let i = i as u32;
            let offset = ((2 * i as u64 + 1) * span as u64 + count as u64) / (2 * count as u64);
            let frame = (start + offset as u32).clamp(previous + 1, end - (count - i));
            let value = if *shape == Some(lane) { amplitude } else { 0. };
            add(&mut keys, frame, value);
            previous = frame;
        }
        add(&mut keys, end, 0.);
        result.push(((*name).to_owned(), keys));
    }
    Ok(result)
}

/// Keep the frame range in the button hint in sync with the inserted keys,
/// including at frame zero and the end of the timeline.
pub(crate) fn single_blink(center: u32) -> Vec<FaceKey> {
    blink(center, 7, 1.)
}

pub fn blink(center: u32, duration: u32, weight: f32) -> Vec<FaceKey> {
    let center = center.min(MAX_FRAME);
    let duration = duration.clamp(2, MAX_FRAME);
    let start = center
        .saturating_sub(duration / 2)
        .min(MAX_FRAME - duration);
    let end = start + duration;
    let peak = if weight.is_finite() {
        weight.clamp(0., 1.)
    } else {
        1.
    };
    let mut keys = Vec::with_capacity(4);
    if start < center {
        add(&mut keys, start, 0.);
    }
    add(&mut keys, center, peak);
    if duration >= 6 && center + 1 < end {
        add(&mut keys, center + 1, peak);
    }
    if end > center {
        add(&mut keys, end, 0.);
    }
    keys
}
