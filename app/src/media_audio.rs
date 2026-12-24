//! Audio time is computed in sample indices from the original 30 Hz source,
//! independently of the video frame rate. Split AVI files share that clock.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[cfg_attr(windows, path = "audio_reader.rs")]
#[cfg_attr(target_os = "macos", path = "macos/audio_reader.rs")]
mod compressed;
const MAX_SAMPLES: usize = 128 * 1024 * 1024;

pub(crate) fn audio_extension(ext: &str) -> bool {
    matches!(ext, "wav" | "mp3" | "m4a" | "aac" | "flac" | "wma" | "ogg" | "opus")
}

fn wav(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

pub(super) fn packet_size(path: &Path, fps: u32) -> Result<u32> {
    if wav(path) { return Ok(Wave::open(path)?.avi_packet(fps)); }
    let src = compressed::Reader::open(path)?;
    Ok(src.rate.div_ceil(fps.max(1)) * src.channels * 2)
}

pub(super) fn write_wav(path: &Path, output: &mut File) -> Result<()> {
    if wav(path) {
        std::io::copy(&mut File::open(path)?, output)?;
        Ok(())
    } else {
        compressed::Reader::open(path)?.write_wav(output)
    }
}

enum Input { Stream(File), Pcm(Vec<u8>), Sequence(Box<Mix>) }

const MIX_RATE:u32=48_000;
const SAMPLES_PER_FRAME:i64=(MIX_RATE/30) as i64;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct AudioEdit{
    path:std::path::PathBuf,
    start:i64,
    stop:i64,
    // A held video frame must not play samples past the source scene.
    source_stop:i64,
    source:i64,
    fade_in:i64,
    fade_out:i64,
}
impl AudioEdit{
    pub(crate) fn list(reel:&crate::assembly::Reel)->Vec<Self>{
        reel.spans.iter().enumerate().filter_map(|(i,s)|{
            let j=&reel.sources.get(&s.cut.scene)?.job;
            Some(Self{path:j.audio.clone()?,start:i64::from(s.start)*SAMPLES_PER_FRAME,
                stop:i64::from(s.start+s.len)*SAMPLES_PER_FRAME,
                source_stop:i64::from(s.start+s.source_len)*SAMPLES_PER_FRAME,
                source:(i64::from(s.offset)-i64::from(j.offset))*SAMPLES_PER_FRAME,
                fade_in:i64::from(s.blend)*SAMPLES_PER_FRAME,
                fade_out:i64::from(reel.spans.get(i+1).map_or(0,|v|v.blend))*SAMPLES_PER_FRAME})
        }).collect()
    }
}

// Movie export streams exactly the same edit list used by the waveform and
// playback. Keep the decoders on both sides of a crossfade and discard others.
pub(super) struct Mix{
    edits:Vec<AudioEdit>,
    active:Vec<(std::path::PathBuf,Wave)>,
}
impl Mix{
    pub(super) fn for_link(job: &super::Job, end: u32) -> Self {
        let edits = if let Some(path) = &job.audio {
            vec![AudioEdit {
                path: path.clone(), start: 0, stop: (i64::from(end) + 1) * SAMPLES_PER_FRAME,
                source_stop: (i64::from(end) + 1) * SAMPLES_PER_FRAME,
                source: -i64::from(job.offset) * SAMPLES_PER_FRAME, fade_in: 0, fade_out: 0,
            }]
        } else {
            job.reel.as_ref().map_or_else(Vec::new, |r| AudioEdit::list(r))
        };
        Self { edits, active: Vec::new() }
    }
    pub(super) fn read(&mut self,base:i64,n:usize)->Result<Vec<[f32;2]>>{
        let mut result=vec![[0.;2];n];
        let stop=base+n as i64;
        let index=self.edits.partition_point(|s|s.stop<=base);
        for edit in self.edits[index..].iter().take_while(|s|s.start<stop){
            let from=base.max(edit.start);
            let until=stop.min(edit.source_stop);
            if until<=from{continue}
            let work=if let Some(i)=self.active.iter().position(|(p,_)|p==&edit.path){
                self.active.remove(i)
            }else{
                if self.active.len()==2{self.active.remove(0);}
                (edit.path.clone(),Wave::open(&edit.path)?)
            };
            self.active.push(work);
            let track=&mut self.active.last_mut().unwrap().1;
            let rate=i64::from(track.rate);
            let hz=i64::from(MIX_RATE);
            let at=|t:i64|(t-edit.start+edit.source)*rate;
            let begin=at(from).div_euclid(hz);
            let len=at(until-1).div_euclid(hz)-begin+2;
            let data=track.read(begin,len as usize)?;
            for t in from..until{
                let p=at(t);
                let k=(p.div_euclid(hz)-begin) as usize;
                let a=p.rem_euclid(hz) as f32/hz as f32;
                let before=(t-edit.start) as f32/edit.fade_in.max(1) as f32;
                let after=(edit.stop-t) as f32/edit.fade_out.max(1) as f32;
                let gain=if edit.fade_in>0{before.min(1.)}else{1.}*after.min(1.);
                for c in 0..2{
                    result[(t-base) as usize][c]+=(data[k][c]*(1.-a)+data[k+1][c]*a)*gain;
                }
            }
        }
        Ok(result)
    }
}
#[test]
fn scene_sequence_sound_handles_gaps_trims_and_fades()->Result<()>{
    let edit=|path:&str,start,source,fade_in,fade_out|AudioEdit{
        path:path.into(),start,stop:start+8,source_stop:start+8,source,fade_in,fade_out
    };
    let track=|amp:i16|Wave{file:Input::Pcm(amp.to_le_bytes().repeat(12)),start:0,frames:12,
        bits:16,valid:16,float:false,rate:MIX_RATE,channels:1};
    let mut mix=Mix{
        edits:vec![edit("a",1,-1,0,4),edit("b",5,4,4,0)],
        active:vec![("a".into(),track(16384)),("b".into(),track(-16384))]
    };
    let samples=mix.read(0,14)?;
    assert_eq!(samples[0..2],[[0.,0.];2]);
    assert_eq!(samples[2],[0.5,0.5]);
    assert_eq!(samples[7],[0.,0.]);
    assert_eq!(samples[12],[-0.5,-0.5]);
    assert_eq!(samples[13],[0.,0.]);
    assert_eq!(mix.read(6,5)?,samples[6..11]);
    mix.edits[1].source_stop=11;
    assert_eq!(mix.read(10,4)?,vec![[-0.5,-0.5],[0.,0.],[0.,0.],[0.,0.]]);
    Ok(())
}

pub(crate) fn decode_sequence(edits:Vec<AudioEdit>)->Result<(Vec<[f32;2]>,u32,String)>{
    let len=edits.last().map_or(0,|e|e.stop as usize);
    ensure!(len<=MAX_SAMPLES,"シーケンスの音声がプレビューの上限を超えています");
    let mut mix=Mix{edits,active:Vec::new()};
    let mut samples=Vec::with_capacity(len);
    while samples.len()<len{
        let n=(len-samples.len()).min(65536);
        samples.extend(mix.read(samples.len() as i64,n)?);
    }
    Ok((samples,MIX_RATE,"48 kHz · 2 ch".into()))
}

pub(super) struct Wave {
    file: Input,
    start: u64,
    frames: usize,
    bits: u32,
    valid: u32,
    float: bool,
    rate: u32,
    channels: u32,
}
impl Wave {
    pub(super) fn avi_packet(&self, fps: u32) -> u32 {
        let bytes = if self.bits == 8 && self.valid == 8 {
            1
        } else {
            2
        };
        self.rate.div_ceil(fps.max(1)) * self.channels * bytes
    }
    pub(super) fn open(path: &Path) -> Result<Self> {
        if !wav(path) {
            let reader = compressed::Reader::open(path)?;
            let pcm = reader.decode()?;
            return Ok(Self {
                frames: pcm.len() / (reader.channels as usize * 2),
                file: Input::Pcm(pcm), start: 0, bits: 16, valid: 16, float: false,
                rate: reader.rate, channels: reader.channels,
            });
        }
        let mut file = File::open(path)?;
        let mut head = [0; 12];
        file.read_exact(&mut head)?;
        let d = |p: &[u8]| u32::from_le_bytes(p[..4].try_into().unwrap());
        let s = |p: &[u8]| u16::from_le_bytes(p[..2].try_into().unwrap()) as u32;
        let end = d(&head[4..]) as u64 + 8;
        ensure!(
            &head[..4] == b"RIFF" && &head[8..] == b"WAVE" && end <= file.metadata()?.len(),
            "WAVヘッダーが不正です"
        );
        let (mut info, mut payload) = (None, None);
        let mut offset = 12;
        while offset + 8 <= end {
            file.seek(SeekFrom::Start(offset))?;
            let mut chunk = [0; 8];
            file.read_exact(&mut chunk)?;
            let n = d(&chunk[4..]);
            offset += 8;
            ensure!(offset + n as u64 <= end, "WAVが途中で終了しています");
            match &chunk[..4] {
                b"fmt " => {
                    ensure!(n >= 16 && info.is_none(), "WAVのフォーマットが不正です");
                    let mut fmt = [0; 40];
                    file.read_exact(&mut fmt[..n.min(40) as usize])?;
                    let mut tag = s(&fmt);
                    let channels = s(&fmt[2..]);
                    let rate = d(&fmt[4..]);
                    let bits = s(&fmt[14..]);
                    let mut valid = bits;
                    if tag == 0xfffe {
                        let extra = s(&fmt[16..]);
                        ensure!(
                            n >= 40
                                && extra >= 22
                                && 18 + extra <= n
                                && fmt[28..] == [0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113],
                            "拡張 WAV の形式が不正です"
                        );
                        valid = s(&fmt[18..]);
                        tag = d(&fmt[24..]);
                    }
                    ensure!(
                        (1..=768000).contains(&rate)
                            && matches!(channels, 1 | 2)
                            && (tag == 1
                                && matches!(bits, 8 | 16 | 24 | 32)
                                && valid > 0
                                && valid <= bits
                                || tag == 3 && bits == 32 && valid == 32),
                        "WAVはモノラル・ステレオの8/16/24/32bit PCMまたは32bit floatに対応しています"
                    );
                    let align = bits / 8 * channels;
                    ensure!(
                        s(&fmt[12..]) == align && d(&fmt[8..]) == rate * align,
                        "WAVのサンプルサイズが不正です"
                    );
                    info = Some((rate, channels, bits, valid, tag == 3));
                }
                b"data" => {
                    ensure!(payload.is_none(), "WAVのデータチャンクが重複しています");
                    payload = Some((offset, n));
                }
                _ => (),
            }
            if info.is_some() && payload.is_some() {
                break;
            }
            offset += u64::from(n) + u64::from(n & 1);
        }
        let (rate, channels, bits, valid, float) = info.context("WAVのフォーマットがありません")?;
        let (start, bytes) = payload.context("WAVの音声データがありません")?;
        let align = bits / 8 * channels;
        ensure!(bytes > 0 && bytes % align == 0, "WAVの長さが不正です");
        Ok(Self {
            file: Input::Stream(file),
            start,
            frames: (bytes / align) as usize,
            rate,
            channels,
            bits,
            valid,
            float,
        })
    }
    fn level(bits: u32, valid: u32, float: bool, s: &[u8]) -> f32 {
        if float {
            let sample = f32::from_le_bytes(s[..4].try_into().unwrap());
            return if sample.is_finite() {
                sample.clamp(-1., 1.)
            } else {
                0.
            };
        }
        let val = match bits {
            8 => (s[0] as i32) - 128,
            16 => i16::from_le_bytes([s[0], s[1]]) as i32,
            24 => i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8,
            _ => i32::from_le_bytes(s[..4].try_into().unwrap()),
        };
        (val >> (bits - valid)) as f32 / (1u32 << (valid - 1)) as f32
    }
    fn read(&mut self, base: i64, n: usize) -> Result<Vec<[f32; 2]>> {
        if let Input::Sequence(mix)=&mut self.file{return mix.read(base,n)}
        let mut frames = vec![[0.; 2]; n];
        let first = base.clamp(0, self.frames as i64);
        let last = (base + n as i64).clamp(0, self.frames as i64);
        if first >= last {
            return Ok(frames);
        }
        let word = (self.bits / 8) as usize;
        let stride = word * self.channels as usize;
        let mut block;
        let raw = match &mut self.file {
            Input::Sequence(_)=>unreachable!(),
            Input::Pcm(bytes) => &bytes[first as usize * stride..last as usize * stride],
            Input::Stream(file) => {
                file.seek(SeekFrom::Start(self.start + first as u64 * stride as u64))?;
                block = vec![0; (last - first) as usize * stride];
                file.read_exact(&mut block)?;
                block.as_slice()
            }
        };
        for (frame, data) in frames[(first - base) as usize..]
            .iter_mut()
            .zip(raw.chunks_exact(stride))
        {
            let l = Self::level(self.bits, self.valid, self.float, data);
            *frame = [
                l,
                if self.channels == 2 {
                    Self::level(self.bits, self.valid, self.float, &data[word..])
                } else {
                    l
                },
            ];
        }
        Ok(frames)
    }
}
pub fn decode_audio(path: &Path) -> Result<(Vec<[f32; 2]>, u32, String)> {
    let mut source = Wave::open(path)?;
    ensure!(
        source.frames <= MAX_SAMPLES,
        "プレビュー用の音声が大きすぎます"
    );
    let mut result = Vec::with_capacity(source.frames);
    while result.len() < source.frames {
        let n = (source.frames - result.len()).min(65536);
        let block = source.read(result.len() as i64, n)?;
        result.extend_from_slice(&block);
    }
    // Report the source header, not the stereo f32 buffer used for playback.
    let encoding = if source.float { "float" } else { "PCM" };
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_uppercase();
    let description = if wav(path) {
        format!("WAV   {} bit {encoding}   {} ch", source.bits, source.channels)
    } else {
        format!("{ext}   {} ch", source.channels)
    };
    Ok((result, source.rate, description))
}
pub(super) struct Pcm {
    source: Wave,
    pub rate: u32,
    pub channels: u32,
    pub bits: u32,
    fps: u32,
    start: i64,
    kernel: Vec<Vec<f32>>,
}
impl Pcm {
    pub(super) fn sequence(job:&super::Job)->Result<Self>{
        let edits=AudioEdit::list(job.reel.as_ref().context("音声の区間が見つかりません")?);
        let frames=edits.last().map_or(0,|e|e.stop as usize);
        let source=Wave{file:Input::Sequence(Box::new(Mix{edits,active:Vec::new()})),start:0,frames,
            bits:16,valid:16,float:false,rate:MIX_RATE,channels:2};
        Ok(Self{source,rate:MIX_RATE,channels:2,bits:16,fps:job.fps,
            start:i64::from(job.start)-i64::from(job.offset),kernel:Vec::new()})
    }
    pub fn new(path: &Path, job: &super::Job) -> Result<Self> {
        let source = Wave::open(path)?;
        let pcm16 = job.format == super::Format::Mp4 || job.format.prores();
        let rate = if pcm16 && !matches!(source.rate, 44100 | 48000) {
            48000
        } else {
            source.rate
        };
        let bits = if !pcm16 && source.bits == 8 && source.valid == 8 {
            8
        } else {
            16
        };
        let mut kernel = Vec::new();
        if rate != source.rate {
            // Precompute Hann-windowed sinc phases. A narrower cutoff and a
            // larger window suppress aliasing when downsampling high-rate WAV.
            let cutoff = (rate as f64 / source.rate as f64).min(1.);
            let radius = (12. / cutoff).ceil() as i32;
            for phase in 0..256 {
                let mut taps = Vec::new();
                for tap in -radius..=radius {
                    let p = std::f64::consts::PI * (tap as f64 - phase as f64 / 256.);
                    let sinc = if p == 0. {
                        cutoff
                    } else {
                        (p * cutoff).sin() / p
                    };
                    taps.push((sinc * (0.5 + 0.5 * (p / (radius as f64 + 1.)).cos())) as f32);
                }
                let sum = taps.iter().sum::<f32>();
                for v in &mut taps {
                    *v /= sum;
                }
                kernel.push(taps);
            }
        }
        Ok(Self {
            channels: source.channels,
            source,
            rate,
            bits,
            fps: job.fps,
            start: job.start as i64 - job.offset as i64,
            kernel,
        })
    }
    pub fn align(&self) -> u32 {
        self.channels * self.bits / 8
    }
    pub fn packet(&self) -> u32 {
        self.rate.div_ceil(self.fps) * self.align()
    }
    fn clock(&self, n: u32) -> i64 {
        ((self.start * self.fps as i64 + n as i64 * 30) * self.rate as i64)
            .div_euclid(30 * self.fps as i64)
    }
    pub fn samples(&self, from: u32, to: u32) -> u32 {
        (self.clock(to) - self.clock(from)) as u32
    }
    pub fn read(&mut self, n: u32) -> Result<Vec<u8>> {
        let begin = self.clock(n);
        let end = self.clock(n + 1);
        let radius = self.kernel.first().map_or(0, |v| v.len() / 2) as i64;
        let src_rate = self.source.rate as i64;
        let dst_rate = self.rate as i64;
        let first = (begin * src_rate).div_euclid(dst_rate) - radius;
        let last = (end * src_rate).div_euclid(dst_rate) + radius + 1;
        let data = self.source.read(first, (last - first) as usize)?;
        let mut bytes = Vec::with_capacity(self.packet() as usize);
        for index in begin..end {
            let local = (index * src_rate).div_euclid(dst_rate) - first;
            let phase = (index * src_rate).rem_euclid(dst_rate) * 256 / dst_rate;
            for c in 0..self.channels as usize {
                let v = if radius == 0 {
                    data[local as usize][c]
                } else {
                    let anchor = (local - radius) as usize;
                    self.kernel[phase as usize]
                        .iter()
                        .zip(&data[anchor..])
                        .map(|(a, b)| a * b[c])
                        .sum()
                };
                if self.bits == 8 {
                    bytes.push((128. + v * 128.).round() as u8)
                } else {
                    bytes.extend_from_slice(&((v * 32768.).round_ties_even() as i16).to_le_bytes())
                }
            }
        }
        Ok(bytes)
    }
}
