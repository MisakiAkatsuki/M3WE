//! Finish the audio timeline in the private MP4 created by Media Foundation.
//! The Windows file sink does not emit edit lists. Only rewrite the trailing
//! index of our own output. Input tracks are inspected read-only.
use anyhow::{Context, Result, bail, ensure};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub(super) const LEAD: u32 = 1024;
const INDEX_LIMIT: u64 = 128 * 1024 * 1024;
const INVALID: &str = "MP4の音声トラックを確認できません";

fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(bytes.get(at..at+4).context(INVALID)?.try_into()?))
}

/// All nested boxes are the small, 32-bit boxes written by the Windows sink.
fn children(bytes: &[u8], parent: usize) -> Result<Vec<usize>> {
    let end = parent + u32_at(bytes, parent)? as usize;
    ensure!(end <= bytes.len() && end >= parent + 8, INVALID);
    let mut at = parent + 8;
    let mut result = Vec::new();
    while at < end {
        let n = u32_at(bytes, at)? as usize;
        ensure!(n >= 8 && at + n <= end, INVALID);
        ensure!(result.len()<4096, INVALID);
        result.push(at);
        at += n;
    }
    Ok(result)
}

fn kind(bytes: &[u8], at: usize) -> &[u8] { &bytes[at+4..at+8] }

fn find(bytes: &[u8], parent: usize, name: &[u8; 4]) -> Result<usize> {
    children(bytes, parent)?.into_iter().find(|at| kind(bytes, *at) == name).context(INVALID)
}

fn wide(bytes: &[u8], at: usize) -> Result<bool> {
    match bytes.get(at+8) {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => bail!(INVALID),
    }
}

fn timescale(bytes: &[u8], at: usize) -> Result<u32> {
    let scale = u32_at(bytes, at + if wide(bytes, at)? {28} else {20})?;
    ensure!(scale > 0, INVALID);
    Ok(scale)
}

fn set_duration(bytes: &mut [u8], at: usize, ticks: u64) -> Result<()> {
    let is_wide = wide(bytes, at)?;
    let start = at + if is_wide {32} else {24} + if kind(bytes, at) == b"tkhd" {4} else {0};
    if is_wide {
        bytes.get_mut(start..start+8).context(INVALID)?.copy_from_slice(&ticks.to_be_bytes());
    } else {
        bytes.get_mut(start..start+4).context(INVALID)?.copy_from_slice(&u32::try_from(ticks)?.to_be_bytes());
    }
    Ok(())
}

fn insert(bytes: &mut Vec<u8>, parents: &[usize], pos: usize, data: &[u8]) -> Result<()> {
    for &at in parents {
        let size = u32_at(bytes, at)?.checked_add(data.len() as u32).context(INVALID)?;
        bytes[at..at+4].copy_from_slice(&size.to_be_bytes());
    }
    ensure!(pos <= bytes.len(), INVALID);
    bytes.splice(pos..pos, data.iter().copied());
    Ok(())
}

fn adjust(b: &mut Vec<u8>, rate: u32, samples: u64) -> Result<()> {
    let movie = find(b, 0, b"mvhd")?;
    let scale = u64::from(timescale(b, movie)?);
    let duration = (samples * scale + u64::from(rate)/2) / u64::from(rate);
    let mut audio = None;
    let mut has_video = false;
    for track in children(b, 0)? {
        if kind(b, track) != b"trak" { continue; }
        let media = find(b, track, b"mdia")?;
        let header = find(b, track, b"tkhd")?;
        let handler = find(b, media, b"hdlr")?;
        match b.get(handler+16..handler+20).context(INVALID)? {
            b"soun" => audio = Some((track, media, header)),
            b"vide" => has_video = true,
            _ => bail!(INVALID),
        }
        set_duration(b, header, duration)?;
    }
    ensure!(has_video, INVALID);
    let (track, media, header) = audio.context(INVALID)?;
    let desc = find(b, media, b"mdhd")?;
    ensure!(timescale(b, desc)? == rate, INVALID);
    let info = find(b, media, b"minf")?;
    let table = find(b, info, b"stbl")?;
    let sizes = find(b, table, b"stsz")?;
    let packets = u32_at(b, sizes+16)?;
    let encoded = u64::from(packets)*1024;
    ensure!(encoded >= samples + u64::from(LEAD), "AACの音声が指定範囲の末尾までありません");
    ensure!(children(b, track)?.iter().all(|&p| kind(b,p) != b"edts"), INVALID);
    ensure!(children(b, table)?.iter().all(|&p| !matches!(kind(b,p), b"sbgp" | b"sgpd")), INVALID);
    set_duration(b, movie, duration)?;
    set_duration(b, desc, encoded)?;

    // One roll-recovery group. Decode the preceding packet before the first
    // audible packet. Packet counts refer to AAC access units, not PCM frames.
    let mut groups = Vec::new();
    groups.extend(b"\0\0\0\x1asgpd\x01\0\0\0roll\0\0\0\x02\0\0\0\x01\xff\xff");
    groups.extend(b"\0\0\0\x1csbgp\0\0\0\0roll\0\0\0\x01");
    groups.extend(packets.to_be_bytes());
    groups.extend(1u32.to_be_bytes());
    let table_end = table + u32_at(b,table)? as usize;
    insert(b, &[0, track, media, info, table], table_end, &groups)?;

    // Duration is in movie ticks. The start is measured in audio samples.
    // Insert last because everything after tkhd moves with the new edit.
    let mut edit = Vec::new();
    if let Ok(short) = u32::try_from(duration) {
        edit.extend(b"\0\0\0\x24edts\0\0\0\x1celst\0\0\0\0\0\0\0\x01");
        edit.extend(short.to_be_bytes());
        edit.extend(LEAD.to_be_bytes());
    } else {
        edit.extend(b"\0\0\0\x2cedts\0\0\0\x24elst\x01\0\0\0\0\0\0\x01");
        edit.extend(duration.to_be_bytes());
        edit.extend(i64::from(LEAD).to_be_bytes());
    }
    edit.extend(0x10000u32.to_be_bytes());
    let pos = header + u32_at(b,header)? as usize;
    insert(b, &[0, track], pos, &edit)
}

fn index(file: &mut std::fs::File, output: bool) -> Result<(u64, Vec<u8>)> {
    let length = file.metadata()?.len();
    let mut pos = 0u64;
    for _ in 0..4096 {
        if pos >= length { break; }
        let mut head = [0;8];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut head)?;
        let mut size = u64::from(u32_at(&head,0)?);
        let large = size == 1;
        if large {
            let mut buf = [0;8];
            file.read_exact(&mut buf)?;
            size = u64::from_be_bytes(buf);
        }
        ensure!(size >= 8 && size <= length - pos, INVALID);
        if &head[4..] == b"moov" {
            ensure!(!large && size <= INDEX_LIMIT && (!output || size == length - pos), INVALID);
            let mut data = vec![0; size as usize];
            data[..8].copy_from_slice(&head);
            file.read_exact(&mut data[8..])?;
            return Ok((pos, data));
        }
        pos += size;
    }
    bail!(INVALID)
}

pub(super) fn finish(path: &Path, rate: u32, samples: u64) -> Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let (pos, mut data) = index(&mut file, true)?;
    adjust(&mut data, rate, samples)?;
    file.seek(SeekFrom::Start(pos))?;
    file.write_all(&data)?;
    Ok(())
}

fn field(b: &[u8], at: usize, wide: bool) -> Result<u64> {
    Ok(if wide { u64::from_be_bytes(b.get(at..at+8).context(INVALID)?.try_into()?) }
       else { u32_at(b,at)? as u64 })
}

/// Duration (movie timescale) and media start (track timescale). A gap,
/// multiple edits or a rate change must be left to the platform decoder.
fn single_edit(b: &[u8], track: usize) -> Result<(u64,u64)> {
    let list = find(b, find(b,track,b"edts")?, b"elst")?;
    let long = wide(b, list)?;
    let size = if long {8} else {4};
    ensure!(u32_at(b,list)? as usize >= 20+size*2 && u32_at(b,list+12)? == 1, INVALID);
    ensure!(u32_at(b,list+16+size*2)? == 0x10000, INVALID);
    let duration = field(b,list+16,long)?;
    let start = field(b,list+16+size,long)?;
    ensure!(duration > 0 && start <= if long {i64::MAX as u64} else {i32::MAX as u64}, INVALID);
    Ok((duration,start))
}

pub(super) fn video_edit(path: &Path) -> Result<(u64,u32)> {
    let (_, b) = index(&mut std::fs::File::open(path)?, false)?;
    for track in children(&b, 0)? {
        if kind(&b,track) != b"trak" {continue;}
        let media = find(&b,track,b"mdia")?;
        let handler = find(&b,media,b"hdlr")?;
        if b.get(handler+16..handler+20) != Some(b"vide") {continue;}
        let (_,start) = single_edit(&b,track)?;
        return Ok((start,timescale(&b,find(&b,media,b"mdhd")?)?));
    }
    bail!(INVALID)
}

/// The source reader can deliver complete AAC units including preroll and
/// padding. Respect one unscaled positive edit only when the exact decoded
/// sample count still equals the untrimmed track duration. Leave multi-edit
/// arrangements and streams already trimmed by the OS entirely to the reader.
pub(super) fn play_range(path: &Path, rate: u32, decoded: usize) -> Result<std::ops::Range<usize>> {
    let (_, b) = index(&mut std::fs::File::open(path)?, false)?;
    let scale = timescale(&b, find(&b,0,b"mvhd")?)? as u128;
    for track in children(&b, 0)? {
        if kind(&b, track) != b"trak" { continue; }
        let media = find(&b, track, b"mdia")?;
        let handler = find(&b, media, b"hdlr")?;
        if b.get(handler+16..handler+20) != Some(b"soun") { continue; }
        let desc = find(&b, media, b"mdhd")?;
        let long = wide(&b, desc)?;
        ensure!(timescale(&b,desc)? == rate, INVALID);
        ensure!(field(&b,desc + if long {32} else {24},long)? == decoded as u64, INVALID);
        let (duration,start) = single_edit(&b,track)?;
        let duration = u128::from(duration);
        let start = usize::try_from(start)?;
        let count = usize::try_from((duration * u128::from(rate) + scale/2) / scale)?;
        ensure!(start < decoded && count > 0 && count <= decoded-start, INVALID);
        return Ok(start..start+count);
    }
    bail!(INVALID)
}
