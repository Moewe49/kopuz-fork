use config::spoken::clamp_speed;
use config::{ReplayGainInfo, ReplayGainSettings};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub struct NowPlayingMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Duration,
    pub artwork: Option<String>,
    /// Gain values known for this track (tags / server); empty when unknown.
    pub replay_gain: ReplayGainInfo,
    /// True when the track plays as part of its album (drives ReplayGain "auto").
    pub album_context: bool,
}

/// Read the channel count out of an OpusHead block (RFC 7845 §5.1).
/// `extra_data` from a WebM/Matroska Opus track is exactly the OpusHead.
fn parse_opushead_channels(extra: &[u8]) -> Option<u8> {
    if extra.len() >= 10 && &extra[..8] == b"OpusHead" {
        Some(extra[9])
    } else {
        None
    }
}

#[cfg(target_arch = "wasm32")]
fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

fn apply_channel_mode_to_frame(frame: &mut [f32], mode: ChannelMode) {
    if frame.len() < 2 {
        return;
    }

    let left = frame[0];
    let right = frame[1];

    match mode {
        ChannelMode::Stereo => {}
        ChannelMode::Mono => {
            let mixed = (left + right) * 0.5;
            frame[0] = mixed;
            frame[1] = mixed;
            for sample in &mut frame[2..] {
                *sample = 0.0;
            }
        }
        ChannelMode::LeftOnly => {
            frame[0] = left;
            frame[1] = 0.0;
            for sample in &mut frame[2..] {
                *sample = 0.0;
            }
        }
        ChannelMode::RightOnly => {
            frame[0] = 0.0;
            frame[1] = right;
            for sample in &mut frame[2..] {
                *sample = 0.0;
            }
        }
        ChannelMode::SwapLeftRight => {
            frame[0] = right;
            frame[1] = left;
            for sample in &mut frame[2..] {
                *sample = 0.0;
            }
        }
    }
}

fn apply_channel_mode_in_place(samples: &mut [f32], channels: usize, mode: ChannelMode) {
    if matches!(mode, ChannelMode::Stereo) || channels < 2 {
        return;
    }

    for frame in samples.chunks_exact_mut(channels.max(1)) {
        apply_channel_mode_to_frame(frame, mode);
    }
}

#[cfg(target_arch = "wasm32")]
const WEB_EQ_BAND_FREQUENCIES: [f32; config::EQ_BAND_COUNT] = config::EQ_FREQUENCIES;
#[cfg(target_arch = "wasm32")]
const WEB_EQ_BAND_Q: [f32; config::EQ_BAND_COUNT] = [1.41; config::EQ_BAND_COUNT];

#[cfg(not(target_arch = "wasm32"))]
use crate::eq::Equalizer;
#[cfg(not(target_arch = "wasm32"))]
use crate::{output, systemint};
use config::{ChannelMode, EqualizerSettings};
#[cfg(not(target_arch = "wasm32"))]
use cpal::traits::{DeviceTrait, StreamTrait};
#[cfg(not(target_arch = "wasm32"))]
use rb::{RB, RbConsumer, RbInspector, RbProducer, SpscRb};
#[cfg(not(target_arch = "wasm32"))]
use crate::gapless::{BoundaryTracker, consumed_samples, samples_to_media_micros};
#[cfg(not(target_arch = "wasm32"))]
use crate::speed::Stretcher;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::audio::GenericAudioBufferRef;
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::codecs::registry::RegisterableAudioDecoder;
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::formats::probe::Hint;
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::io::MediaSourceStream;
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::meta::MetadataOptions;
#[cfg(not(target_arch = "wasm32"))]
use symphonia::core::units::Time;

#[cfg(not(target_arch = "wasm32"))]
struct PlaybackState {
    paused: bool,
    stopped: bool,
    volume: f32,
    seek_to: Option<Duration>,
    finished: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct CrossfadeState {
    total_frames: u64,
    progress_frames: u64,
}

/// The track queued behind the one that is playing, waiting for the decoder thread.
#[cfg(not(target_arch = "wasm32"))]
struct QueuedNext {
    source: Box<dyn symphonia::core::io::MediaSource>,
    hint: Hint,
    meta: NowPlayingMeta,
    /// Linear ReplayGain factor, kept current by `set_replay_gain` while queued.
    gain: f32,
}

/// Duration to keep when the same track's display info is refreshed: an unknown (zero)
/// refresh must not wipe a known length, or `seek` clamps every target to 0.
#[cfg(not(target_arch = "wasm32"))]
fn refreshed_duration(previous: Duration, refreshed: Duration) -> Duration {
    if refreshed.is_zero() {
        previous
    } else {
        refreshed
    }
}

/// Gapless state shared between [`Player`] and the decoder thread of one session.
///
/// The decoder thread chains the queued track into the same ring buffer at natural EOF
/// and records where it starts (`boundaries`); once playback has consumed that many
/// samples it commits the change (position, `now_playing`, `advanced`).
#[cfg(not(target_arch = "wasm32"))]
struct GaplessShared {
    next: Mutex<Option<QueuedNext>>,
    /// Track changes already written into the ring buffer but not yet played.
    boundaries: Mutex<BoundaryTracker<NowPlayingMeta>>,
    /// Committed track changes the controller has not picked up yet.
    advanced: AtomicUsize,
    /// The session was replaced or handed to a crossfade; the decoder must not touch
    /// the shared position / metadata any more.
    detached: AtomicBool,
}

/// Hands a seek to the decoder thread. Refused (`false`, `on_accept` not run) while a
/// chained track is pending; otherwise `seek_to` is set and `on_accept` runs (ring flush,
/// position) under the same state lock the decoder uses before chaining the next track,
/// so the seek can no longer be dropped by a concurrent chain.
#[cfg(not(target_arch = "wasm32"))]
fn request_seek(
    state: &Mutex<PlaybackState>,
    gapless: &GaplessShared,
    time: Duration,
    on_accept: impl FnOnce(),
) -> bool {
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    if gapless.boundaries_pending() > 0 {
        return false;
    }
    st.seek_to = Some(time);
    st.finished = false;
    on_accept();
    true
}

#[cfg(not(target_arch = "wasm32"))]
impl GaplessShared {
    fn new() -> Self {
        Self {
            next: Mutex::new(None),
            boundaries: Mutex::new(BoundaryTracker::new()),
            advanced: AtomicUsize::new(0),
            detached: AtomicBool::new(false),
        }
    }

    /// Drops the queued track; true when there was one.
    fn clear_next(&self) -> bool {
        self.next
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some()
    }

    fn is_detached(&self) -> bool {
        self.detached.load(Ordering::Acquire)
    }

    /// Cuts the session loose: nothing queued, nothing pending, no further commits.
    fn detach(&self) {
        self.detached.store(true, Ordering::Release);
        self.clear_next();
        // Taking the boundaries lock waits out a commit already in flight.
        self.boundaries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn boundaries_pending(&self) -> usize {
        self.boundaries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    fn has_pending(&self) -> bool {
        self.next
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
            || self.boundaries_pending() > 0
            || self.advanced.load(Ordering::Acquire) > 0
    }
}

/// State the audio callback reads; kept so the stream can be rebuilt on a new device.
#[cfg(not(target_arch = "wasm32"))]
struct StreamShared {
    active_state_handle: Arc<Mutex<Arc<Mutex<PlaybackState>>>>,
    position_micros: Arc<AtomicU64>,
    /// Speed (`f32` bits) of the audio currently in the ring: the callback turns played
    /// output time into media time with it. Only changes together with a ring flush.
    speed: Arc<AtomicU32>,
    equalizer: Arc<Mutex<Equalizer>>,
    channel_mode: Arc<Mutex<ChannelMode>>,
    active_consumer: Arc<Mutex<Option<Arc<Mutex<rb::Consumer<f32>>>>>>,
    fading_consumer: Arc<Mutex<Option<Arc<Mutex<rb::Consumer<f32>>>>>>,
    crossfade_state: Arc<Mutex<Option<CrossfadeState>>>,
    fading_session_state: Arc<Mutex<Option<Arc<Mutex<PlaybackState>>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn same_output_format(a: &cpal::StreamConfig, b: &cpal::StreamConfig) -> bool {
    a.channels == b.channels && a.sample_rate == b.sample_rate
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Player {
    state: Arc<Mutex<PlaybackState>>,
    active_state_handle: Arc<Mutex<Arc<Mutex<PlaybackState>>>>,
    stream_config: cpal::StreamConfig,
    _stream: Option<cpal::Stream>,
    stream_shared: StreamShared,
    /// Set by the cpal error callback of the current stream (device lost or switched).
    stream_broken: Arc<AtomicBool>,
    /// The output the user picked (cpal device id), or `None` to follow the system.
    wanted_output: Option<String>,
    /// Id of the device the current stream was opened on.
    opened_output: Option<String>,
    /// The stream runs in another format than its device (switched mid-track); the next
    /// track goes back to the native one.
    output_converted: bool,
    active_consumer: Arc<Mutex<Option<Arc<Mutex<rb::Consumer<f32>>>>>>,
    fading_consumer: Arc<Mutex<Option<Arc<Mutex<rb::Consumer<f32>>>>>>,
    crossfade_state: Arc<Mutex<Option<CrossfadeState>>>,
    ring_buf_consumer: Option<Arc<Mutex<rb::Consumer<f32>>>>,
    ring_buf: Option<Arc<SpscRb<f32>>>,
    decoder_handle: Option<std::thread::JoinHandle<()>>,
    fading_session_state: Arc<Mutex<Option<Arc<Mutex<PlaybackState>>>>>,
    fading_ring_buf: Option<Arc<SpscRb<f32>>>,
    fading_decoder_handle: Option<std::thread::JoinHandle<()>>,

    /// Shared with the decoder thread, which swaps it at a gapless track change.
    now_playing: Arc<Mutex<Option<NowPlayingMeta>>>,
    position_micros: Arc<AtomicU64>,
    /// Requested playback speed (clamped). It reaches the audio (`StreamShared::speed`
    /// and the decoder's stretcher) only together with a ring flush: a new session or a
    /// seek, so queued audio and position maths always agree.
    speed: f32,
    finish_callback: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    advanced_callback: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    /// The output stream was started and not paused since.
    output_running: AtomicBool,
    /// Gapless state of the active session (`None` while idle).
    gapless: Option<Arc<GaplessShared>>,

    position_thread_handle: Option<std::thread::JoinHandle<()>>,
    position_thread_stop: Arc<AtomicBool>,
    equalizer: Arc<Mutex<Equalizer>>,
    channel_mode: Arc<Mutex<ChannelMode>>,
    replay_gain_settings: ReplayGainSettings,
    /// Linear ReplayGain factor of the session the decoder thread currently feeds.
    current_gain: Option<Arc<AtomicU32>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Player {
    fn preferred_stream_config(
        supported_config: &cpal::SupportedStreamConfig,
    ) -> cpal::StreamConfig {
        let mut stream_config = supported_config.config();
        stream_config.buffer_size = match supported_config.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } => {
                // Android: larger buffer for stability under thermal throttling and when the
                // UI thread is busy (scroll, layout, image decode). ~46ms at 44.1kHz is the
                // sweet spot — low enough latency for media controls, big enough that the OS
                // scheduler doesn't drop frames.
                #[cfg(target_os = "android")]
                let target = 2048u32.clamp(*min, *max);
                #[cfg(not(target_os = "android"))]
                let target = 512u32.clamp(*min, *max);
                cpal::BufferSize::Fixed(target)
            }
            cpal::SupportedBufferSize::Unknown => cpal::BufferSize::Default,
        };
        stream_config
    }

    /// Placeholder format used while no output device exists; replaced when a stream is built.
    fn fallback_stream_config() -> cpal::StreamConfig {
        cpal::StreamConfig {
            channels: 2,
            sample_rate: 44_100,
            buffer_size: cpal::BufferSize::Default,
        }
    }

    fn play_output_stream(&self) {
        if let Some(stream) = &self._stream {
            let _ = stream.play();
            self.output_running.store(true, Ordering::Relaxed);
        }
    }

    fn pause_output_stream(&self) {
        if let Some(stream) = &self._stream {
            let _ = stream.pause();
            self.output_running.store(false, Ordering::Relaxed);
        }
    }

    fn build_stream(
        device: &cpal::Device,
        stream_config: &cpal::StreamConfig,
        shared: &StreamShared,
        stream_broken: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, String> {
        let channels = stream_config.channels as usize;
        let device_sample_rate = stream_config.sample_rate;
        let stream_active_state_handle = shared.active_state_handle.clone();
        let stream_position = shared.position_micros.clone();
        let stream_speed = shared.speed.clone();
        let stream_equalizer = shared.equalizer.clone();
        let stream_channel_mode = shared.channel_mode.clone();
        let stream_active_consumer = shared.active_consumer.clone();
        let stream_fading_consumer = shared.fading_consumer.clone();
        let stream_crossfade_state = shared.crossfade_state.clone();
        let stream_fading_session_state = shared.fading_session_state.clone();
        let error_flag = stream_broken;

        let stream = device
            .build_output_stream(
                stream_config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let active_state = stream_active_state_handle
                        .lock()
                        .map(|state| state.clone())
                        .unwrap_or_else(|e| e.into_inner().clone());
                    let st = active_state.lock().unwrap_or_else(|e| e.into_inner());
                    let volume = st.volume;
                    let paused = st.paused;
                    drop(st);

                    if paused {
                        for sample in data.iter_mut() {
                            *sample = 0.0;
                        }
                        return;
                    }

                    let active_consumer = stream_active_consumer
                        .lock()
                        .ok()
                        .and_then(|consumer| consumer.clone());
                    let fading_consumer = stream_fading_consumer
                        .lock()
                        .ok()
                        .and_then(|consumer| consumer.clone());

                    let (_active_read, read, fade_completed) = if fading_consumer.is_none() {
                        let active_read = if let Some(consumer) = active_consumer {
                            let cons = consumer.lock().unwrap_or_else(|e| e.into_inner());
                            cons.read(data).unwrap_or(0)
                        } else {
                            0
                        };
                        (active_read, active_read, false)
                    } else {
                        let mut active_samples = vec![0.0_f32; data.len()];
                        let mut fading_samples = vec![0.0_f32; data.len()];

                        let active_read = if let Some(consumer) = active_consumer {
                            let cons = consumer.lock().unwrap_or_else(|e| e.into_inner());
                            cons.read(&mut active_samples).unwrap_or(0)
                        } else {
                            0
                        };
                        let fading_read = if let Some(consumer) = fading_consumer {
                            let cons = consumer.lock().unwrap_or_else(|e| e.into_inner());
                            cons.read(&mut fading_samples).unwrap_or(0)
                        } else {
                            0
                        };

                        let read = active_read.max(fading_read);
                        let fade_completed = {
                            let mut fade = stream_crossfade_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if let Some(fade) = fade.as_mut() {
                                let frames = read / channels.max(1);
                                // The ramp only advances over frames the incoming track really
                                // delivered. While its decoder is still starting up the outgoing
                                // track keeps full gain instead of fading into silence.
                                let active_frames = active_read / channels.max(1);
                                if frames == 0 {
                                    false
                                } else {
                                    for frame_idx in 0..frames {
                                        let ramp_idx = frame_idx.min(active_frames);
                                        let progress = ((fade.progress_frames + ramp_idx as u64)
                                            .min(fade.total_frames))
                                            as f32
                                            / fade.total_frames.max(1) as f32;
                                        let fade_in_gain = progress.clamp(0.0, 1.0);
                                        let fade_out_gain = 1.0 - fade_in_gain;
                                        for ch in 0..channels {
                                            let index = frame_idx * channels + ch;
                                            let active =
                                                active_samples.get(index).copied().unwrap_or(0.0);
                                            let fading =
                                                fading_samples.get(index).copied().unwrap_or(0.0);
                                            data[index] =
                                                active * fade_in_gain + fading * fade_out_gain;
                                        }
                                    }
                                    fade.progress_frames =
                                        fade.progress_frames.saturating_add(active_frames as u64);
                                    // Outgoing track ran dry (it ended mid-fade): nothing left to fade.
                                    if fading_read == 0 || fade.progress_frames >= fade.total_frames
                                    {
                                        *fade = CrossfadeState {
                                            total_frames: fade.total_frames,
                                            progress_frames: fade.total_frames,
                                        };
                                        true
                                    } else {
                                        false
                                    }
                                }
                            } else {
                                if active_read > 0 {
                                    data[..active_read]
                                        .copy_from_slice(&active_samples[..active_read]);
                                }
                                false
                            }
                        };

                        (active_read, read, fade_completed)
                    };

                    if read > 0 {
                        if let Ok(mut eq) = stream_equalizer.lock() {
                            eq.process_in_place(&mut data[..read]);
                        }
                        let channel_mode = stream_channel_mode
                            .lock()
                            .map(|mode| *mode)
                            .unwrap_or(ChannelMode::Stereo);
                        apply_channel_mode_in_place(&mut data[..read], channels, channel_mode);
                    }

                    if fade_completed {
                        if let Ok(mut fading_consumer) = stream_fading_consumer.lock() {
                            *fading_consumer = None;
                        }
                        if let Ok(mut fade) = stream_crossfade_state.lock() {
                            *fade = None;
                        }
                        if let Ok(fading_state_guard) = stream_fading_session_state.lock()
                            && let Some(fading_state) = fading_state_guard.as_ref()
                        {
                            let mut st = fading_state.lock().unwrap_or_else(|e| e.into_inner());
                            st.stopped = true;
                            st.finished = true;
                        }
                    }

                    if channels > 0 && device_sample_rate > 0 {
                        // The ring holds output-time audio; the position is media time.
                        let speed = f32::from_bits(stream_speed.load(Ordering::Relaxed));
                        stream_position.fetch_add(
                            samples_to_media_micros(
                                read as u64,
                                channels,
                                device_sample_rate,
                                speed,
                            ),
                            Ordering::Relaxed,
                        );
                    }

                    for sample in data[..read].iter_mut() {
                        *sample *= volume;
                    }
                    for sample in data[read..].iter_mut() {
                        *sample = 0.0;
                    }
                },
                move |err| {
                    eprintln!("cpal stream error: {}", err);
                    // Device unplugged/switched: flag it so the next play()/resume rebuilds.
                    error_flag.store(true, Ordering::Release);
                },
                None,
            )
            .map_err(|e| format!("failed to build output stream: {e}"))?;

        // Not started here: callers start it once there is something to play. Some
        // backends run a stream from its creation on, so stop it explicitly.
        let _ = stream.pause();
        Ok(stream)
    }

    /// Makes sure a working output stream exists on the right device.
    ///
    /// `track_change == true` (a new track starts): also moves to the picked output when it
    /// came back, or to the new system default when that changed since the last track, and
    /// takes over that device's own format.
    ///
    /// `track_change == false` (mid-track resume or recovery): the running decoder is bound
    /// to the current format, so a replacement device is opened with exactly that format.
    fn ensure_output_stream(&mut self, track_change: bool) -> Result<(), String> {
        let usable = self._stream.is_some() && !self.stream_broken.load(Ordering::Acquire);
        if usable && !track_change {
            return Ok(());
        }
        // Already on the picked device: no need to ask the system anything.
        if usable && !self.output_converted
            && self.wanted_output.is_some()
            && self.wanted_output == self.opened_output
        {
            return Ok(());
        }
        let (device, id) = match output::pick_device(self.wanted_output.as_deref()) {
            Ok(picked) => picked,
            // The lookup failed but the running stream still works: keep playing on it.
            Err(_) if usable => return Ok(()),
            Err(e) => return Err(e),
        };
        if usable && !self.output_converted && id.is_some() && id == self.opened_output {
            return Ok(());
        }
        self.open_stream_on(&device, id, track_change || self._stream.is_none())
    }

    /// Opens a stream on `device` and makes it the current one. On an error the previous
    /// stream stays in place.
    ///
    /// Each stream gets its own "broken" flag so a dying old stream cannot poison the new
    /// one. With `own_format == false` the current format is kept and the system converts:
    /// WASAPI shared mode and the ALSA/PipeWire default do, others may refuse.
    fn open_stream_on(
        &mut self,
        device: &cpal::Device,
        id: Option<String>,
        own_format: bool,
    ) -> Result<(), String> {
        let supported = device
            .default_output_config()
            .map_err(|e| format!("no default output config: {e}"))?;
        let own = Self::preferred_stream_config(&supported);
        let converted = !own_format && !same_output_format(&own, &self.stream_config);
        let config = if !converted {
            own
        } else {
            cpal::StreamConfig {
                buffer_size: cpal::BufferSize::Default,
                ..self.stream_config.clone()
            }
        };
        let new_broken = Arc::new(AtomicBool::new(false));
        let stream = Self::build_stream(device, &config, &self.stream_shared, new_broken.clone())?;
        self.stream_config = config;
        self.stream_broken = new_broken;
        self.opened_output = id;
        self.output_converted = converted;
        self._stream = Some(stream);
        Ok(())
    }

    /// Picks the output device: a [`output::OutputDevice::id`], or `None` for the system
    /// default. A playing or paused track moves over at once and keeps its position; while
    /// idle the choice takes effect with the next track.
    ///
    /// A device that is not connected plays through the system default until a track starts
    /// after it came back. On an error the old output keeps playing and the choice is tried
    /// again with the next track.
    pub fn set_output_device(&mut self, wanted: Option<String>) -> Result<(), String> {
        if self.wanted_output == wanted {
            return Ok(());
        }
        self.wanted_output = wanted;
        if self._stream.is_none() {
            return Ok(());
        }
        let (device, id) = output::pick_device(self.wanted_output.as_deref())?;
        let broken = self.stream_broken.load(Ordering::Acquire);
        if !broken && id.is_some() && id == self.opened_output {
            return Ok(());
        }
        let was_running = self.output_running.load(Ordering::Relaxed);
        self.open_stream_on(&device, id, false)?;
        if was_running {
            self.play_output_stream();
        }
        Ok(())
    }

    pub fn new() -> Self {
        // Android initialises the JNI media session + classloader cache here; the desktop
        // platforms set up their system integration from the app entry point instead.
        #[cfg(target_os = "android")]
        systemint::init();

        // The output device is opened by the first `play()` (see `ensure_output_stream`),
        // not here: a stream running from app start kept the audio engine awake with
        // silence for as long as the app was open (~100 callbacks/s, and Windows does not
        // go to sleep), and on Android, where ExoPlayer plays, it was never used at all.
        let stream_config = Self::fallback_stream_config();
        let state = Arc::new(Mutex::new(PlaybackState {
            paused: false,
            stopped: false,
            volume: 1.0,
            seek_to: None,
            finished: false,
        }));
        let active_state_handle = Arc::new(Mutex::new(state.clone()));
        let position_micros = Arc::new(AtomicU64::new(0));
        let equalizer = Arc::new(Mutex::new(Equalizer::new(
            stream_config.sample_rate,
            stream_config.channels as usize,
        )));
        let channel_mode = Arc::new(Mutex::new(ChannelMode::Stereo));
        let active_consumer = Arc::new(Mutex::new(None::<Arc<Mutex<rb::Consumer<f32>>>>));
        let fading_consumer = Arc::new(Mutex::new(None::<Arc<Mutex<rb::Consumer<f32>>>>));
        let crossfade_state = Arc::new(Mutex::new(None::<CrossfadeState>));
        let fading_session_state = Arc::new(Mutex::new(None::<Arc<Mutex<PlaybackState>>>));

        let stream_shared = StreamShared {
            active_state_handle: active_state_handle.clone(),
            position_micros: position_micros.clone(),
            speed: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            equalizer: equalizer.clone(),
            channel_mode: channel_mode.clone(),
            active_consumer: active_consumer.clone(),
            fading_consumer: fading_consumer.clone(),
            crossfade_state: crossfade_state.clone(),
            fading_session_state: fading_session_state.clone(),
        };
        let stream_broken = Arc::new(AtomicBool::new(false));

        Self {
            state,
            active_state_handle,
            stream_config,
            _stream: None,
            stream_shared,
            stream_broken,
            wanted_output: None,
            opened_output: None,
            output_converted: false,
            active_consumer,
            fading_consumer,
            crossfade_state,
            ring_buf_consumer: None,
            ring_buf: None,
            decoder_handle: None,
            fading_session_state,
            fading_ring_buf: None,
            fading_decoder_handle: None,
            now_playing: Arc::new(Mutex::new(None)),
            position_micros,
            speed: 1.0,
            finish_callback: None,
            advanced_callback: None,
            output_running: AtomicBool::new(false),
            gapless: None,
            position_thread_handle: None,
            position_thread_stop: Arc::default(),
            equalizer,
            channel_mode,
            replay_gain_settings: ReplayGainSettings::default(),
            current_gain: None,
        }
    }

    /// Fresh gain cell for a new decoder session, remembered so settings changes
    /// can retarget the live session.
    fn new_gain_session(&mut self, meta: &NowPlayingMeta) -> Arc<AtomicU32> {
        let gain = self
            .replay_gain_settings
            .linear_gain(meta.replay_gain, meta.album_context);
        let cell = Arc::new(AtomicU32::new(gain.to_bits()));
        self.current_gain = Some(cell.clone());
        cell
    }

    /// Register a callback that fires whenever a track finishes playing naturally
    /// (e.g. EOF or decode error) but NOT when playback is explicitly stopped.
    /// Use this to trigger auto-skip from a background thread without depending
    /// on the Dioxus event loop being active.
    pub fn set_finish_callback(&mut self, f: impl Fn() + Send + Sync + 'static) {
        self.finish_callback = Some(Arc::new(f));
    }

    /// Register a callback that fires (from the decoder thread) when playback crosses
    /// into a track that was chained gaplessly via [`Player::queue_next`]. The finish
    /// callback does NOT fire for such a transition. Like the finish callback it should
    /// only wake the controller; pick the change up with [`Player::take_track_advanced`].
    pub fn set_track_advanced_callback(&mut self, f: impl Fn() + Send + Sync + 'static) {
        self.advanced_callback = Some(Arc::new(f));
    }

    /// Ring buffer length between the decoder thread and the audio callback.
    /// - Desktop: 2s — plenty of headroom for big seeks and metadata stalls.
    /// - Android: 1s — smaller heap footprint matters on phones with 2-3GB RAM,
    ///   and a smaller buffer recovers from underruns faster.
    #[cfg(target_os = "android")]
    const RING_BUF_SECONDS: usize = 1;
    #[cfg(not(target_os = "android"))]
    const RING_BUF_SECONDS: usize = 2;

    pub fn play(
        &mut self,
        source: Box<dyn symphonia::core::io::MediaSource>,
        meta: NowPlayingMeta,
        hint: Hint,
    ) -> Result<(), String> {
        self.cleanup_finished_fading_session();
        self.stop_playback_session();
        self.ensure_output_stream(true)?;

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.paused = false;
            st.stopped = false;
            st.seek_to = None;
            st.finished = false;
        }
        if let Ok(mut active_state_handle) = self.active_state_handle.lock() {
            *active_state_handle = self.state.clone();
        }
        self.apply_speed_to_audio();
        self.position_micros.store(0, Ordering::SeqCst);

        let channels = self.stream_config.channels as usize;
        let device_sample_rate = self.stream_config.sample_rate;

        // Ring buffer between the decoder thread and the audio callback (see RING_BUF_SECONDS).
        let ring_buf_size = device_sample_rate as usize * channels * Self::RING_BUF_SECONDS;
        let ring_buf = Arc::new(SpscRb::new(ring_buf_size));
        let (producer, consumer) = (ring_buf.producer(), ring_buf.consumer());
        let consumer = Arc::new(Mutex::new(consumer));
        self.ring_buf_consumer = Some(consumer.clone());
        self.ring_buf = Some(ring_buf.clone());
        if let Ok(mut active_consumer) = self.active_consumer.lock() {
            *active_consumer = Some(consumer);
        }

        self.start_position_thread();

        let gain = self.new_gain_session(&meta);
        let ctx = self.new_decoder_ctx(self.state.clone(), ring_buf, gain);

        if let Ok(mut eq) = self.equalizer.lock() {
            eq.update_output_format(device_sample_rate, channels);
        }

        let handle = std::thread::spawn(move || {
            Self::decoder_thread(source, hint, producer, ctx);
        });
        self.decoder_handle = Some(handle);

        self.set_now_playing(Some(meta));
        self.play_output_stream();

        self.update_now_playing_system();

        Ok(())
    }

    pub fn crossfade_to(
        &mut self,
        source: Box<dyn symphonia::core::io::MediaSource>,
        meta: NowPlayingMeta,
        hint: Hint,
        duration: Duration,
    ) -> Result<(), String> {
        self.cleanup_finished_fading_session();
        // A queued gapless track must not chain into the session that is about to fade.
        let _ = self.clear_queued_next();

        if duration.is_zero()
            || self.ring_buf_consumer.is_none()
            || self.decoder_handle.is_none()
            || self._stream.is_none()
            || self.stream_broken.load(Ordering::Acquire)
        {
            return self.play(source, meta, hint);
        }

        self.stop_fading_session();

        let previous_volume = { self.state.lock().unwrap_or_else(|e| e.into_inner()).volume };
        let old_state = self.state.clone();
        if let Some(old_gapless) = self.gapless.take() {
            old_gapless.detach();
        }
        let old_consumer = self.ring_buf_consumer.take();
        let old_ring_buf = self.ring_buf.take();
        let old_decoder_handle = self.decoder_handle.take();

        if let Ok(mut fading_state) = self.fading_session_state.lock() {
            *fading_state = Some(old_state);
        }
        self.fading_ring_buf = old_ring_buf;
        self.fading_decoder_handle = old_decoder_handle;

        let new_state = Arc::new(Mutex::new(PlaybackState {
            paused: false,
            stopped: false,
            volume: previous_volume,
            seek_to: None,
            finished: false,
        }));
        self.state = new_state.clone();
        if let Ok(mut active_state_handle) = self.active_state_handle.lock() {
            *active_state_handle = new_state.clone();
        }
        self.apply_speed_to_audio();
        self.position_micros.store(0, Ordering::SeqCst);

        let channels = self.stream_config.channels as usize;
        let device_sample_rate = self.stream_config.sample_rate;
        // Ring buffer between the decoder thread and the audio callback (see RING_BUF_SECONDS).
        let ring_buf_size = device_sample_rate as usize * channels * Self::RING_BUF_SECONDS;
        let ring_buf = Arc::new(SpscRb::new(ring_buf_size));
        let (producer, consumer) = (ring_buf.producer(), ring_buf.consumer());
        let consumer = Arc::new(Mutex::new(consumer));
        self.ring_buf_consumer = Some(consumer.clone());
        self.ring_buf = Some(ring_buf.clone());
        // The ramp must exist before the callback can see two consumers; otherwise it plays
        // only the still empty incoming ring and the outgoing track drops out for a moment.
        if let Ok(mut fade) = self.crossfade_state.lock() {
            let total_frames = (duration.as_secs_f64() * device_sample_rate as f64).round() as u64;
            *fade = Some(CrossfadeState {
                total_frames: total_frames.max(1),
                progress_frames: 0,
            });
        }
        // Swap both consumers under both locks (callback order: active, then fading).
        {
            let mut active = self
                .active_consumer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut fading = self
                .fading_consumer
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *fading = old_consumer;
            *active = Some(consumer);
        }

        self.start_position_thread();

        let gain = self.new_gain_session(&meta);
        let ctx = self.new_decoder_ctx(new_state, ring_buf, gain);
        if let Ok(mut eq) = self.equalizer.lock() {
            eq.update_output_format(device_sample_rate, channels);
        }

        let handle = std::thread::spawn(move || {
            Self::decoder_thread(source, hint, producer, ctx);
        });
        self.decoder_handle = Some(handle);
        self.set_now_playing(Some(meta));
        self.play_output_stream();
        self.update_now_playing_system();

        Ok(())
    }

    fn start_position_thread(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.position_thread_stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.position_thread_handle.take() {
                let _ = handle.join();
            }

            let stop = Arc::new(AtomicBool::new(false));
            self.position_thread_stop = stop.clone();
            let pos = self.position_micros.clone();
            let state = self.state.clone();

            let handle = std::thread::spawn(move || {
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let st = state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.finished {
                        break;
                    }
                    let paused = st.paused;
                    drop(st);
                    if !paused {
                        let micros = pos.load(std::sync::atomic::Ordering::Relaxed);
                        systemint::update_position(micros as f64 / 1_000_000.0);
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
            self.position_thread_handle = Some(handle);
        }
    }

    fn cleanup_finished_fading_session(&mut self) {
        let should_cleanup = self
            .fading_decoder_handle
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished);

        let fade_active = self
            .crossfade_state
            .lock()
            .map(|fade| fade.is_some())
            .unwrap_or(false);

        if should_cleanup && !fade_active {
            if let Some(handle) = self.fading_decoder_handle.take() {
                let _ = handle.join();
            }
            self.fading_ring_buf = None;
            if let Ok(mut fading_state) = self.fading_session_state.lock() {
                *fading_state = None;
            }
        }
    }

    fn spawn_cleanup(
        decoder_handle: Option<std::thread::JoinHandle<()>>,
        ring_buf: Option<Arc<SpscRb<f32>>>,
        position_handle: Option<std::thread::JoinHandle<()>>,
    ) {
        if decoder_handle.is_none() && ring_buf.is_none() && position_handle.is_none() {
            return;
        }

        std::thread::spawn(move || {
            if let Some(handle) = decoder_handle {
                let _ = handle.join();
            }
            drop(ring_buf);
            if let Some(handle) = position_handle {
                let _ = handle.join();
            }
        });
    }

    fn stop_fading_session(&mut self) {
        if let Ok(fading_state) = self.fading_session_state.lock()
            && let Some(state) = fading_state.as_ref()
        {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            st.stopped = true;
            st.finished = true;
        }
        if let Ok(mut fade) = self.crossfade_state.lock() {
            *fade = None;
        }
        if let Ok(mut fading_consumer) = self.fading_consumer.lock() {
            *fading_consumer = None;
        }
        let fading_decoder_handle = self.fading_decoder_handle.take();
        wake_decoder(fading_decoder_handle.as_ref());
        let fading_ring_buf = self.fading_ring_buf.take();
        if let Ok(mut fading_state) = self.fading_session_state.lock() {
            *fading_state = None;
        }
        Self::spawn_cleanup(fading_decoder_handle, fading_ring_buf, None);
    }

    /// Context for a new decoder session; also creates the session's gapless state.
    fn new_decoder_ctx(
        &mut self,
        state: Arc<Mutex<PlaybackState>>,
        ring: Arc<SpscRb<f32>>,
        replay_gain: Arc<AtomicU32>,
    ) -> DecoderCtx {
        let gapless = Arc::new(GaplessShared::new());
        self.gapless = Some(gapless.clone());
        DecoderCtx {
            state,
            target_channels: self.stream_config.channels as usize,
            target_sample_rate: self.stream_config.sample_rate,
            finish_cb: self.finish_callback.clone(),
            advanced_cb: self.advanced_callback.clone(),
            replay_gain,
            gapless,
            ring,
            position_micros: self.position_micros.clone(),
            speed: self.stream_shared.speed.clone(),
            now_playing: self.now_playing.clone(),
        }
    }

    /// Makes the requested speed the one the audio callback and the next decoder session
    /// use. Call it only when the ring is empty or being flushed.
    fn apply_speed_to_audio(&self) {
        self.stream_shared
            .speed
            .store(self.speed.to_bits(), Ordering::Relaxed);
    }

    /// Requested playback speed, 0.5..=3.0 (1.0 = normal).
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Sets the playback speed (clamped to 0.5..=3.0, pitch preserved). Speed 1.0 is a
    /// bit-exact passthrough. The current track continues at the same MEDIA position:
    /// the change re-anchors like a seek (the ring is flushed, so a short break is
    /// audible). Without a running session, or while a gapless change is pending, the
    /// new speed takes effect at the next `play`/`seek`. Following tracks use the speed
    /// set here.
    pub fn set_speed(&mut self, speed: f32) {
        let speed = clamp_speed(speed);
        if speed == self.speed {
            return;
        }
        let anchor = self.get_position();
        self.speed = speed;
        #[cfg(not(target_os = "android"))]
        self.schedule_seek(anchor, false);
        #[cfg(target_os = "android")]
        let _ = anchor;
    }

    fn set_now_playing(&self, meta: Option<NowPlayingMeta>) {
        *self.now_playing.lock().unwrap_or_else(|e| e.into_inner()) = meta;
    }

    /// Queue `source` to start the moment the current track ends, with no gap: the
    /// decoder thread opens it at natural EOF and keeps writing into the same ring
    /// buffer. Replaces a previously queued track. The finish callback does not fire for
    /// this transition; [`Player::set_track_advanced_callback`] does instead.
    ///
    /// Fails when nothing is playing (or the session already reached its end).
    pub fn queue_next(
        &self,
        source: Box<dyn symphonia::core::io::MediaSource>,
        meta: NowPlayingMeta,
        hint: Hint,
    ) -> Result<(), String> {
        let gapless = self
            .gapless
            .clone()
            .ok_or_else(|| "no active playback session".to_string())?;
        let alive = self
            .decoder_handle
            .as_ref()
            .is_some_and(|h| !h.is_finished())
            && !self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finished;
        if !alive || gapless.is_detached() {
            return Err("playback session already ended".to_string());
        }
        let gain = self
            .replay_gain_settings
            .linear_gain(meta.replay_gain, meta.album_context);
        *gapless.next.lock().unwrap_or_else(|e| e.into_inner()) = Some(QueuedNext {
            source,
            hint,
            meta,
            gain,
        });
        Ok(())
    }

    /// Drops a track queued with [`Player::queue_next`] that the decoder has not opened
    /// yet; returns whether there was one. Once the decoder chained it (up to ~2 s
    /// before it becomes audible) it can no longer be retracted.
    pub fn clear_queued_next(&self) -> bool {
        self.gapless.as_ref().is_some_and(|g| g.clear_next())
    }

    /// True while a gapless transition is pending: a track is queued, chained but not
    /// yet audible, or committed but not yet picked up by [`Player::take_track_advanced`].
    pub fn has_queued_next(&self) -> bool {
        let finished = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finished;
        !finished && self.gapless.as_ref().is_some_and(|g| g.has_pending())
    }

    /// Number of gapless track changes since the last call (normally 0 or 1). On a
    /// change it also refreshes the system media info for the new track.
    pub fn take_track_advanced(&self) -> usize {
        let Some(gapless) = &self.gapless else {
            return 0;
        };
        let advanced = gapless.advanced.swap(0, Ordering::AcqRel);
        if advanced > 0 {
            self.update_now_playing_system();
        }
        advanced
    }

    /// ReplayGain inputs of the track the decoder is writing right now: the newest
    /// chained track while a transition is pending, else the playing one.
    fn decoding_gain_inputs(&self) -> Option<(ReplayGainInfo, bool)> {
        if let Some(gapless) = &self.gapless {
            let boundaries = gapless.boundaries.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(newest) = boundaries.newest() {
                return Some((newest.replay_gain, newest.album_context));
            }
        }
        self.now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|m| (m.replay_gain, m.album_context))
    }

    fn decoder_thread(
        source: Box<dyn symphonia::core::io::MediaSource>,
        hint: Hint,
        producer: rb::Producer<f32>,
        ctx: DecoderCtx,
    ) {
        DecoderRun {
            ctx,
            producer,
            written: 0,
        }
        .run(source, hint);
    }

    fn audio_buf_to_f32_interleaved(
        buf: &GenericAudioBufferRef,
        target_channels: usize,
        source_sample_rate: u32,
        target_sample_rate: u32,
    ) -> Vec<f32> {
        let src_chans = buf.num_planes().max(1);
        let mut interleaved: Vec<f32> = Vec::with_capacity(buf.frames() * src_chans);
        buf.copy_to_vec_interleaved(&mut interleaved);

        let interleaved = if src_chans != target_channels {
            Self::convert_channels(&interleaved, src_chans, target_channels)
        } else {
            interleaved
        };

        if source_sample_rate != target_sample_rate {
            Self::resample(
                &interleaved,
                target_channels,
                source_sample_rate,
                target_sample_rate,
            )
        } else {
            interleaved
        }
    }

    fn convert_channels(samples: &[f32], src_channels: usize, dst_channels: usize) -> Vec<f32> {
        let frames = samples.len() / src_channels;
        let mut out = Vec::with_capacity(frames * dst_channels);

        for frame in 0..frames {
            let src_offset = frame * src_channels;
            for ch in 0..dst_channels {
                if ch < src_channels {
                    out.push(samples[src_offset + ch]);
                } else if src_channels == 1 {
                    // Mono to multi: duplicate
                    out.push(samples[src_offset]);
                } else {
                    out.push(0.0);
                }
            }
        }
        out
    }

    fn resample(samples: &[f32], channels: usize, src_rate: u32, dst_rate: u32) -> Vec<f32> {
        if channels == 0 || src_rate == 0 || dst_rate == 0 {
            return samples.to_vec();
        }
        let src_frames = samples.len() / channels;
        let ratio = dst_rate as f64 / src_rate as f64;
        if ratio.is_nan() || ratio.is_infinite() {
            return samples.to_vec();
        }
        let dst_frames = (src_frames as f64 * ratio).ceil() as usize;
        let mut out = Vec::with_capacity(dst_frames * channels);

        for i in 0..dst_frames {
            let src_pos = i as f64 / ratio;
            let src_idx = src_pos.floor() as usize;
            let frac = src_pos - src_idx as f64;

            for ch in 0..channels {
                let s0 = if src_idx < src_frames {
                    samples[src_idx * channels + ch]
                } else {
                    0.0
                };
                let s1 = if src_idx + 1 < src_frames {
                    samples[(src_idx + 1) * channels + ch]
                } else {
                    s0
                };
                out.push(s0 + (s1 - s0) * frac as f32);
            }
        }
        out
    }

    pub fn pause(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.paused {
            st.paused = true;
            drop(st);
            self.pause_output_stream();

            self.update_now_playing_system();
        }
    }

    /// Rebuilds the output stream mid-track when the OS invalidated it
    /// (sleep/resume, device switch). Without this a dead stream stops
    /// draining the ring buffer, the track never "completes" and nothing
    /// auto-advances until a new `play()` rebuilds it. Returns `true` when a
    /// rebuild was attempted and succeeded.
    pub fn recover_output_if_broken(&mut self) -> bool {
        if !self.stream_broken.load(Ordering::Acquire) {
            return false;
        }
        let paused = self.state.lock().unwrap_or_else(|e| e.into_inner()).paused;
        if paused {
            return false;
        }
        match self.ensure_output_stream(false) {
            Ok(()) => {
                self.play_output_stream();
                true
            }
            Err(e) => {
                eprintln!("cannot recover audio output: {e}");
                false
            }
        }
    }

    pub fn play_resume(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.paused {
            st.paused = false;
            drop(st);
            if let Err(e) = self.ensure_output_stream(false) {
                eprintln!("cannot recover audio output: {e}");
            }
            self.play_output_stream();
            wake_decoder(self.decoder_handle.as_ref());

            self.update_now_playing_system();
        }
    }

    /// Silences the output device while nothing plays (track failed to load, end of the
    /// queue). Cheap to call repeatedly; the next `play()` / resume starts it again.
    pub fn suspend_idle_output(&self) {
        let idle = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.paused || st.stopped
        };
        if idle && self.output_running.load(Ordering::Relaxed) {
            self.pause_output_stream();
        }
    }

    /// Seeks the current track. `true` when the seek was accepted; `false` when it was
    /// refused (nothing was flushed, the position is unchanged) and callers must not
    /// update their own position display.
    pub fn seek(&mut self, time: Duration) -> bool {
        // Android: seek the native ExoPlayer, not the idle cpal stream.
        #[cfg(target_os = "android")]
        {
            systemint::exo_seek(time.as_millis() as i64);
            true
        }
        #[cfg(not(target_os = "android"))]
        self.seek_local(time)
    }

    #[cfg(not(target_os = "android"))]
    fn seek_local(&mut self, time: Duration) -> bool {
        self.schedule_seek(time, true)
    }

    /// Flushes the ring and asks the decoder to continue at `time` (media time) with the
    /// requested speed. `end_guard` keeps user seeks 2 s away from the end; a speed
    /// change re-anchors at the exact position. Returns whether the seek was accepted.
    #[cfg(not(target_os = "android"))]
    fn schedule_seek(&mut self, time: Duration, end_guard: bool) -> bool {
        const END_GUARD: Duration = Duration::from_millis(2000);
        let duration = self
            .now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|meta| meta.duration);
        let time = match duration {
            Some(duration) if end_guard && duration > END_GUARD => time.min(duration - END_GUARD),
            Some(_) if end_guard => Duration::ZERO,
            _ => time,
        };

        // The decoder thread has already returned (natural end / fatal error): nothing
        // would ever consume `seek_to` or set `finished` again, and clearing `finished`
        // here would leave the player looking busy forever and block auto-advance.
        if self
            .decoder_handle
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
        {
            return false;
        }

        // Accept or refuse atomically against the decoder's gapless chaining: the ring is
        // flushed and the position set only once the seek is guaranteed to be applied
        // (a seek aimed at the old track must never land in an already chained one).
        let accepted = match &self.gapless {
            Some(gapless) => request_seek(&self.state, gapless, time, || {
                // Speed and flush belong together: everything decoded after the seek is
                // stretched with, and credited at, the requested speed.
                self.apply_speed_to_audio();
                self.position_micros
                    .store(time.as_micros() as u64, Ordering::Relaxed);
                if let Some(cons) = &self.ring_buf_consumer
                    && let Ok(cons) = cons.lock()
                {
                    let mut dummy = [0.0f32; 2048];
                    while cons.read(&mut dummy).unwrap_or(0) > 0 {}
                }
            }),
            None => false,
        };
        if !accepted {
            return false;
        }
        wake_decoder(self.decoder_handle.as_ref());
        // Seeking flushes the ring; a queued next track is re-queued by the controller
        // once the new position is close to the end again.
        let _ = self.clear_queued_next();
        self.stop_fading_session();
        self.update_now_playing_system();
        true
    }

    pub fn is_empty(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.finished
    }

    pub fn is_playback_complete(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.finished {
            return false;
        }
        if let Some(rb) = &self.ring_buf {
            return rb.is_empty();
        }
        true
    }

    pub fn is_paused(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.paused
    }

    pub fn can_resume(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !st.stopped && !st.finished && self._stream.is_some()
    }

    pub fn stop(&mut self) {
        self.stop_internal();
        self.set_now_playing(None);
        // Tear down the Android foreground service + media notification so the OS can
        // reclaim the process; otherwise the dismissed-notification state lingers.
        #[cfg(target_os = "android")]
        systemint::stop_session();
    }

    pub fn stop_for_transition(&mut self) {
        self.stop_playback_session();
        self.position_micros.store(0, Ordering::SeqCst);
    }

    fn stop_internal(&mut self) {
        self.pause_output_stream();
        self.stop_playback_session();
        self.position_micros.store(0, Ordering::SeqCst);
    }

    fn stop_playback_session(&mut self) {
        self.position_thread_stop.store(true, Ordering::Relaxed);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.stopped = true;
            st.paused = false;
            st.seek_to = None;
            st.finished = true;
        }

        if let Ok(mut active_consumer) = self.active_consumer.lock() {
            *active_consumer = None;
        }
        self.ring_buf_consumer = None;
        if let Some(gapless) = self.gapless.take() {
            gapless.detach();
        }
        let ring_buf = self.ring_buf.take();
        let decoder_handle = self.decoder_handle.take();
        wake_decoder(decoder_handle.as_ref());
        let position_handle = self.position_thread_handle.take();

        self.stop_fading_session();
        Self::spawn_cleanup(decoder_handle, ring_buf, position_handle);
    }

    pub fn set_volume(&mut self, volume: f32) {
        let gain = volume.clamp(0.0, 1.0).powi(3);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.volume = gain;
    }

    pub fn set_channel_mode(&mut self, mode: ChannelMode) {
        if let Ok(mut channel_mode) = self.channel_mode.lock() {
            *channel_mode = mode;
        }
    }

    pub fn set_equalizer(&mut self, settings: EqualizerSettings) {
        if let Ok(mut eq) = self.equalizer.lock() {
            eq.set_settings(settings);
        }
    }

    pub fn set_replay_gain(&mut self, settings: ReplayGainSettings) {
        self.replay_gain_settings = settings;
        if let Some(gapless) = &self.gapless
            && let Some(queued) = gapless
                .next
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
        {
            queued.gain = settings.linear_gain(queued.meta.replay_gain, queued.meta.album_context);
        }
        if let (Some(cell), Some((info, album_context))) =
            (&self.current_gain, self.decoding_gain_inputs())
        {
            let gain = settings.linear_gain(info, album_context);
            cell.store(gain.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn update_metadata(&mut self, mut meta: NowPlayingMeta) {
        // Same track, refreshed display info: keep the gain inputs of the live session.
        if let Some(prev) = self
            .now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            meta.replay_gain = prev.replay_gain;
            meta.album_context = prev.album_context;
            meta.duration = refreshed_duration(prev.duration, meta.duration);
        }
        self.set_now_playing(Some(meta));
        self.update_now_playing_system();
    }

    fn update_now_playing_system(&self) {
        #[cfg(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows",
            target_os = "android"
        ))]
        {
            // Position and play state first: both take their own locks.
            let position = self.get_position().as_secs_f64();
            let playing = !self.is_paused();
            let now_playing = self.now_playing.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(meta) = now_playing.as_ref() {
                systemint::update_now_playing(
                    &meta.title,
                    &meta.artist,
                    &meta.album,
                    meta.duration.as_secs_f64(),
                    position,
                    playing,
                    meta.artwork.as_deref(),
                );
            }
        }
    }

    pub fn get_position(&self) -> Duration {
        let raw = Duration::from_micros(self.position_micros.load(Ordering::Relaxed));

        let duration = self
            .now_playing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|meta| meta.duration);
        match duration {
            Some(duration) if duration > Duration::ZERO && raw > duration => duration,
            _ => raw,
        }
    }
}

/// Everything the decoder thread needs besides the source and the ring producer.
#[cfg(not(target_arch = "wasm32"))]
struct DecoderCtx {
    state: Arc<Mutex<PlaybackState>>,
    target_channels: usize,
    target_sample_rate: u32,
    finish_cb: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    advanced_cb: Option<Arc<dyn Fn() + Send + Sync + 'static>>,
    /// Linear ReplayGain of the track being decoded (swapped at a gapless change).
    replay_gain: Arc<AtomicU32>,
    gapless: Arc<GaplessShared>,
    /// Same ring the audio callback drains; only inspected, to count consumed samples.
    ring: Arc<SpscRb<f32>>,
    position_micros: Arc<AtomicU64>,
    /// Speed (`f32` bits) the audio in the ring was stretched with; see `StreamShared::speed`.
    speed: Arc<AtomicU32>,
    now_playing: Arc<Mutex<Option<NowPlayingMeta>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl DecoderCtx {
    fn live_speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }
}

/// The speed stage of one decoder session: absent from the path at speed 1.0
/// (samples go to the ring untouched), a WSOLA stretcher otherwise.
#[cfg(not(target_arch = "wasm32"))]
struct SpeedStage {
    stretcher: Stretcher,
    /// Stretched output, reused between packets.
    out: Vec<f32>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SpeedStage {
    fn new(channels: usize, sample_rate: u32, speed: f32) -> Self {
        let mut stretcher = Stretcher::new(channels, sample_rate);
        stretcher.set_speed(speed);
        Self {
            stretcher,
            out: Vec::new(),
        }
    }

    /// After a seek: buffered audio belongs to the old position; continue at `speed`.
    fn restart(&mut self, speed: f32) {
        self.stretcher.reset();
        self.stretcher.set_speed(speed);
    }
}

/// One opened track: demuxer plus decoder.
#[cfg(not(target_arch = "wasm32"))]
struct TrackDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    source_sample_rate: u32,
}

#[cfg(not(target_arch = "wasm32"))]
enum Chain {
    Next(TrackDecoder),
    /// Nothing queued / failed to open: finish the normal way.
    None,
    /// A seek for the current track is pending; do not chain.
    SeekPending,
}

#[cfg(not(target_arch = "wasm32"))]
enum TrackEnd {
    /// The demuxer ran out of packets (natural end of the track).
    Eof,
    /// Unrecoverable demux/decode error.
    Failed,
    /// Playback was stopped; the session is being torn down.
    Stopped,
}

/// Probes `source` and builds the decoder for its first audio track.
///
/// Encoder delay / padding trimming (LAME header, Opus pre-skip, Vorbis) is symphonia's
/// `AudioDecoderOptions::gapless`; it is on by default but set explicitly because
/// gapless playback depends on it.
#[cfg(not(target_arch = "wasm32"))]
fn open_track(
    source: Box<dyn symphonia::core::io::MediaSource>,
    hint: Hint,
    target_sample_rate: u32,
) -> Result<TrackDecoder, String> {
    let mss = MediaSourceStream::new(source, Default::default());
    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| format!("symphonia probe error: {e}"))?;

    let (track_id, mut audio_params) = format
        .tracks()
        .iter()
        .find_map(|t| {
            let params = t.codec_params.as_ref()?.audio()?;
            Some((t.id, params.clone()))
        })
        .ok_or_else(|| "no supported audio tracks found".to_string())?;

    // YouTube Music WebM/Opus streams reach the codec layer with
    // channels empty — symphonia's matroska demuxer doesn't always
    // propagate it, and both the built-in Opus decoder and the
    // libopus adapter then bail with "channels required." Parse
    // OpusHead from extra_data, or fall back to stereo at 48 kHz.
    if audio_params.channels.is_none() {
        let ch = audio_params
            .extra_data
            .as_deref()
            .and_then(parse_opushead_channels)
            .unwrap_or(2);
        audio_params.channels = Some(symphonia::core::audio::Channels::Discrete(ch as u16));
        if audio_params.sample_rate.is_none() {
            audio_params.sample_rate = Some(48_000);
        }
    }
    let source_sample_rate = audio_params.sample_rate.unwrap_or(target_sample_rate);

    let options = AudioDecoderOptions::default().gapless(true);
    let decoder: Box<dyn AudioDecoder> = match symphonia::default::get_codecs()
        .make_audio_decoder(&audio_params, &options)
    {
        Ok(d) => d,
        Err(_) => symphonia_adapter_libopus::OpusDecoder::try_registry_new(&audio_params, &options)
            .map_err(|e| format!("symphonia codec error: {e}"))?,
    };

    Ok(TrackDecoder {
        format,
        decoder,
        track_id,
        source_sample_rate,
    })
}

/// Upper bound for the decoder thread's sleep while playback is paused. Resume, seek and
/// stop unpark it right away ([`wake_decoder`]); this only covers a missed wake-up.
#[cfg(not(target_arch = "wasm32"))]
const PAUSED_WAIT: Duration = Duration::from_secs(1);

/// How long the decoder thread waits before it looks at the full ring buffer again.
///
/// The ring holds 1-2 s of audio, so topping it up ten times a second is plenty (it used
/// to be polled every 5 ms, also while paused). Only a pending gapless track change needs
/// the fine step: that is what switches the title at the boundary.
#[cfg(not(target_arch = "wasm32"))]
fn full_ring_wait(paused: bool, boundary_pending: bool) -> Duration {
    if paused {
        PAUSED_WAIT
    } else if boundary_pending {
        Duration::from_millis(5)
    } else {
        Duration::from_millis(100)
    }
}

/// Ends the decoder thread's current wait so it reacts to a changed `PlaybackState`.
#[cfg(not(target_arch = "wasm32"))]
fn wake_decoder(handle: Option<&std::thread::JoinHandle<()>>) {
    if let Some(handle) = handle {
        handle.thread().unpark();
    }
}

/// The decoder thread's loop: decodes the first track and any chained gaplessly behind it
/// into one ring buffer.
#[cfg(not(target_arch = "wasm32"))]
struct DecoderRun {
    ctx: DecoderCtx,
    producer: rb::Producer<f32>,
    /// Samples written into the ring since the session started (see `gapless`).
    written: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl DecoderRun {
    fn run(&mut self, source: Box<dyn symphonia::core::io::MediaSource>, hint: Hint) {
        let mut track = match open_track(source, hint, self.ctx.target_sample_rate) {
            Ok(track) => track,
            Err(e) => {
                eprintln!("{e}");
                self.finish_natural();
                return;
            }
        };

        let mut stage = SpeedStage::new(
            self.ctx.target_channels,
            self.ctx.target_sample_rate,
            self.ctx.live_speed(),
        );
        // Only the session's first track may skip leading silence: a chained
        // track's position is reset at its boundary, and a seek turns it off.
        let mut trim_leading = true;
        loop {
            let end = self.play_track(&mut track, &mut stage, trim_leading);
            trim_leading = false;
            match end {
                TrackEnd::Stopped => return,
                TrackEnd::Failed => {
                    if self.drain_boundaries() {
                        self.finish_natural();
                    }
                    return;
                }
                TrackEnd::Eof => {
                    // The stretcher still holds the end of this track: it goes into the
                    // ring BEFORE the next track's boundary is recorded. Not when a seek
                    // is pending: the seek already flushed the ring, so the tail of the
                    // old position must not land behind it (`play_track` restarts the
                    // stage when it applies the seek).
                    let seek_pending = self
                        .ctx
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .seek_to
                        .is_some();
                    if !seek_pending && !self.flush_stage(&mut stage) {
                        return;
                    }
                    match self.chain_next() {
                        Chain::Next(next) => track = next,
                        // Seek on the old track instead; `play_track` applies it first thing.
                        Chain::SeekPending => {}
                        Chain::None => {
                            // Natural end of the last track. Wait until playback reached
                            // every track change already written, or the controller would
                            // see the end of the old track while the new one is the one
                            // that ended.
                            if self.drain_boundaries() {
                                self.finish_natural();
                            }
                            return;
                        }
                    }
                }
            }
        }
    }

    fn finish_natural(&self) {
        self.ctx
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finished = true;
        if let Some(cb) = &self.ctx.finish_cb {
            cb();
        }
        // Android: wake the background player loop immediately so auto-advance fires
        // without waiting for the next poll tick — this lets the loop sleep on a long
        // idle interval instead of busy-polling while the app is backgrounded.
        #[cfg(target_os = "android")]
        {
            systemint::bg_wake();
            systemint::wake_run_loop();
        }
    }

    /// Opens the queued next track, if any, and records where it starts. `None` means
    /// there is nothing to chain (or it failed to open, in which case the normal finish
    /// path lets the controller start it, and report the error, the usual way).
    fn chain_next(&mut self) -> Chain {
        if self.ctx.gapless.is_detached() {
            return Chain::None;
        }
        let queued = self
            .ctx
            .gapless
            .next
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(queued) = queued else {
            return Chain::None;
        };
        let QueuedNext {
            source,
            hint,
            meta,
            gain,
        } = queued;
        let track = match open_track(source, hint, self.ctx.target_sample_rate) {
            Ok(track) => track,
            Err(e) => {
                eprintln!("gapless: next track failed to open ({e}); falling back");
                return Chain::None;
            }
        };
        // A seek accepted while this track was being opened targets the old track: keep
        // it instead of chaining (the seek flushed the ring, the controller re-queues).
        // Checked under the state lock `request_seek` holds, so no seek slips past.
        let st = self.ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.seek_to.is_some() {
            return Chain::SeekPending;
        }
        // The new gain applies from the first decoded packet on; audio of the old track
        // already in the ring keeps the gain it was decoded with.
        self.ctx
            .replay_gain
            .store(gain.to_bits(), Ordering::Relaxed);
        self.ctx
            .gapless
            .boundaries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(self.written, meta);
        drop(st);
        Chain::Next(track)
    }

    /// Commits every track change playback has reached: resets the position to the audio
    /// already played of the new track, swaps `now_playing`, and wakes the controller.
    fn poll_advance(&self) {
        let gapless = &self.ctx.gapless;
        let mut boundaries = gapless.boundaries.lock().unwrap_or_else(|e| e.into_inner());
        if boundaries.is_empty() || gapless.is_detached() {
            return;
        }
        let consumed = consumed_samples(self.written, self.ctx.ring.count() as u64);
        let crossed = boundaries.take_crossed(consumed);
        let Some(past) = crossed.last().map(|c| c.past) else {
            return;
        };
        let advanced = crossed.len();
        // Position first: with the new metadata already in place a stale, large position
        // would be clamped to the new track's duration for an instant.
        self.ctx.position_micros.store(
            samples_to_media_micros(
                past,
                self.ctx.target_channels,
                self.ctx.target_sample_rate,
                self.ctx.live_speed(),
            ),
            Ordering::Relaxed,
        );
        if let Some(newest) = crossed.into_iter().last() {
            *self
                .ctx
                .now_playing
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(newest.item);
        }
        gapless.advanced.fetch_add(advanced, Ordering::AcqRel);
        drop(boundaries);
        if let Some(cb) = &self.ctx.advanced_cb {
            cb();
        }
    }

    /// Waits until playback has reached every chained track. `false` when playback was
    /// stopped meanwhile (the caller must not report a natural finish then).
    fn drain_boundaries(&self) -> bool {
        loop {
            if self.ctx.gapless.boundaries_pending() == 0 {
                return true;
            }
            if self
                .ctx
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stopped
            {
                return false;
            }
            self.poll_advance();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Writes all of `samples` into the ring, waiting for room. `false` on stop.
    fn write_all(&mut self, samples: &[f32]) -> bool {
        let mut offset = 0;
        while offset < samples.len() {
            if self
                .ctx
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stopped
            {
                return false;
            }
            match self.producer.write(&samples[offset..]) {
                Ok(written) => {
                    offset += written;
                    self.written += written as u64;
                }
                Err(_) => {
                    self.poll_advance();
                    let paused = self
                        .ctx
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .paused;
                    let pending = self.ctx.gapless.boundaries_pending() > 0;
                    std::thread::park_timeout(full_ring_wait(paused, pending));
                }
            }
        }
        true
    }

    /// Sends decoded `samples` through the speed stage into the ring. At speed 1.0 the
    /// samples go straight to the ring. `false` on stop.
    fn write_through(&mut self, stage: &mut SpeedStage, samples: &[f32]) -> bool {
        if stage.stretcher.is_passthrough() {
            return self.write_all(samples);
        }
        stage.out.clear();
        stage.stretcher.process(samples, &mut stage.out);
        let out = std::mem::take(&mut stage.out);
        let ok = self.write_all(&out);
        stage.out = out;
        ok
    }

    /// End of a track: writes what the speed stage still holds. `false` on stop.
    fn flush_stage(&mut self, stage: &mut SpeedStage) -> bool {
        if stage.stretcher.is_passthrough() {
            return true;
        }
        stage.out.clear();
        stage.stretcher.flush(&mut stage.out);
        let out = std::mem::take(&mut stage.out);
        let ok = self.write_all(&out);
        stage.out = out;
        ok
    }


    /// Plays what the silence trimmer still holds (unless it is trailing
    /// silence to drop), then reports `end`.
    fn end_with(
        &mut self,
        stage: &mut SpeedStage,
        silence: &mut crate::silence::SilenceTrimmer,
        end: TrackEnd,
    ) -> TrackEnd {
        let mut rest = silence.finish();
        if rest.is_empty() {
            return end;
        }
        crate::replaygain::apply_gain(
            &mut rest,
            f32::from_bits(self.ctx.replay_gain.load(Ordering::Relaxed)),
        );
        if self.write_through(stage, &rest) {
            end
        } else {
            TrackEnd::Stopped
        }
    }

    /// Decodes `track` into the ring until it ends.
    fn play_track(
        &mut self,
        track: &mut TrackDecoder,
        stage: &mut SpeedStage,
        trim_leading: bool,
    ) -> TrackEnd {
        let state = self.ctx.state.clone();
        let mut silence = crate::silence::SilenceTrimmer::new(
            trim_leading,
            self.ctx.target_channels,
            self.ctx.target_sample_rate,
        );
        loop {
            self.poll_advance();
            {
                let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                if st.stopped {
                    st.finished = true;
                    return TrackEnd::Stopped;
                }

                if let Some(seek_time) = st.seek_to.take() {
                    if self.ctx.gapless.boundaries_pending() > 0 {
                        // This thread already moved on to the next track while the old one
                        // is still audible; a seek aimed at the old one would land in the
                        // new one. `Player::seek` refuses these too; this covers the race.
                        // A speed change riding on that seek is dropped as well: keep the
                        // position maths on the speed the ring really holds.
                        self.ctx
                            .speed
                            .store(stage.stretcher.speed().to_bits(), Ordering::Relaxed);
                        continue;
                    }
                    let time = Time::try_from_secs_f64(seek_time.as_secs_f64()).unwrap_or_default();
                    let seek_to = SeekTo::Time {
                        time,
                        track_id: Some(track.track_id),
                    };
                    drop(st);
                    silence.reset_after_seek();
                    let seek_result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            track.format.seek(SeekMode::Coarse, seek_to)
                        }));
                    match seek_result {
                        Ok(Ok(_)) => track.decoder.reset(),
                        Ok(Err(e)) => eprintln!("seek error: {}", e),
                        Err(_) => {
                            eprintln!(
                                "seek panicked inside symphonia demuxer; continuing playback"
                            );
                            track.decoder.reset();
                        }
                    }
                    // Ring flushed, new position: forget buffered audio, take the new speed.
                    stage.restart(self.ctx.live_speed());
                    continue;
                }

                while st.paused && !st.stopped {
                    drop(st);
                    std::thread::park_timeout(PAUSED_WAIT);
                    st = state.lock().unwrap_or_else(|e| e.into_inner());
                }
                if st.stopped {
                    st.finished = true;
                    return TrackEnd::Stopped;
                }
            }

            let packet = match track.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return self.end_with(stage, &mut silence, TrackEnd::Eof),
                Err(symphonia::core::errors::Error::IoError(ref e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return self.end_with(stage, &mut silence, TrackEnd::Eof);
                }
                Err(symphonia::core::errors::Error::ResetRequired) => {
                    track.decoder.reset();
                    continue;
                }
                Err(e) => {
                    eprintln!("format error: {}", e);
                    return self.end_with(stage, &mut silence, TrackEnd::Failed);
                }
            };

            if packet.track_id != track.track_id {
                continue;
            }

            let decoded = match track.decoder.decode(&packet) {
                Ok(d) => d,
                Err(symphonia::core::errors::Error::DecodeError(e)) => {
                    eprintln!("decode error: {}", e);
                    continue;
                }
                Err(e) => {
                    eprintln!("fatal decode error: {}", e);
                    return TrackEnd::Failed;
                }
            };

            let samples = Player::audio_buf_to_f32_interleaved(
                &decoded,
                self.ctx.target_channels,
                track.source_sample_rate,
                self.ctx.target_sample_rate,
            );
            // Silence is judged on the raw level, before ReplayGain lowers it.
            let trimmed = silence.push(samples);
            if trimmed.skipped_lead_secs > 0.0 {
                // Nothing of this track is in the ring yet: the position simply
                // starts where the music does.
                self.ctx
                    .position_micros
                    .fetch_add((trimmed.skipped_lead_secs * 1e6) as u64, Ordering::Relaxed);
            }
            let mut samples = trimmed.play;
            if samples.is_empty() {
                continue;
            }
            // Applied before the ring buffer so a crossfading session keeps its own gain
            // and the user volume stays untouched. A settings change reaches the audio
            // only once the ~2 s already buffered has drained.
            crate::replaygain::apply_gain(
                &mut samples,
                f32::from_bits(self.ctx.replay_gain.load(Ordering::Relaxed)),
            );

            if !self.write_through(stage, &samples) {
                return TrackEnd::Stopped;
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Player {
    fn drop(&mut self) {
        self.stop_playback_session();
        self._stream = None;
    }
}

// ─────────────────────────────────────────────
// Web (WASM) implementation — uses HtmlAudioElement
// ─────────────────────────────────────────────

#[cfg(target_arch = "wasm32")]
pub struct Player {
    audio: web_sys::HtmlAudioElement,
    audio_context: web_sys::AudioContext,
    _source_node: web_sys::MediaElementAudioSourceNode,
    preamp_node: web_sys::GainNode,
    eq_filters: [web_sys::BiquadFilterNode; config::EQ_BAND_COUNT],
    _channel_splitter: web_sys::ChannelSplitterNode,
    _channel_merger: web_sys::ChannelMergerNode,
    routing_gains: [[web_sys::GainNode; 2]; 2],
    channel_mode: ChannelMode,
    volume: f32,
    /// True once play_url has been called and not yet stopped
    has_source: bool,
}

#[cfg(target_arch = "wasm32")]
impl Player {
    pub fn new() -> Self {
        let audio = web_sys::HtmlAudioElement::new().expect("HtmlAudioElement creation failed");
        audio.set_preload("auto");

        let audio_context = web_sys::AudioContext::new().expect("AudioContext creation failed");
        let preamp_node = audio_context
            .create_gain()
            .expect("GainNode creation failed");
        let eq_filters = std::array::from_fn(|index| {
            let filter = audio_context
                .create_biquad_filter()
                .expect("BiquadFilterNode creation failed");
            filter.set_type(web_sys::BiquadFilterType::Peaking);
            filter.frequency().set_value(WEB_EQ_BAND_FREQUENCIES[index]);
            filter.q().set_value(WEB_EQ_BAND_Q[index]);
            filter.gain().set_value(0.0);
            filter
        });
        let channel_splitter = audio_context
            .create_channel_splitter_with_number_of_outputs(2)
            .expect("ChannelSplitterNode creation failed");
        let channel_merger = audio_context
            .create_channel_merger_with_number_of_inputs(2)
            .expect("ChannelMergerNode creation failed");

        let media_element: web_sys::HtmlMediaElement = audio.clone().unchecked_into();
        let source_node = audio_context
            .create_media_element_source(&media_element)
            .expect("MediaElementAudioSourceNode creation failed");

        source_node
            .connect_with_audio_node(&preamp_node)
            .expect("source -> preamp connection failed");

        let mut previous: web_sys::AudioNode = preamp_node.clone().unchecked_into();
        for filter in &eq_filters {
            previous
                .connect_with_audio_node(filter.as_ref())
                .expect("filter connection failed");
            previous = filter.clone().unchecked_into();
        }
        previous
            .connect_with_audio_node(&channel_splitter)
            .expect("EQ -> channel splitter connection failed");

        let routing_gains = std::array::from_fn(|src| {
            std::array::from_fn(|dst| {
                let gain = audio_context
                    .create_gain()
                    .expect("channel routing GainNode creation failed");
                gain.gain().set_value(0.0);
                channel_splitter
                    .connect_with_audio_node_and_output(&gain, src as u32)
                    .expect("channel splitter -> routing gain connection failed");
                gain.connect_with_audio_node_and_output_and_input(&channel_merger, 0, dst as u32)
                    .expect("routing gain -> channel merger connection failed");
                gain
            })
        });

        channel_merger
            .connect_with_audio_node(&audio_context.destination())
            .expect("destination connection failed");

        let mut player = Self {
            audio,
            audio_context,
            _source_node: source_node,
            preamp_node,
            eq_filters,
            _channel_splitter: channel_splitter,
            _channel_merger: channel_merger,
            routing_gains,
            channel_mode: ChannelMode::Stereo,
            volume: 1.0,
            has_source: false,
        };
        player.set_channel_mode(ChannelMode::Stereo);
        player.set_equalizer(EqualizerSettings::default());
        player
    }

    /// No-op on web; auto-advance is handled by the 250ms polling loop
    /// (which calls `is_empty()` → `audio.ended()`).
    pub fn set_finish_callback(&mut self, _f: impl Fn() + Send + Sync + 'static) {}

    /// Primary play method for web — sets the `<audio>` src and starts playback.
    pub fn play_url(&mut self, url: String, _meta: NowPlayingMeta) {
        self.audio.set_src(&url);
        self.audio.set_volume(self.volume as f64);
        if let Err(error) = self.audio_context.resume() {
            web_sys::console::error_1(&error);
        }
        match self.audio.play() {
            Ok(_) => self.has_source = true,
            Err(_) => self.has_source = false,
        }
    }

    pub fn crossfade_to(&mut self, url: String, meta: NowPlayingMeta, _duration: Duration) {
        self.play_url(url, meta);
    }

    pub fn pause(&mut self) {
        let _ = self.audio.pause();
    }

    pub fn play_resume(&mut self) {
        if let Err(error) = self.audio_context.resume() {
            web_sys::console::error_1(&error);
        }
        let _ = self.audio.play();
    }

    pub fn seek(&mut self, time: Duration) -> bool {
        self.audio.set_current_time(time.as_secs_f64());
        true
    }

    pub fn stop(&mut self) {
        let _ = self.audio.pause();
        self.audio.set_src("");
        self.has_source = false;
    }

    pub fn stop_for_transition(&mut self) {
        let _ = self.audio.pause();
        self.has_source = false;
    }

    pub fn set_volume(&mut self, volume: f32) {
        let gain = volume.clamp(0.0, 1.0).powi(3);
        self.volume = gain;
        self.audio.set_volume(gain as f64);
    }

    pub fn set_channel_mode(&mut self, mode: ChannelMode) {
        self.channel_mode = mode;
        self.update_channel_routing();
    }

    /// ReplayGain is not applied on the web build.
    pub fn set_replay_gain(&mut self, _settings: ReplayGainSettings) {}

    pub fn set_equalizer(&mut self, settings: EqualizerSettings) {
        let resolved_bands = if settings.enabled {
            settings.resolved_bands()
        } else {
            [0.0; config::EQ_BAND_COUNT]
        };
        let max_boost = resolved_bands
            .iter()
            .copied()
            .fold(0.0_f32, f32::max)
            .max(0.0);
        let preamp = if settings.enabled {
            db_to_linear(settings.preamp_db - max_boost)
        } else {
            1.0
        };

        self.preamp_node.gain().set_value(preamp);

        for (index, filter) in self.eq_filters.iter().enumerate() {
            filter.gain().set_value(resolved_bands[index]);
        }
    }

    fn update_channel_routing(&self) {
        let gains = match self.channel_mode {
            ChannelMode::Stereo => [[1.0, 0.0], [0.0, 1.0]],
            ChannelMode::Mono => [[0.5, 0.5], [0.5, 0.5]],
            ChannelMode::LeftOnly => [[1.0, 0.0], [0.0, 0.0]],
            ChannelMode::RightOnly => [[0.0, 0.0], [0.0, 1.0]],
            ChannelMode::SwapLeftRight => [[0.0, 1.0], [1.0, 0.0]],
        };

        for (src, outputs) in self.routing_gains.iter().enumerate() {
            for (dst, gain) in outputs.iter().enumerate() {
                gain.gain().set_value(gains[src][dst]);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.has_source || self.audio.ended() || self.audio.error().is_some()
    }

    pub fn is_playback_complete(&self) -> bool {
        self.is_empty()
    }

    pub fn is_paused(&self) -> bool {
        self.audio.paused()
    }

    pub fn can_resume(&self) -> bool {
        self.has_source && !self.audio.ended() && self.audio.error().is_none()
    }

    pub fn get_position(&self) -> Duration {
        Duration::from_secs_f64(self.audio.current_time())
    }

    pub fn update_metadata(&mut self, _meta: NowPlayingMeta) {
        // No system media integration on web
    }
}

#[cfg(target_arch = "wasm32")]
impl Default for Player {
    fn default() -> Self {
        Self::new()
    }
}

/// Decoder-thread tests: real symphonia decoding of in-memory WAVs into a real ring
/// buffer, no audio device involved.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod gapless_tests {
    use super::*;
    use std::io::Cursor;
    use std::time::Instant;

    const RATE: u32 = 44_100;
    const CHANNELS: usize = 2;

    /// 16-bit PCM stereo WAV; frame `i` has both channels equal to `value(i)`.
    fn wav(frames: usize, value: impl Fn(usize) -> i16) -> Vec<u8> {
        let data_len = (frames * CHANNELS * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&(CHANNELS as u16).to_le_bytes());
        out.extend_from_slice(&RATE.to_le_bytes());
        out.extend_from_slice(&(RATE * CHANNELS as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(CHANNELS as u16 * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            for _ in 0..CHANNELS {
                out.extend_from_slice(&value(i).to_le_bytes());
            }
        }
        out
    }

    fn source(bytes: Vec<u8>) -> Box<dyn symphonia::core::io::MediaSource> {
        Box::new(Cursor::new(bytes))
    }

    fn hint() -> Hint {
        let mut hint = Hint::new();
        hint.with_extension("wav");
        hint
    }

    fn meta(title: &str) -> NowPlayingMeta {
        NowPlayingMeta {
            title: title.to_string(),
            artist: String::new(),
            album: String::new(),
            duration: Duration::from_secs(1),
            artwork: None,
            replay_gain: Default::default(),
            album_context: false,
        }
    }

    struct Harness {
        ctx: DecoderCtx,
        producer: rb::Producer<f32>,
        consumer: rb::Consumer<f32>,
        finished: Arc<AtomicUsize>,
        advanced: Arc<AtomicUsize>,
    }

    fn harness() -> Harness {
        let ring = Arc::new(SpscRb::new(RATE as usize * CHANNELS * 10));
        let (producer, consumer) = (ring.producer(), ring.consumer());
        let finished = Arc::new(AtomicUsize::new(0));
        let advanced = Arc::new(AtomicUsize::new(0));
        let (f, a) = (finished.clone(), advanced.clone());
        let ctx = DecoderCtx {
            state: Arc::new(Mutex::new(PlaybackState {
                paused: false,
                stopped: false,
                volume: 1.0,
                seek_to: None,
                finished: false,
            })),
            target_channels: CHANNELS,
            target_sample_rate: RATE,
            finish_cb: Some(Arc::new(move || {
                f.fetch_add(1, Ordering::SeqCst);
            })),
            advanced_cb: Some(Arc::new(move || {
                a.fetch_add(1, Ordering::SeqCst);
            })),
            replay_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            gapless: Arc::new(GaplessShared::new()),
            ring,
            position_micros: Arc::new(AtomicU64::new(0)),
            speed: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            now_playing: Arc::new(Mutex::new(Some(meta("A")))),
        };
        Harness {
            ctx,
            producer,
            consumer,
            finished,
            advanced,
        }
    }

    fn queue(ctx: &DecoderCtx, bytes: Vec<u8>, title: &str, gain: f32) {
        *ctx.gapless.next.lock().unwrap() = Some(QueuedNext {
            source: source(bytes),
            hint: hint(),
            meta: meta(title),
            gain,
        });
    }

    fn read_exact(consumer: &rb::Consumer<f32>, want: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(want);
        let deadline = Instant::now() + Duration::from_secs(10);
        while out.len() < want {
            assert!(Instant::now() < deadline, "timed out reading the ring");
            let mut buf = vec![0.0f32; (want - out.len()).min(4096)];
            match consumer.read(&mut buf) {
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        out
    }

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn pcm(v: i16) -> f32 {
        f32::from(v) / 32768.0
    }

    const A_FRAMES: usize = 4410;
    const B_FRAMES: usize = 2205;

    #[test]
    fn chained_track_follows_without_a_single_missing_or_extra_sample() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let gapless = h.ctx.gapless.clone();
        let (position, now_playing) = (h.ctx.position_micros.clone(), h.ctx.now_playing.clone());
        let state = h.ctx.state.clone();
        let (finished, advanced) = (h.finished.clone(), h.advanced.clone());
        let ring = h.ctx.ring.clone();

        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });

        // Let the decoder get B's head into the ring first: reading faster than it
        // decodes would stop exactly on the boundary and commit B at position 0.
        wait_for("B's first frames in the ring", || {
            ring.count() >= (A_FRAMES + 100) * CHANNELS
        });
        // Play out track A plus 100 frames of B.
        let head = read_exact(&h.consumer, (A_FRAMES + 100) * CHANNELS);
        assert!(head[..A_FRAMES * CHANNELS].iter().all(|&s| s == pcm(1000)));
        assert!(head[A_FRAMES * CHANNELS..].iter().all(|&s| s == pcm(2000)));

        wait_for("the track change commit", || {
            advanced.load(Ordering::SeqCst) == 1
        });
        assert_eq!(gapless.advanced.load(Ordering::SeqCst), 1);
        assert_eq!(now_playing.lock().unwrap().as_ref().unwrap().title, "B");
        // 100 frames of B were played: 100 / 44100 s, within one 5 ms poll of decoding.
        let micros = position.load(Ordering::Relaxed);
        assert!(
            (2_267..2_267 + 12_000).contains(&micros),
            "position after boundary was {micros} µs"
        );
        // The finish callback must not fire for a gapless transition...
        assert_eq!(finished.load(Ordering::SeqCst), 0);

        // ...only once, at the end of the last track.
        let tail = read_exact(&h.consumer, (B_FRAMES - 100) * CHANNELS);
        assert!(tail.iter().all(|&s| s == pcm(2000)));
        thread.join().unwrap();
        assert_eq!(finished.load(Ordering::SeqCst), 1);
        assert_eq!(advanced.load(Ordering::SeqCst), 1);
        assert!(state.lock().unwrap().finished);
        assert!(h.consumer.read(&mut [0.0f32; 8]).is_err(), "ring not empty");
    }

    #[test]
    fn decoder_waits_long_unless_a_track_change_is_pending() {
        let ring = Duration::from_secs(1); // the smallest ring (Android)
        assert!(full_ring_wait(false, false) >= Duration::from_millis(50));
        assert!(full_ring_wait(false, false) * 4 < ring, "underrun margin");
        assert!(full_ring_wait(false, true) <= Duration::from_millis(5));
        assert_eq!(full_ring_wait(true, false), PAUSED_WAIT);
        assert_eq!(full_ring_wait(true, true), PAUSED_WAIT);
    }

    #[test]
    fn resume_and_stop_wake_a_paused_decoder_at_once() {
        let h = harness();
        let ring = h.ctx.ring.clone();
        let state = h.ctx.state.clone();
        state.lock().unwrap().paused = true;
        // 20 s of audio for a 10 s ring: the decoder ends up waiting for room.
        let audio = wav(RATE as usize * 20, |_| 1000);
        let handle = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(audio), hint());
            }
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(ring.count(), 0, "decoded while paused");

        let resumed = Instant::now();
        state.lock().unwrap().paused = false;
        wake_decoder(Some(&handle));
        wait_for("audio after resume", || ring.count() > 0);
        assert!(resumed.elapsed() < PAUSED_WAIT / 2, "{:?}", resumed.elapsed());

        wait_for("a full ring", || ring.is_full());
        state.lock().unwrap().paused = true;
        std::thread::sleep(Duration::from_millis(250)); // now in the long wait
        let stopped = Instant::now();
        state.lock().unwrap().stopped = true;
        wake_decoder(Some(&handle));
        handle.join().unwrap();
        assert!(stopped.elapsed() < PAUSED_WAIT / 2, "{:?}", stopped.elapsed());
    }

    #[test]
    fn metadata_and_position_stay_until_the_boundary_is_played() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let (now_playing, advanced) = (h.ctx.now_playing.clone(), h.advanced.clone());
        let gapless = h.ctx.gapless.clone();
        let state = h.ctx.state.clone();

        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });

        // Everything is decoded into the big ring almost at once, yet only A was played.
        read_exact(&h.consumer, (A_FRAMES - 1) * CHANNELS);
        wait_for("the chain to be written", || {
            gapless.boundaries_pending() == 1
        });
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(advanced.load(Ordering::SeqCst), 0);
        assert_eq!(now_playing.lock().unwrap().as_ref().unwrap().title, "A");

        // One more frame reaches the boundary exactly.
        read_exact(&h.consumer, CHANNELS);
        wait_for("the commit at the exact boundary", || {
            advanced.load(Ordering::SeqCst) == 1
        });
        assert_eq!(now_playing.lock().unwrap().as_ref().unwrap().title, "B");

        state.lock().unwrap().stopped = true;
        thread.join().unwrap();
    }

    #[test]
    fn next_track_gain_applies_only_to_the_next_track() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 0.5);
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        let all = read_exact(&h.consumer, (A_FRAMES + B_FRAMES) * CHANNELS);
        assert!(all[..A_FRAMES * CHANNELS].iter().all(|&s| s == pcm(1000)));
        assert!(
            all[A_FRAMES * CHANNELS..]
                .iter()
                .all(|&s| (s - pcm(2000) * 0.5).abs() < 1e-6)
        );
        thread.join().unwrap();
    }

    #[test]
    fn without_a_queued_track_the_end_is_a_normal_finish() {
        let h = harness();
        let (finished, advanced) = (h.finished.clone(), h.advanced.clone());
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        thread.join().unwrap();
        assert_eq!(finished.load(Ordering::SeqCst), 1);
        assert_eq!(advanced.load(Ordering::SeqCst), 0);
        let all = read_exact(&h.consumer, A_FRAMES * CHANNELS);
        assert!(all.iter().all(|&s| s == pcm(1000)));
    }

    #[test]
    fn unopenable_next_track_falls_back_to_the_finish_path() {
        let h = harness();
        queue(&h.ctx, b"this is not audio".to_vec(), "B", 1.0);
        let (finished, advanced) = (h.finished.clone(), h.advanced.clone());
        let gapless = h.ctx.gapless.clone();
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        thread.join().unwrap();
        assert_eq!(finished.load(Ordering::SeqCst), 1);
        assert_eq!(advanced.load(Ordering::SeqCst), 0);
        assert_eq!(gapless.boundaries_pending(), 0);
    }

    #[test]
    fn stopping_while_a_change_is_pending_reports_no_finish() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let finished = h.finished.clone();
        let gapless = h.ctx.gapless.clone();
        let state = h.ctx.state.clone();
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        wait_for("the chain to be written", || {
            gapless.boundaries_pending() == 1
        });
        // Nothing was played yet; the user presses stop.
        state.lock().unwrap().stopped = true;
        thread.join().unwrap();
        assert_eq!(finished.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn detach_clears_queue_and_pending_changes() {
        let shared = GaplessShared::new();
        *shared.next.lock().unwrap() = Some(QueuedNext {
            source: source(wav(10, |_| 0)),
            hint: hint(),
            meta: meta("B"),
            gain: 1.0,
        });
        shared.boundaries.lock().unwrap().push(10, meta("B"));
        assert!(shared.has_pending());
        shared.detach();
        assert!(!shared.has_pending());
        assert!(shared.is_detached());
    }

    // ---- playback speed (SP-P2) ----------------------------------------------

    fn drain(consumer: &rb::Consumer<f32>) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0.0f32; 4096];
        while let Ok(n) = consumer.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        out
    }

    fn set_live_speed(ctx: &DecoderCtx, speed: f32) {
        ctx.speed.store(speed.to_bits(), Ordering::Relaxed);
    }

    #[test]
    fn double_speed_halves_the_stream_and_keeps_the_level() {
        let h = harness();
        set_live_speed(&h.ctx, 2.0);
        let frames = RATE as usize; // 1 s
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(frames, |_| 1000)), hint());
            }
        });
        thread.join().unwrap();
        let out = drain(&h.consumer);
        let out_frames = out.len() / CHANNELS;
        let expected = crate::speed::expected_output_frames(frames, 2.0);
        assert!(
            out_frames.abs_diff(expected) <= 2048,
            "{out_frames} frames, expected about {expected}"
        );
        // A constant signal stays constant (the stretcher keeps the level).
        assert!(
            out.iter().all(|s| (s - pcm(1000)).abs() < 1e-3),
            "level changed"
        );
        assert_eq!(h.finished.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn normal_speed_writes_every_sample_untouched() {
        let h = harness();
        let frames = 5000;
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(frames, |i| (i % 200) as i16 * 10)), hint());
            }
        });
        thread.join().unwrap();
        let out = drain(&h.consumer);
        let want: Vec<f32> = (0..frames)
            .flat_map(|i| [pcm((i % 200) as i16 * 10); CHANNELS])
            .collect();
        assert_eq!(out, want);
    }

    #[test]
    fn the_end_of_a_stretched_track_is_written_before_the_next_one_starts() {
        let h = harness();
        set_live_speed(&h.ctx, 2.0);
        let (a, b) = (RATE as usize, RATE as usize / 2);
        queue(&h.ctx, wav(b, |_| 2000), "B", 1.0);
        let gapless = h.ctx.gapless.clone();
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(a, |_| 1000)), hint());
            }
        });
        // The ring is big enough for both tracks; play it all out, then let the
        // boundary commit so the thread can finish.
        wait_for("the chain to be written", || {
            gapless.boundaries_pending() == 1
        });
        let mut out = drain(&h.consumer);
        thread.join().unwrap();
        out.extend(drain(&h.consumer));
        let a_out = crate::speed::expected_output_frames(a, 2.0);
        let b_out = crate::speed::expected_output_frames(b, 2.0);
        let total = out.len() / CHANNELS;
        assert!(
            total.abs_diff(a_out + b_out) <= 4096,
            "{total} frames, expected about {}",
            a_out + b_out
        );
        // Track A, then track B, never mixed: one switch near A's stretched end.
        let first_b = out
            .iter()
            .position(|s| (s - pcm(2000)).abs() < 1e-3)
            .unwrap_or(out.len())
            / CHANNELS;
        assert!(first_b.abs_diff(a_out) <= 2048, "B starts at {first_b}");
        let guard = 2048 * CHANNELS;
        assert!(
            out[..first_b * CHANNELS - guard.min(first_b * CHANNELS)]
                .iter()
                .all(|s| (s - pcm(1000)).abs() < 1e-3)
        );
        assert!(
            out[first_b * CHANNELS..]
                .iter()
                .all(|s| (s - pcm(2000)).abs() < 1e-3)
        );
    }

    #[test]
    fn a_seek_restarts_the_stage_with_the_live_speed() {
        let h = harness();
        let frames = RATE as usize;
        let mut run = DecoderRun {
            ctx: h.ctx,
            producer: h.producer,
            written: 0,
        };
        let mut track = open_track(source(wav(frames, |_| 1000)), hint(), RATE).unwrap();
        let mut stage = SpeedStage::new(CHANNELS, RATE, 1.0);
        assert!(stage.stretcher.is_passthrough());
        // A speed change is "set the speed, then seek to where we are".
        set_live_speed(&run.ctx, 2.0);
        run.ctx.state.lock().unwrap().seek_to = Some(Duration::ZERO);
        assert!(matches!(
            run.play_track(&mut track, &mut stage, false),
            TrackEnd::Eof
        ));
        assert!(run.flush_stage(&mut stage));
        assert_eq!(stage.stretcher.speed(), 2.0);
        let out_frames = drain(&h.consumer).len() / CHANNELS;
        let expected = crate::speed::expected_output_frames(frames, 2.0);
        assert!(
            out_frames.abs_diff(expected) <= 2048,
            "{out_frames} frames, expected about {expected}"
        );
    }

    #[test]
    fn a_seek_dropped_for_a_pending_boundary_keeps_the_ring_speed() {
        let h = harness();
        let mut run = DecoderRun {
            ctx: h.ctx,
            producer: h.producer,
            written: 0,
        };
        run.ctx.gapless.boundaries.lock().unwrap().push(1, meta("B"));
        let mut track = open_track(source(wav(1000, |_| 1000)), hint(), RATE).unwrap();
        let mut stage = SpeedStage::new(CHANNELS, RATE, 1.0);
        set_live_speed(&run.ctx, 2.0);
        run.ctx.state.lock().unwrap().seek_to = Some(Duration::ZERO);
        let _ = run.play_track(&mut track, &mut stage, false);
        // The seek was not carried out, so the live speed goes back to what the ring holds.
        assert_eq!(run.ctx.live_speed(), 1.0);
        assert!(stage.stretcher.is_passthrough());
    }

    #[test]
    fn seek_is_refused_without_side_effects_once_the_next_track_is_chained() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let gapless = h.ctx.gapless.clone();
        let state = h.ctx.state.clone();
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        wait_for("the chain to be written", || {
            gapless.boundaries_pending() == 1
        });

        let mut flushed = false;
        let accepted = request_seek(&state, &gapless, Duration::from_secs(1), || flushed = true);
        assert!(!accepted);
        assert!(!flushed, "ring must not be flushed for a refused seek");
        assert!(state.lock().unwrap().seek_to.is_none());

        state.lock().unwrap().stopped = true;
        thread.join().unwrap();
    }

    #[test]
    fn accepted_seek_wins_over_gapless_chaining_at_eof() {
        // The race: the seek was accepted (boundaries still 0) but the decoder reaches
        // EOF before consuming it. It must keep the old track instead of chaining.
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let gapless = h.ctx.gapless.clone();
        let state = h.ctx.state.clone();

        let mut flushed = false;
        assert!(request_seek(&state, &gapless, Duration::ZERO, || flushed = true));
        assert!(flushed);

        let mut run = DecoderRun {
            ctx: h.ctx,
            producer: h.producer,
            written: 0,
        };
        assert!(matches!(run.chain_next(), Chain::SeekPending));
        assert_eq!(
            gapless.boundaries_pending(),
            0,
            "must not chain over a seek"
        );
        assert_eq!(state.lock().unwrap().seek_to, Some(Duration::ZERO));
    }

    #[test]
    fn seek_at_eof_replays_old_track_instead_of_advancing() {
        let h = harness();
        queue(&h.ctx, wav(B_FRAMES, |_| 2000), "B", 1.0);
        let gapless = h.ctx.gapless.clone();
        let state = h.ctx.state.clone();
        // Seek pending before the decoder even starts: it is applied first, and the
        // queued track is only chained after A ends (once, without losing audio).
        assert!(request_seek(&state, &gapless, Duration::ZERO, || {}));
        let thread = std::thread::spawn({
            let (ctx, producer) = (h.ctx, h.producer);
            move || {
                DecoderRun {
                    ctx,
                    producer,
                    written: 0,
                }
                .run(source(wav(A_FRAMES, |_| 1000)), hint());
            }
        });
        let head = read_exact(&h.consumer, (A_FRAMES + 10) * CHANNELS);
        assert!(head[..A_FRAMES * CHANNELS].iter().all(|&s| s == pcm(1000)));
        state.lock().unwrap().stopped = true;
        thread.join().unwrap();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod metadata_refresh_tests {
    use super::refreshed_duration;
    use std::time::Duration;

    #[test]
    fn zero_refresh_keeps_known_duration() {
        let known = Duration::from_secs(213);
        assert_eq!(refreshed_duration(known, Duration::ZERO), known);
    }

    #[test]
    fn real_refresh_replaces_duration() {
        let old = Duration::from_secs(10);
        let new = Duration::from_secs(213);
        assert_eq!(refreshed_duration(old, new), new);
        assert_eq!(refreshed_duration(Duration::ZERO, new), new);
    }

    #[test]
    fn both_unknown_stays_unknown() {
        assert_eq!(
            refreshed_duration(Duration::ZERO, Duration::ZERO),
            Duration::ZERO
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod output_switch_tests {
    use super::*;

    /// Needs an audio device: `cargo test -p player -- --ignored mid_track_switch`.
    #[test]
    #[ignore = "needs a real audio output"]
    fn mid_track_switch_keeps_the_format_until_the_next_track() {
        let (device, id) = crate::output::pick_device(None).unwrap();
        let native = device.default_output_config().unwrap().sample_rate();
        let running = if native == 44_100 { 48_000 } else { 44_100 };

        let mut player = Player::new();
        player.stream_config.sample_rate = running;
        player.open_stream_on(&device, id, false).unwrap();
        assert_eq!(player.stream_config.sample_rate, running);
        assert!(player.output_converted);
        // The device really consumes audio in the converted format.
        player.play_output_stream();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!player.stream_broken.load(Ordering::Acquire));

        player.ensure_output_stream(true).unwrap();
        assert_eq!(player.stream_config.sample_rate, native);
        assert!(!player.output_converted);
    }
}
