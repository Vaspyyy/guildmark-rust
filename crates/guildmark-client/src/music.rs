//! Dynamic equal-power `~3.0 s` regional orchestral music crossfader & UI SFX player.
//!
//! - Core state machine (`MusicController`) is 100% pure-Rust and deterministic for testing.
//! - With the optional `audio` feature enabled, streams Guildmark's zero-conversion `.ogg` files
//!   directly from `GuildmarkAssets` on a non-blocking audio thread, respecting `HORIZON_NO_AUDIO=1`.

use std::f32::consts::FRAC_PI_2;
#[cfg(not(feature = "audio"))]
use std::path::Path;
use std::sync::Arc;

use guildmark_assets::GuildmarkAssets;

/// Equal-power crossfade duration when crossing between themed regions (`3.0 s`).
pub const DEFAULT_CROSSFADE_SECS: f32 = 3.0;

#[cfg(feature = "audio")]
mod backend {
    use std::fs::File;
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use symphonia::core::audio::{Channels, SampleBuffer};
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    pub enum AudioCmd {
        CrossfadeMusic { path: Option<PathBuf>, fade_secs: f32 },
        PlaySfx { path: PathBuf, volume: f32 },
    }

    struct Deck {
        samples: Vec<f32>,
        cursor: usize,
        looping: bool,
        gain: f32,
    }

    impl Deck {
        fn next_stereo(&mut self) -> (f32, f32) {
            if self.samples.len() < 2 {
                return (0.0, 0.0);
            }
            if self.cursor + 1 >= self.samples.len() {
                if self.looping {
                    self.cursor = 0;
                } else {
                    return (0.0, 0.0);
                }
            }
            let l = self.samples[self.cursor] * self.gain;
            let r = self.samples[self.cursor + 1] * self.gain;
            self.cursor += 2;
            (l, r)
        }

        fn is_done(&self) -> bool {
            !self.looping && self.cursor + 1 >= self.samples.len()
        }
    }

    struct MixerState {
        cur_deck: Option<Deck>,
        prev_deck: Option<Deck>,
        sfx_decks: Vec<Deck>,
        fade_t: f32,
        fade_step: f32,
        out_rate: u32,
        out_channels: usize,
    }

    impl MixerState {
        fn new(out_rate: u32, out_channels: usize) -> Self {
            Self {
                cur_deck: None,
                prev_deck: None,
                sfx_decks: Vec::new(),
                fade_t: 1.0,
                fade_step: 0.0,
                out_rate,
                out_channels,
            }
        }

        fn apply_decoded(&mut self, is_music: bool, pcm: Vec<f32>, param: f32) {
            if is_music {
                self.prev_deck = self.cur_deck.take();
                self.cur_deck = (!pcm.is_empty()).then_some(Deck {
                    samples: pcm,
                    cursor: 0,
                    looping: true,
                    gain: 0.32,
                });
                self.fade_t = 0.0;
                let frames = (param.max(0.05) * self.out_rate as f32).max(1.0);
                self.fade_step = 1.0 / frames;
            } else {
                self.sfx_decks.push(Deck {
                    samples: pcm,
                    cursor: 0,
                    looping: false,
                    gain: param.clamp(0.0, 1.0) * 0.65,
                });
            }
        }

        fn render_buffer(&mut self, data: &mut [f32]) {
            for frame in data.chunks_mut(self.out_channels) {
                if self.fade_t < 1.0 {
                    self.fade_t = (self.fade_t + self.fade_step).min(1.0);
                    if self.fade_t >= 1.0 {
                        self.prev_deck = None;
                    }
                }
                let angle = self.fade_t * std::f32::consts::FRAC_PI_2;
                let (cur_w, prev_w) = (angle.sin(), angle.cos());

                let (mut l, mut r) = (0.0f32, 0.0f32);
                if let Some(ref mut d) = self.cur_deck {
                    let (dl, dr) = d.next_stereo();
                    l += dl * cur_w;
                    r += dr * cur_w;
                }
                if let Some(ref mut d) = self.prev_deck {
                    let (dl, dr) = d.next_stereo();
                    l += dl * prev_w;
                    r += dr * prev_w;
                }
                for sfx in &mut self.sfx_decks {
                    let (sl, sr) = sfx.next_stereo();
                    l += sl;
                    r += sr;
                }
                self.sfx_decks.retain(|d| !d.is_done());

                let l = l.clamp(-0.98, 0.98);
                let r = r.clamp(-0.98, 0.98);
                if self.out_channels == 1 {
                    frame[0] = f32::midpoint(l, r);
                } else {
                    frame[0] = l;
                    frame[1] = r;
                    for ch in frame.iter_mut().skip(2) {
                        *ch = 0.0;
                    }
                }
            }
        }
    }

    pub struct AudioHandle {
        tx: Sender<AudioCmd>,
    }

    impl AudioHandle {
        pub fn try_start() -> Option<Self> {
            if std::env::var("HORIZON_NO_AUDIO")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            {
                return None;
            }
            let host = cpal::default_host();
            let device = host.default_output_device()?;
            let default_cfg = device.default_output_config().ok()?;
            let out_rate = default_cfg.sample_rate().0;
            let out_channels = usize::from(default_cfg.channels()).max(1);

            let (tx, rx) = mpsc::channel::<AudioCmd>();
            let _ = thread::Builder::new()
                .name("guildmark-music-audio".into())
                .spawn(move || {
                    let (mix_tx, mix_rx) = mpsc::channel::<(bool, Vec<f32>, f32)>();
                    let _ = thread::Builder::new()
                        .name("guildmark-ogg-decode".into())
                        .spawn(move || {
                            while let Ok(cmd) = rx.recv() {
                                match cmd {
                                    AudioCmd::CrossfadeMusic { path, fade_secs } => {
                                        let pcm = path
                                            .and_then(|p| decode_ogg_stereo(&p, out_rate))
                                            .unwrap_or_default();
                                        let _ = mix_tx.send((true, pcm, fade_secs));
                                    }
                                    AudioCmd::PlaySfx { path, volume } => {
                                        if let Some(pcm) = decode_ogg_stereo(&path, out_rate) {
                                            let _ = mix_tx.send((false, pcm, volume));
                                        }
                                    }
                                }
                            }
                        });

                    let mut mixer = MixerState::new(out_rate, out_channels);
                    let cfg: cpal::StreamConfig = default_cfg.into();
                    let stream = device.build_output_stream(
                        &cfg,
                        move |data: &mut [f32], _| {
                            while let Ok((is_music, pcm, param)) = mix_rx.try_recv() {
                                mixer.apply_decoded(is_music, pcm, param);
                            }
                            mixer.render_buffer(data);
                        },
                        |_err| {},
                        None,
                    );

                    if let Ok(s) = stream
                        && s.play().is_ok()
                    {
                        loop {
                            thread::sleep(std::time::Duration::from_secs(60));
                        }
                    }
                });

            Some(Self { tx })
        }

        pub fn crossfade_music(&self, path: Option<PathBuf>, fade_secs: f32) {
            let _ = self.tx.send(AudioCmd::CrossfadeMusic { path, fade_secs });
        }

        pub fn play_sfx(&self, path: PathBuf, volume: f32) {
            let _ = self.tx.send(AudioCmd::PlaySfx { path, volume });
        }
    }

    fn decode_ogg_stereo(path: &PathBuf, target_rate: u32) -> Option<Vec<f32>> {
        let file = File::open(path).ok()?;
        let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
        let mut hint = Hint::new();
        hint.with_extension("ogg");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .ok()?;
        let mut format = probed.format;
        let track = format.default_track()?;
        let track_id = track.id;
        let src_rate = track.codec_params.sample_rate.unwrap_or(44_100);
        let src_channels = track.codec_params.channels.map_or(2, Channels::count);
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .ok()?;

        let mut interleaved = Vec::new();
        while let Ok(pkt) = format.next_packet() {
            if pkt.track_id() != track_id {
                continue;
            }
            if let Ok(decoded) = decoder.decode(&pkt) {
                let mut sb = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
                sb.copy_interleaved_ref(decoded);
                let slice = sb.samples();
                if src_channels == 1 {
                    for &s in slice {
                        interleaved.push(s);
                        interleaved.push(s);
                    }
                } else {
                    for ch in slice.chunks_exact(src_channels) {
                        interleaved.push(ch[0]);
                        interleaved.push(ch[1]);
                    }
                }
            }
        }

        if interleaved.is_empty() {
            return None;
        }
        if src_rate == target_rate {
            return Some(interleaved);
        }

        // Linear stereo resample to device output rate.
        let src_frames = interleaved.len() / 2;
        let ratio = f64::from(src_rate) / f64::from(target_rate.max(1));
        let dst_frames = ((src_frames as f64) / ratio).max(1.0) as usize;
        let mut out = Vec::with_capacity(dst_frames * 2);
        for i in 0..dst_frames {
            let pos = (i as f64) * ratio;
            let idx = (pos.floor() as usize).min(src_frames.saturating_sub(1));
            let next = (idx + 1).min(src_frames.saturating_sub(1));
            let frac = (pos - idx as f64) as f32;
            let l = interleaved[idx * 2] * (1.0 - frac) + interleaved[next * 2] * frac;
            let r = interleaved[idx * 2 + 1] * (1.0 - frac) + interleaved[next * 2 + 1] * frac;
            out.push(l);
            out.push(r);
        }
        Some(out)
    }
}

/// Logical & optional real-time Guildmark regional music crossfade controller.
pub struct MusicController {
    pub active_track: Option<String>,
    pub previous_track: Option<String>,
    pub resolved_ogg_path: Option<String>,
    pub crossfade_progress: f32,
    pub crossfade_duration_secs: f32,
    pub track_switch_count: u64,
    #[cfg(feature = "audio")]
    audio: Option<backend::AudioHandle>,
}

impl Default for MusicController {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicController {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active_track: None,
            previous_track: None,
            resolved_ogg_path: None,
            crossfade_progress: 1.0,
            crossfade_duration_secs: DEFAULT_CROSSFADE_SECS,
            track_switch_count: 0,
            #[cfg(feature = "audio")]
            audio: backend::AudioHandle::try_start(),
        }
    }

    /// Requests a smooth equal-power crossfade to `music_key` (e.g. `Some("music.region.marsh")`).
    /// Returns `true` if the active track actually changed.
    pub fn request_track(
        &mut self,
        music_key: Option<&str>,
        fade_secs: f32,
        assets: Option<&Arc<GuildmarkAssets>>,
    ) -> bool {
        let next = music_key.map(ToOwned::to_owned);
        if next == self.active_track {
            return false;
        }
        self.previous_track = self.active_track.take();
        self.active_track = next;
        self.crossfade_progress = 0.0;
        self.crossfade_duration_secs = fade_secs.max(0.05);
        self.track_switch_count = self.track_switch_count.saturating_add(1);

        let resolved = self
            .active_track
            .as_deref()
            .and_then(|k| assets.and_then(|a| a.resolve_sound_ogg(k, 0).ok()));
        self.resolved_ogg_path = resolved
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());

        #[cfg(feature = "audio")]
        if let Some(ref handle) = self.audio {
            handle.crossfade_music(resolved, self.crossfade_duration_secs);
        }

        true
    }

    /// Plays a one-shot Guildmark UI/world SFX event (e.g. `"ui.discover"`).
    #[must_use]
    pub fn play_cue(
        &self,
        event_key: &str,
        volume: f32,
        assets: Option<&Arc<GuildmarkAssets>>,
    ) -> Option<String> {
        let path = assets?.resolve_sound_ogg(event_key, 0).ok()?;
        let label = path.to_string_lossy().into_owned();
        #[cfg(feature = "audio")]
        if let Some(ref handle) = self.audio {
            handle.play_sfx(path, volume);
        }
        #[cfg(not(feature = "audio"))]
        let _ = (volume, Path::new(&label));
        Some(label)
    }

    /// Advances logical crossfade state by `dt_secs`.
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 || self.crossfade_progress >= 1.0 {
            return;
        }
        self.crossfade_progress =
            (self.crossfade_progress + dt_secs / self.crossfade_duration_secs.max(0.05)).min(1.0);
        if self.crossfade_progress >= 1.0 {
            self.previous_track = None;
        }
    }

    /// Returns `(previous_gain, active_gain)` using constant-power sine/cosine curves (`p^2 + a^2 == 1`).
    #[inline]
    #[must_use]
    pub fn equal_power_gains(&self) -> (f32, f32) {
        let angle = self.crossfade_progress.clamp(0.0, 1.0) * FRAC_PI_2;
        (angle.cos(), angle.sin())
    }
}
