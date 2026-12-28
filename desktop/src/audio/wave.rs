//! Strict RIFF/WAVE I/O. All edit offsets count sample *frames*. The end is exclusive.
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_SAMPLES: u64 = 64 * 1024 * 1024; // At most 256 MiB of decoded signal.
const COLS: usize = 2048;
const BAD_HEADER: &str = "Invalid or truncated RIFF/WAVE file.";
const UNSUPPORTED: &str = "Use a mono/stereo WAV: PCM 8/16/24/32-bit or float 32/64-bit.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: usize,
    pub bits: u16,
    pub float: bool,
}

impl AudioInfo {
    pub fn duration(&self) -> f64 {
        self.frames as f64 / self.sample_rate as f64
    }
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_bytes(r: &mut impl Read, dest: &mut [u8]) -> Result<(), String> {
    r.read_exact(dest).map_err(|_| BAD_HEADER.to_owned())
}

fn header(r: &mut (impl Read + Seek)) -> Result<AudioInfo, String> {
    let actual = r.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    r.rewind().map_err(|e| e.to_string())?;
    let mut prefix = [0u8; 12];
    read_bytes(r, &mut prefix)?;
    if prefix.starts_with(b"version http") {
        return Err(
            "Git LFS pointer, not audio. Run git lfs pull in the local source checkout.".into(),
        );
    }
    if &prefix[..4] != b"RIFF" || &prefix[8..] != b"WAVE" {
        return Err(UNSUPPORTED.into());
    }
    let end = le32(&prefix[4..]) as u64 + 8;
    if end > actual || end < 12 {
        return Err(BAD_HEADER.into());
    }
    let mut data = None;
    let mut fmt = None;
    let mut pos = 12;
    let mut chunks = 0;
    while pos < end {
        chunks += 1;
        if end - pos < 8 || chunks > 4096 {
            return Err(BAD_HEADER.into());
        }
        r.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut ch = [0; 8];
        read_bytes(r, &mut ch)?;
        let len = le32(&ch[4..]) as u64;
        pos += 8;
        if len > end - pos {
            return Err(BAD_HEADER.into());
        }
        match &ch[..4] {
            b"fmt " => {
                if fmt.is_some() || len < 16 {
                    return Err(BAD_HEADER.into());
                }
                let mut buf = [0; 40];
                read_bytes(r, &mut buf[..len.min(40) as usize])?;
                let mut tag = le16(&buf);
                let channels = le16(&buf[2..]);
                let sample_rate = le32(&buf[4..]);
                let bits = le16(&buf[14..]);
                if tag == 0xfffe {
                    // KSDATAFORMAT_SUBTYPE_PCM or IEEE_FLOAT, including its GUID tail.
                    let extra = le16(&buf[16..]);
                    let valid = le16(&buf[18..]);
                    if len < 40
                        || extra < 22
                        || 18 + extra as u64 > len
                        || valid > bits
                        || buf[26..40]
                            != [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]
                    {
                        return Err(UNSUPPORTED.into());
                    }
                    tag = le16(&buf[24..]);
                }
                if !matches!(channels, 1 | 2)
                    || !(1..=768_000).contains(&sample_rate)
                    || !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64))
                {
                    return Err(UNSUPPORTED.into());
                }
                let stride = channels * (bits / 8);
                if le16(&buf[12..]) != stride || le32(&buf[8..]) != sample_rate * u32::from(stride)
                {
                    return Err("WAV byte rate/block alignment does not match its format.".into());
                }
                fmt = Some(AudioInfo {
                    sample_rate,
                    channels,
                    frames: 0,
                    bits,
                    float: tag == 3,
                });
            }
            b"data" => {
                if data.replace((pos, len)).is_some() {
                    return Err("Multiple WAV data chunks are unsupported.".into());
                }
            }
            _ => {} // Skip LIST, cue, JUNK, fact and other metadata.
        }
        pos += len;
        if pos < end {
            pos += len & 1;
        } // Accept an unpadded final odd chunk.
    }
    let mut info = fmt.ok_or(BAD_HEADER)?;
    let (start, len) = data.ok_or(BAD_HEADER)?;
    let stride = u64::from(info.channels) * u64::from(info.bits / 8);
    if len == 0 || len % stride != 0 {
        return Err("WAV has no frames or an incomplete final frame.".into());
    }
    if len / u64::from(info.bits / 8) > MAX_SAMPLES {
        return Err("WAV is too large: maximum decoded buffer is 256 MiB.".into());
    }
    info.frames = (len / stride) as usize;
    r.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    Ok(info)
}

/// Validate the container without allocating a track-sized sample buffer.
pub fn inspect(path: &Path) -> Result<AudioInfo, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    header(&mut BufReader::new(file))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub fade_in: usize,
    pub fade_out: usize,
    pub gain_db: f32,
    pub reverse: bool,
}

impl Edit {
    pub fn full(info: AudioInfo) -> Self {
        Self {
            start: 0,
            end: info.frames,
            fade_in: 0,
            fade_out: 0,
            gain_db: 0.,
            reverse: false,
        }
    }

    pub fn frames(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn clamp(&mut self, info: AudioInfo) {
        self.start = self.start.min(info.frames - 1);
        self.end = self.end.clamp(self.start + 1, info.frames);
        self.fade_in = self.fade_in.min(self.frames());
        self.fade_out = self.fade_out.min(self.frames());
        self.gain_db = self.gain_db.clamp(-80., 24.);
    }

    pub fn gain(self) -> f32 {
        10_f32.powf(self.gain_db / 20.)
    }

    /// Fades apply in playback order, even when reverse is enabled.
    pub fn fade(self, output: usize) -> f32 {
        let ramp = |x: usize, n: usize| {
            if x >= n {
                1.
            } else {
                x as f32 / n.saturating_sub(1).max(1) as f32
            }
        };
        ramp(output, self.fade_in) * ramp(self.frames() - 1 - output, self.fade_out)
    }

    pub fn source_at(self, output: usize) -> usize {
        if self.reverse {
            self.end - 1 - output
        } else {
            self.start + output
        }
    }

    pub fn offset_for(self, source: usize) -> usize {
        let pos = source.clamp(self.start, self.end - 1);
        if self.reverse {
            self.end - 1 - pos
        } else {
            pos - self.start
        }
    }
}

fn decode(b: &[u8], float: bool) -> Result<f32, String> {
    let value = match (float, b.len()) {
        (false, 1) => (f32::from(b[0]) - 128.) / 128.,
        (false, 2) => (le16(b) as i16) as f32 / 32768.,
        (false, 3) => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.,
        (false, 4) => (le32(b) as i32) as f32 / 2147483648.,
        (true, 4) => f32::from_bits(le32(b)),
        (true, 8) => f64::from_le_bytes(b.try_into().unwrap()) as f32,
        _ => return Err(UNSUPPORTED.into()),
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err("WAV contains non-finite samples.".into())
    }
}

#[derive(Debug)]
pub struct Clip {
    pub info: AudioInfo,
    samples: Vec<f32>,
    /// For each column, two mono min/max pairs. Mono uses the first pair.
    pub peaks: Vec<[f32; 4]>,
}

impl Clip {
    pub fn load(path: &Path, cancelled: &AtomicBool) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        Self::read(&mut BufReader::new(file), cancelled)
    }

    fn read(r: &mut (impl Read + Seek), cancelled: &AtomicBool) -> Result<Self, String> {
        let info = header(r)?;
        let channels = usize::from(info.channels);
        let width = usize::from(info.bits / 8);
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(info.frames * channels)
            .map_err(|e| e.to_string())?;
        let mut peaks = vec![[0_f32; 4]; info.frames.min(COLS)];
        let mut buffer = [0u8; 16 * 1024];
        let mut offset = 0;
        while offset < info.frames {
            if cancelled.load(Ordering::Relaxed) {
                return Err("Cancelled.".into());
            }
            let frames = (info.frames - offset).min(buffer.len() / (channels * width));
            let block = &mut buffer[..frames * channels * width];
            read_bytes(r, block)?;
            for (frame, b) in block.chunks_exact(channels * width).enumerate() {
                let which =
                    ((offset + frame) as u64 * peaks.len() as u64 / info.frames as u64) as usize;
                let col = &mut peaks[which];
                for (c, sample) in b.chunks_exact(width).enumerate() {
                    let x = decode(sample, info.float)?;
                    samples.push(x);
                    col[c * 2] = col[c * 2].min(x);
                    col[c * 2 + 1] = col[c * 2 + 1].max(x);
                }
            }
            offset += frames;
        }
        Ok(Self {
            info,
            samples,
            peaks,
        })
    }

    pub fn normalize(&self, edit: &mut Edit) {
        let c = usize::from(self.info.channels);
        let peak = self.samples[edit.start * c..edit.end * c]
            .iter()
            .fold(0_f32, |m, x| m.max(x.abs()));
        if peak > 0. {
            edit.gain_db = (-1. - 20. * peak.log10()).clamp(-80., 24.);
        }
    }

    /// One frame of the exact render, shared by the file writer and the device callback.
    /// Mono is duplicated for output adapters; WAV export retains the source channel count.
    pub fn pcm16(&self, edit: Edit, gain: f32, output: usize) -> [i16; 2] {
        let scale = gain * edit.fade(output);
        let stride = usize::from(self.info.channels);
        let at = edit.source_at(output) * stride;
        let sample = |i: usize| {
            (self.samples[i] * scale * 32768.)
                .round()
                .clamp(-32768., 32767.) as i16
        };
        let left = sample(at);
        [left, if stride == 2 { sample(at + 1) } else { left }]
    }

    /// Render an edited selection to a new path only. Offset skips rendered
    /// frames for seeking, preserving the original fade positions.
    pub fn write_new(
        &self,
        path: &Path,
        edit: Edit,
        offset: usize,
        cancelled: &AtomicBool,
    ) -> Result<(), String> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "Existing files are never overwritten. Choose a new WAV filename.".into()
            } else {
                e.to_string()
            }
        })?;
        let result = {
            let mut out = BufWriter::new(file);
            self.write_to(&mut out, edit, offset, cancelled)
                .and_then(|()| out.flush().map_err(|e| e.to_string()))
        };
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    fn write_to(
        &self,
        out: &mut impl Write,
        edit: Edit,
        offset: usize,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if edit.start >= edit.end
            || edit.end > self.info.frames
            || offset >= edit.frames()
            || edit.fade_in > edit.frames()
            || edit.fade_out > edit.frames()
            || !(-80.0..=24.0).contains(&edit.gain_db)
        {
            return Err("Invalid audio selection.".into());
        }
        let channels = self.info.channels;
        let sample_rate = self.info.sample_rate;
        let stride = channels * 2;
        let size = (edit.frames() - offset) as u32 * u32::from(stride);
        let mut header = [0u8; 44];
        header[0..4].copy_from_slice(b"RIFF");
        header[4..8].copy_from_slice(&(36 + size).to_le_bytes());
        header[8..16].copy_from_slice(b"WAVEfmt ");
        header[16..20].copy_from_slice(&16u32.to_le_bytes());
        header[20..22].copy_from_slice(&1u16.to_le_bytes());
        header[22..24].copy_from_slice(&channels.to_le_bytes());
        header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
        header[28..32].copy_from_slice(&(sample_rate * u32::from(stride)).to_le_bytes());
        header[32..34].copy_from_slice(&stride.to_le_bytes());
        header[34..36].copy_from_slice(&16u16.to_le_bytes());
        header[36..40].copy_from_slice(b"data");
        header[40..44].copy_from_slice(&size.to_le_bytes());
        out.write_all(&header).map_err(|e| e.to_string())?;
        let base = edit.gain();
        let mut bytes = [0u8; 16 * 1024];
        let mut used = 0;
        for frame in offset..edit.frames() {
            if frame % 4096 == 0 && cancel.load(Ordering::Relaxed) {
                return Err("Cancelled.".into());
            }
            let pair = self.pcm16(edit, base, frame);
            for &pcm in &pair[..usize::from(channels)] {
                bytes[used..used + 2].copy_from_slice(&pcm.to_le_bytes());
                used += 2;
                if used == bytes.len() {
                    out.write_all(&bytes).map_err(|e| e.to_string())?;
                    used = 0;
                }
            }
        }
        out.write_all(&bytes[..used]).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(crate) use tests::pcm as test_clip;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    static RUN: AtomicBool = AtomicBool::new(false);

    fn fixture(tag: u16, channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut f = b"RIFF\0\0\0\0WAVE".to_vec();
        f.extend_from_slice(b"JUNK\x03\0\0\0abc\0"); // RIFF padding is not part of chunk size.
        f.extend_from_slice(b"fmt \x10\0\0\0");
        let align = channels * (bits / 8);
        f.extend_from_slice(&tag.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&48_000u32.to_le_bytes());
        f.extend_from_slice(&(48_000 * u32::from(align)).to_le_bytes());
        f.extend_from_slice(&align.to_le_bytes());
        f.extend_from_slice(&bits.to_le_bytes());
        f.extend_from_slice(b"data");
        f.extend_from_slice(&(data.len() as u32).to_le_bytes());
        f.extend_from_slice(data);
        let n = (f.len() as u32 - 8).to_le_bytes();
        f[4..8].copy_from_slice(&n);
        f
    }

    fn read(data: &[u8]) -> Result<Clip, String> {
        Clip::read(&mut Cursor::new(data), &RUN)
    }

    fn write(clip: &Clip, edit: Edit, offset: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        clip.write_to(&mut bytes, edit, offset, &RUN).unwrap();
        bytes
    }

    pub(crate) fn pcm(input: &[i16], channels: u16) -> Clip {
        read(&fixture(
            1,
            channels,
            16,
            &input
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        ))
        .unwrap()
    }

    fn rendered(input: &[u8]) -> Vec<i16> {
        let clip = read(input).unwrap();
        clip.samples.iter().map(|x| (x * 32768.) as i16).collect()
    }

    #[test]
    fn integer_float_and_extensible_formats() {
        assert_eq!(
            read(&fixture(1, 1, 8, &[0, 128, 255])).unwrap().samples,
            [-1., 0., 127. / 128.]
        );
        assert_eq!(
            read(&fixture(1, 1, 24, &[0, 0, 128, 0, 0, 64]))
                .unwrap()
                .samples,
            [-1., 0.5]
        );
        assert_eq!(
            read(&fixture(1, 1, 32, &[0, 0, 0, 128])).unwrap().samples,
            [-1.]
        );
        assert_eq!(
            read(&fixture(3, 1, 32, &(-0.75_f32).to_le_bytes()))
                .unwrap()
                .samples,
            [-0.75]
        );
        assert_eq!(
            read(&fixture(3, 1, 64, &0.25_f64.to_le_bytes()))
                .unwrap()
                .samples,
            [0.25]
        );
        let mut ext = fixture(1, 2, 16, &[0, 64, 0, 128]);
        ext[28] = 40;
        ext[32..34].copy_from_slice(&0xfffeu16.to_le_bytes());
        ext.splice(
            48..48,
            [
                22, 0, 16, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113,
            ],
        );
        let n = (ext.len() as u32 - 8).to_le_bytes();
        ext[4..8].copy_from_slice(&n);
        let clip = read(&ext).unwrap();
        assert_eq!(clip.samples, [0.5, -1.]);
        assert_eq!(clip.peaks, [[0., 0.5, -1., 0.]]);
        ext[61] = 1;
        assert!(read(&ext).is_err());
    }

    #[test]
    fn malformed_data_and_pointer_never_decode() {
        let valid = fixture(1, 2, 16, &[1, 2, 3, 4]);
        for n in 0..valid.len() {
            assert!(read(&valid[..n]).is_err());
        }
        assert!(read(&fixture(1, 2, 16, &[1, 2])).is_err());
        assert!(read(&fixture(1, 2, 16, &[])).is_err());
        assert!(read(&fixture(1, 0, 16, &[0, 0])).is_err());
        assert!(read(&fixture(6, 1, 8, &[0])).is_err());
        assert!(read(&fixture(3, 1, 32, &f32::NAN.to_le_bytes())).is_err());
        assert!(
            read(b"version https://git-lfs.github.com/spec/v1")
                .unwrap_err()
                .contains("LFS")
        );
        let mut fake = valid.clone();
        fake[36..40].copy_from_slice(&0u32.to_le_bytes());
        assert!(read(&fake).is_err());
        let mut fake = valid;
        fake[52..56].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&fake).is_err());
    }

    #[test]
    fn pcm16_roundtrip_preserves_every_code_and_channel_order() {
        let original = (i16::MIN..=i16::MAX).collect::<Vec<_>>();
        let clip = pcm(&original, 2);
        let mut edit = Edit::full(clip.info);
        assert_eq!(rendered(&write(&clip, edit, 0)), original);
        edit.start = 101;
        edit.end -= 50;
        edit.reverse = true;
        let output = write(&clip, edit, 0);
        let expected = original
            .chunks_exact(2)
            .rev()
            .skip(50)
            .take(edit.frames())
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(rendered(&output), expected);
        assert_eq!(edit.source_at(0), edit.end - 1);
        assert_eq!(edit.offset_for(edit.start), edit.frames() - 1);
    }

    #[test]
    fn fade_boundaries_gain_and_seek_in_output_order() {
        let clip = pcm(&[123, 1000, 2000, 3000, 4000, 5000, 6000, 9999], 1);
        let edit = Edit {
            start: 1,
            end: 7,
            fade_in: 3,
            fade_out: 3,
            gain_db: 0.,
            reverse: true,
        };
        let bytes = write(&clip, edit, 0);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(le32(&bytes[40..]), 12);
        assert_eq!(rendered(&bytes), [0, 2500, 4000, 3000, 1000, 0]);
        assert_eq!(rendered(&write(&clip, edit, 2)), [4000, 3000, 1000, 0]);
        let mut gain = Edit::full(clip.info);
        gain.gain_db = 24.;
        assert_eq!(rendered(&write(&clip, gain, 0)).last(), Some(&32767));
        clip.normalize(&mut gain);
        assert!((gain.gain() * 9999. / 32768. - 10_f32.powf(-1. / 20.)).abs() < 1e-5);
    }

    #[test]
    fn cancellation_and_invalid_edits_do_not_overwrite_files() {
        let path = std::env::temp_dir().join(format!(
            "gas-wave-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let cancel = AtomicBool::new(true);
        let clip = pcm(&[123, -456], 1);
        let edit = Edit::full(clip.info);
        assert!(clip.write_new(&path, edit, 0, &cancel).is_err());
        assert!(!path.exists());
        assert!(
            clip.write_new(&path, Edit { end: 0, ..edit }, 0, &RUN)
                .is_err()
        );
        assert!(!path.exists());
        clip.write_new(&path, edit, 0, &RUN).unwrap();
        assert!(
            clip.write_new(
                &path,
                Edit {
                    reverse: true,
                    ..edit
                },
                0,
                &RUN
            )
            .is_err()
        );
        assert_eq!(Clip::load(&path, &RUN).unwrap().samples, clip.samples);
        assert_eq!(inspect(&path).unwrap(), clip.info);
        fs::remove_file(path).unwrap();
    }
}
