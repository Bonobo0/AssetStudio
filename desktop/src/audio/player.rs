//! In-process preview via the platform audio endpoint. The callback never
//! reads files, allocates, locks the editor or waits for an egui repaint.
use super::wave::{Clip, Edit};
use std::sync::Arc;

#[cfg(not(feature = "native-audio"))]
pub struct Player;

#[cfg(not(feature = "native-audio"))]
impl Player {
    pub fn start(_: Arc<Clip>, _: Edit, _: usize, _: bool) -> Result<Self, String> {
        Err("Playback needs a build with the native-audio feature.".into())
    }
    pub fn backend(&self) -> &'static str {
        ""
    }
    pub fn poll(&mut self, _: bool) -> Result<Option<usize>, String> {
        Ok(None)
    }
}

#[cfg(feature = "native-audio")]
pub use native::Player;

#[cfg(feature = "native-audio")]
mod native {
    use super::*;
    use cpal::{
        Device, ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream,
        StreamConfig,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        time::{Duration, Instant},
    };

    #[derive(Default)]
    struct State {
        offset: AtomicUsize,
        looping: AtomicBool,
        failed: AtomicBool,
        drain_ms: AtomicUsize,
    }

    struct Voice {
        clip: Arc<Clip>,
        edit: Edit,
        gain: f32,
        phase: u64, // source frame index multiplied by device sample rate
        rate: u64,
        end: u64,
    }

    impl Voice {
        fn new(clip: Arc<Clip>, edit: Edit, offset: usize, device_rate: u32) -> Self {
            let rate = u64::from(device_rate);
            Self {
                clip,
                edit,
                gain: edit.gain(),
                rate,
                phase: offset as u64 * rate,
                end: edit.frames() as u64 * rate,
            }
        }

        fn offset(&self) -> usize {
            (self.phase / self.rate) as usize
        }

        /// Integer phase avoids loop drift over long tracks. Interpolate only
        /// for preview when the OS mixer and the asset have different rates.
        fn next(&mut self, looping: bool) -> Option<[f32; 2]> {
            if self.phase >= self.end {
                return None;
            }
            let at = self.offset();
            let mut pair = self
                .clip
                .pcm16(self.edit, self.gain, at)
                .map(|x| f32::from(x) / 32768.);
            let fraction = (self.phase % self.rate) as f32 / self.rate as f32;
            if fraction != 0. && (looping || at + 1 < self.edit.frames()) {
                let next = (at + 1) % self.edit.frames();
                let target = self.clip.pcm16(self.edit, self.gain, next);
                for (a, b) in pair.iter_mut().zip(target) {
                    *a += (f32::from(b) / 32768. - *a) * fraction;
                }
            }
            self.phase += u64::from(self.clip.info.sample_rate);
            if looping && self.phase >= self.end {
                self.phase %= self.end;
            }
            Some(pair)
        }

        /// Route stereo to the first two outputs; never fill unrelated surround channels.
        fn fill<T: SizedSample + FromSample<f32>>(
            &mut self,
            data: &mut [T],
            channels: usize,
            looping: bool,
        ) -> usize {
            data.fill(T::EQUILIBRIUM);
            let mut filled = 0;
            for frame in data.chunks_exact_mut(channels) {
                let Some([left, right]) = self.next(looping) else {
                    break;
                };
                if channels == 1 {
                    frame[0] = T::from_sample((left + right) * 0.5);
                } else {
                    frame[0] = T::from_sample(left);
                    frame[1] = T::from_sample(right);
                }
                filled += 1;
            }
            filled
        }
    }

    pub struct Player {
        _stream: Stream, // releasing the handle stops the device, including on tab changes
        backend: &'static str,
        state: Arc<State>,
        finish: Option<Instant>,
    }

    impl Player {
        pub fn start(
            clip: Arc<Clip>,
            edit: Edit,
            offset: usize,
            looping: bool,
        ) -> Result<Self, String> {
            let host = cpal::default_host();
            let device = host
                .default_output_device()
                .ok_or("기본 오디오 출력 장치가 없습니다.")?;
            let output = device.default_output_config().map_err(|e| e.to_string())?;
            let config = output.config();
            if config.sample_rate == 0 || config.channels == 0 {
                return Err("Invalid output device configuration.".into());
            }
            let state = Arc::new(State::default());
            state.offset.store(offset, Relaxed);
            state.looping.store(looping, Relaxed);
            let voice = Voice::new(clip, edit, offset, config.sample_rate);
            let stream = match output.sample_format() {
                SampleFormat::F32 => stream::<f32>(&device, config, voice, &state),
                SampleFormat::F64 => stream::<f64>(&device, config, voice, &state),
                SampleFormat::I8 => stream::<i8>(&device, config, voice, &state),
                SampleFormat::I16 => stream::<i16>(&device, config, voice, &state),
                SampleFormat::I24 => stream::<cpal::I24>(&device, config, voice, &state),
                SampleFormat::I32 => stream::<i32>(&device, config, voice, &state),
                SampleFormat::I64 => stream::<i64>(&device, config, voice, &state),
                SampleFormat::U8 => stream::<u8>(&device, config, voice, &state),
                SampleFormat::U16 => stream::<u16>(&device, config, voice, &state),
                SampleFormat::U32 => stream::<u32>(&device, config, voice, &state),
                SampleFormat::U64 => stream::<u64>(&device, config, voice, &state),
                format => return Err(format!("Unsupported output sample format: {format}")),
            }
            .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Ok(Self {
                _stream: stream,
                backend: host.id().name(),
                state,
                finish: None,
            })
        }

        pub fn backend(&self) -> &'static str {
            self.backend
        }

        pub fn poll(&mut self, looping: bool) -> Result<Option<usize>, String> {
            self.state.looping.store(looping, Relaxed);
            if self.state.failed.load(Relaxed) {
                return Err("오디오 장치 연결을 확인하고 다시 재생하세요.".into());
            }
            let drain = self.state.drain_ms.load(Relaxed);
            if drain > 0 {
                let end = self
                    .finish
                    .get_or_insert_with(|| Instant::now() + Duration::from_millis(drain as u64));
                if Instant::now() >= *end {
                    return Ok(None);
                }
            }
            Ok(Some(self.state.offset.load(Relaxed)))
        }
    }

    fn stream<T: SizedSample + FromSample<f32>>(
        device: &Device,
        config: StreamConfig,
        mut voice: Voice,
        state: &Arc<State>,
    ) -> Result<Stream, cpal::Error> {
        let channels = usize::from(config.channels);
        let controls = Arc::clone(state);
        let errors = Arc::clone(state);
        device.build_output_stream(
            config,
            move |data: &mut [T], info: &OutputCallbackInfo| {
                let count = voice.fill(data, channels, controls.looping.load(Relaxed));
                controls
                    .offset
                    .store(voice.offset().min(voice.edit.frames() - 1), Relaxed);
                if voice.phase >= voice.end && controls.drain_ms.load(Relaxed) == 0 {
                    // Keep the stream alive for queued output, including very short SFX.
                    let t = info.timestamp();
                    let delay = t.playback.duration_since(t.callback).as_millis();
                    let tail = (count as u128 * 1000).div_ceil(u128::from(voice.rate));
                    controls
                        .drain_ms
                        .store((delay + tail + 1).min(3000) as usize, Relaxed);
                }
            },
            move |e| {
                if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
                    errors.failed.store(true, Relaxed);
                }
            },
            None,
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::audio::wave::test_clip;

        #[test]
        fn matches_export_samples_and_silences_unused_channels() {
            let clip = Arc::new(test_clip(&[100, 200, 300, 400, 500, 600], 2));
            let edit = Edit {
                reverse: true,
                ..Edit::full(clip.info)
            };
            let mut voice = Voice::new(clip.clone(), edit, 1, clip.info.sample_rate);
            let mut out = [1i16; 12];
            assert_eq!(voice.fill(&mut out, 4, false), 2);
            assert_eq!(out, [300, 400, 0, 0, 100, 200, 0, 0, 0, 0, 0, 0]);
            let mut voice = Voice::new(clip.clone(), edit, 0, clip.info.sample_rate);
            let mut mono = [1i16; 4];
            voice.fill(&mut mono, 1, false);
            assert_eq!(mono, [550, 350, 150, 0]);
        }

        #[test]
        fn rate_conversion_loops_inside_the_same_callback() {
            let clip = Arc::new(test_clip(&[0, 1000, 2000], 1));
            let edit = Edit::full(clip.info);
            let mut voice = Voice::new(clip.clone(), edit, 0, clip.info.sample_rate * 2);
            let mut out = [0i16; 10];
            assert_eq!(voice.fill(&mut out, 1, true), 10);
            assert_eq!(out, [0, 500, 1000, 1500, 2000, 1000, 0, 500, 1000, 1500]);
            assert_eq!(voice.offset(), 2);
            voice.fill(&mut out, 1, false);
            assert_eq!(out, [2000, 2000, 0, 0, 0, 0, 0, 0, 0, 0]);
        }

        #[test]
        #[ignore = "Requires an audio device, or a configured ALSA null sink"]
        fn native_device_stream_reaches_eof_and_reopens() {
            let clip = Arc::new(test_clip(&[0; 4800], 1));
            let edit = Edit::full(clip.info);
            for _ in 0..2 {
                let mut player = Player::start(clip.clone(), edit, 0, false).unwrap();
                let limit = Instant::now() + Duration::from_secs(6);
                while player.poll(false).unwrap().is_some() {
                    assert!(Instant::now() < limit);
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
        }
    }
}
