/// eprintln! panics when stderr is a closed pipe, and a panic inside a PipeWire callback aborts.
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => {{
        use std::io::Write;
        // the day and time: a bug report's log covers several runs
        let t = $crate::config::local_tm();
        let _ = writeln!(std::io::stderr(), "mixpilot: {:02}-{:02} {:02}:{:02}:{:02} {}", t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec, format_args!($($t)*));
    }};
}

mod config;
mod dsp;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nnnoiseless::DenoiseState;
use pipewire as pw;
use pw::metadata::{Metadata, MetadataListener};
use pw::node::{Node, NodeListener};
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamRc, StreamState};
use pw::types::ObjectType;
use spa::pod::{serialize::PodSerializer, Object, Pod, Value};

use config::{index_of, Config, CHANNELS};
use dsp::{run5, sanitize, Agc, Biquad, Chain5, DeEsser, Ducker, Eq10, Gate, Leveler, Limiter, Smooth};

/// Three cycles of stereo audio at quantum 8192, the largest PipeWire allows by default: as many as
/// the output keeps of its own cycles (Backlog), so even there a backlog is trimmed with a blend.
const RING_MAX: usize = 8192 * 2 * 3;
/// 1 s of mono microphone audio: two 8192 blocks on top of the reader's slack, see Elastic.
const MIC_RING_MAX: usize = 48_000;
const BASS_FREQ: f32 = 100.0;

fn clarity() -> Biquad {
    Biquad::peaking(3200.0, 3.0, 0.9)
}
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// main loop tick; config polling, level snapshots and reconnects all run on it
const TICK_MS: u64 = 50;
const RETRY_TICKS: u32 = 40;
const CLIP: f32 = 0.99;
const INPUT_FLOOR: u32 = 30;
const VAD_HOLD: u32 = 15;
const CLIP_TICKS: usize = 3;
const CLIP_WINDOW: u64 = 3000 / TICK_MS;
const RAISE_AFTER: u64 = 60_000 / TICK_MS;
const QUIET_PEAK: f32 = 0.5;
const CONNECT_FLAGS: StreamFlags = StreamFlags::AUTOCONNECT.union(StreamFlags::MAP_BUFFERS).union(StreamFlags::RT_PROCESS);
/// Bumped whenever the app needs something new from the core; must match STATE_PROTO in the app.
const STATE_PROTO: u32 = 10;
/// mix channels, see config::CHANNELS
const N: usize = CHANNELS.len();

/// Values the control side writes and the realtime threads read. f32 stored as bits.
#[derive(Default)]
struct Params {
    gain: [AtomicU32; N],
    /// per channel the 10 band gains of its preset
    ch_eq: [[AtomicU32; 10]; N],
    bass_db: AtomicU32,
    /// the bass the channels' headroom was worked out for
    bass_head: AtomicU32,
    limiter: AtomicBool,
    clarity: AtomicBool,
    auto_volume: AtomicU32,
    /// gain of the ducked channels while someone talks in Chat, 1.0 = ducking off
    duck: AtomicU32,
    chat_denoise: AtomicBool,
    /// a window is showing the meters: only then the spectrum is worked out
    viewer: AtomicBool,
    mic_gain: AtomicU32,
    mic_noise: AtomicU32,
    mic_agc: AtomicBool,
    mic_gate: AtomicBool,
    mic_voice: AtomicU32,
    mic_deess: AtomicU32,
    monitor: AtomicBool,
    /// samples per capture cycle, written by the microphone callback for the readers of its rings
    mic_block: AtomicUsize,
    /// set before the microphone connects, so the new session starts at the current gain
    mic_fresh: AtomicBool,
    mic_peak: AtomicU32,
    mic_level: AtomicU32,
    mic_level_gen: AtomicU32,
    mic_dev: Mutex<String>,
    mic_diag: [AtomicU32; 3],
}

fn put(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Relaxed);
}

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}

impl Params {
    fn apply(&self, cfg: &Config, night: bool) {
        let (game, chat) = dsp::chatmix(cfg.chatmix);
        let day_bass = cfg.bass.clamp(0.0, 100.0) * 0.12;
        let bass_db = if night { 0.0 } else { day_bass };
        // headroom from the day bass, or night mode would make everything but the bass louder
        let after_sum = [Biquad::low_shelf(BASS_FREQ, day_bass), if cfg.clarity { clarity() } else { Biquad::identity() }];
        let preamp = 10f32.powf(sanitize(cfg.preamp).clamp(-12.0, 6.0) / 20.0);
        for (i, ch) in cfg.channels().iter().enumerate() {
            let mix = match i {
                0 => game,
                1 => chat,
                _ => 1.0,
            };
            let curve = if cfg.eq_on { cfg.curve(&ch.eq).map(|g| if g.is_finite() { g.clamp(-12.0, 12.0) } else { 0.0 }) } else { [0.0; 10] };
            let chain: Vec<Biquad> = curve.iter().zip(dsp::EQ_FREQS).filter(|(g, _)| **g != 0.0).map(|(g, f)| Biquad::peaking(f, *g, 1.4)).chain(after_sum).collect();
            put(&self.gain[i], if ch.mute { 0.0 } else { dsp::fader_to_gain(ch.volume) * mix * preamp * dsp::headroom(&chain) });
            for (a, g) in self.ch_eq[i].iter().zip(curve) {
                put(a, g);
            }
        }
        put(&self.bass_db, bass_db);
        put(&self.bass_head, day_bass);
        self.limiter.store(cfg.limiter, Relaxed);
        self.clarity.store(cfg.clarity, Relaxed);
        let av = if night { 2 } else { index_of(&["off", "soft", "night"], &cfg.auto_volume) };
        self.auto_volume.store(av, Relaxed);
        self.chat_denoise.store(cfg.chat_denoise, Relaxed);
        let duck_db = if cfg.ducking && cfg.auto { sanitize(cfg.duck_db).clamp(3.0, 24.0) } else { 0.0 };
        put(&self.duck, 10f32.powf(-duck_db / 20.0));
        let mic = cfg.mic_for(&lock(&self.mic_dev));
        put(&self.mic_gain, if mic.mute { 0.0 } else { 1.0 });
        self.mic_level.store(mic.level.map_or(u32::MAX, |v| v.min(100)), Relaxed);
        self.mic_noise.store(index_of(&["off", "normal", "strong"], &mic.noise), Relaxed);
        self.mic_agc.store(mic.agc, Relaxed);
        self.mic_gate.store(mic.gate, Relaxed);
        self.mic_voice.store(index_of(&dsp::VOICE_PRESETS, if mic.voice == "broadcast" { "podcast" } else { &mic.voice }), Relaxed);
        self.mic_deess.store(index_of(&["off", "normal", "strong"], &mic.deess), Relaxed);
        self.monitor.store(mic.monitor, Relaxed);
    }
}

/// Peak meters: channels L/R, then master L/R, microphone processed, microphone input after the
/// gain, microphone as the device delivers it.
/// The realtime side keeps the maximum, the main loop takes and resets it on every tick.
const LV_MASTER: usize = 2 * N;
const LV_MIC: usize = 2 * N + 2;
const LV_MIC_IN: usize = 2 * N + 3;
const LV_MIC_RAW: usize = 2 * N + 4;
/// How far the limiter turned down (0 = not at all) and the auto level's gain, both linear: a bug
/// report then shows a limiter that works all the time or a microphone turned up to its end.
const LV_LIMIT: usize = 2 * N + 5;
const LV_MIC_AGC: usize = 2 * N + 6;
/// 1 - gain of the ducked channels, so the strongest ducking of a tick wins like a peak does
const LV_DUCK: usize = 2 * N + 7;
const LV_MIC_NR: usize = 2 * N + 8;
const LV_MIC_GATE: usize = 2 * N + 9;
const LV_MIC_DEESS: usize = 2 * N + 10;
const LV_MIC_THR: usize = 2 * N + 11;
const LV_SPEC: usize = 2 * N + 12;
const LV_LEN: usize = LV_SPEC + dsp::SPEC_BANDS;
struct Levels([AtomicU32; LV_LEN]);

impl Default for Levels {
    fn default() -> Self {
        Self([const { AtomicU32::new(0) }; LV_LEN])
    }
}

/// Output cycles per channel that found a block only partly written: the sink ran after the output.
/// PipeWire does not see these, pw-top shows no error for them.
static SHORT: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];

/// A running output keeps the device awake for good. After `SLEEP_TICKS` without sound on any
/// channel the main loop pauses it; a channel that hears sound again sets HEARD and it resumes.
static HEARD: AtomicBool = AtomicBool::new(false);
static ASLEEP: AtomicBool = AtomicBool::new(false);
const SLEEP_TICKS: u32 = 5000 / TICK_MS as u32;
/// -100 dBFS, below 16 bit dither: apps that play "silence" with dither must not hold the device
const QUIET: f32 = 1e-5;

impl Levels {
    fn raise(&self, i: usize, v: f32) {
        if v.is_finite() {
            // non-negative f32 bit patterns order like the values, so fetch_max on bits works
            self.0[i].fetch_max(v.abs().to_bits(), Relaxed);
        }
    }
    fn take(&self) -> [f32; LV_LEN] {
        std::array::from_fn(|i| f32::from_bits(self.0[i].swap(0, Relaxed)))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn format_pod(channels: u32) -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(dsp::RATE as u32);
    info.set_channels(channels);
    let mut pos = [0; spa::param::audio::MAX_CHANNELS];
    if channels == 1 {
        pos[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    } else {
        pos[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        pos[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    }
    info.set_position(pos);
    PodSerializer::serialize(
        Cursor::new(Vec::new()),
        &Value::Object(Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        }),
    )
    .expect("format pod")
    .0
    .into_inner()
}

/// What Mixpilot itself adds between an app and the device: one cycle in the rings (measured at
/// quantum 256 and 1024), the limiter's lookahead, and up to the jitter reserve of `Backlog::trim`.
const OWN_FRAMES: i32 = dsp::LOOKAHEAD as i32;
const OWN_RESERVE: i32 = 128;

/// The device's latency as the output stream learns it, plus Mixpilot's own, for the channels'
/// inputs. None for the other direction (what comes from the apps) and for anything unreadable.
fn app_latency(device: &[u8]) -> Option<Vec<u8>> {
    use spa::sys::{
        SPA_DIRECTION_INPUT, SPA_PARAM_LATENCY_direction, SPA_PARAM_LATENCY_maxQuantum, SPA_PARAM_LATENCY_maxRate,
        SPA_PARAM_LATENCY_minQuantum, SPA_PARAM_LATENCY_minRate,
    };
    let (_, Value::Object(mut o)) = spa::pod::deserialize::PodDeserializer::deserialize_any_from(device).ok()? else { return None };
    let input = o.properties.iter().any(|p| p.key == SPA_PARAM_LATENCY_direction && matches!(p.value, Value::Id(d) if d.0 == SPA_DIRECTION_INPUT));
    if !input {
        return None;
    }
    for p in &mut o.properties {
        match &mut p.value {
            Value::Float(cycles) if p.key == SPA_PARAM_LATENCY_minQuantum || p.key == SPA_PARAM_LATENCY_maxQuantum => *cycles += 1.0,
            Value::Int(frames) if p.key == SPA_PARAM_LATENCY_minRate => *frames += OWN_FRAMES,
            Value::Int(frames) if p.key == SPA_PARAM_LATENCY_maxRate => *frames += OWN_FRAMES + OWN_RESERVE,
            _ => {}
        }
    }
    Some(PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(o)).ok()?.0.into_inner())
}

/// RNNoise on the Chat channel, against the fans and keyboards of the others. It works on 10 ms
/// frames, so Chat plays 10 ms later while it is on.
struct ChatDenoise {
    state: [Box<DenoiseState<'static>>; 2],
    input: [[f32; FRAME]; 2],
    clean: [[f32; FRAME]; 2],
    pos: usize,
    /// samples since it was switched on; the first frames out of RNNoise are not usable yet
    warm: usize,
    /// how far the cleaned sound is blended in
    wet: f32,
    /// silent samples in a row: RNNoise rests while nobody sends anything
    idle: usize,
}

impl ChatDenoise {
    fn new() -> Self {
        Self { state: [DenoiseState::new(), DenoiseState::new()], input: [[0.0; FRAME]; 2], clean: [[0.0; FRAME]; 2], pos: 0, warm: 0, wet: 0.0, idle: 0 }
    }

    #[inline]
    fn run(&mut self, l: f32, r: f32, on: bool) -> (f32, f32) {
        if !on && self.wet == 0.0 {
            self.warm = 0;
            return (l, r);
        }
        if self.warm == 0 {
            (self.input, self.clean, self.pos) = ([[0.0; FRAME]; 2], [[0.0; FRAME]; 2], 0);
        }
        self.warm = (self.warm + 1).min(2 * FRAME);
        self.idle = if l == 0.0 && r == 0.0 { (self.idle + 1).min(4 * FRAME) } else { 0 };
        let den = (self.clean[0][self.pos] / 32768.0, self.clean[1][self.pos] / 32768.0);
        // RNNoise works on 16-bit scale
        (self.input[0][self.pos], self.input[1][self.pos]) = (l * 32768.0, r * 32768.0);
        self.pos += 1;
        if self.pos == FRAME {
            self.pos = 0;
            if self.idle < 4 * FRAME {
                for c in 0..2 {
                    self.state[c].process_frame(&mut self.clean[c], &self.input[c]);
                }
            } else {
                self.clean = [[0.0; FRAME]; 2];
            }
        }
        // switching blends over one frame instead of jumping by the 10 ms the cleaned sound is late
        let want = if on && self.warm >= 2 * FRAME { 1.0 } else { 0.0 };
        let step = 1.0 / FRAME as f32;
        self.wet += (want - self.wet).clamp(-step, step);
        (l + (den.0 - l) * self.wet, r + (den.1 - r) * self.wet)
    }
}

/// Output mix state, owned by the output stream's realtime callback.
struct Mix {
    chat_denoise: ChatDenoise,
    gains: [Smooth; N],
    ducker: Ducker,
    ch_eq: [[Eq10; 2]; N],
    bass: [Biquad; 2],
    spec: dsp::Spectrum,
    bass_db: f32,
    bass_head: f32,
    clarity: [Biquad; 2],
    /// auto volume per channel, before the fader: the fader and the EQ headroom must not change what it does
    leveler: [Option<Leveler>; N],
    lev_mode: u32,
    limiter: Limiter,
    backlog: [Backlog; N],
    /// last sample of each channel, and its fade-in after an underrun
    held: [(f32, f32); N],
    live: [f32; N],
}

/// App audio a channel holds beyond what the next cycle takes. A stall or a device switch can
/// leave up to three cycles of it, and since the apps then write as much as the output reads, it
/// would stay as delay for good.
struct Backlog {
    min: usize,
    cycles: u32,
}

impl Default for Backlog {
    fn default() -> Self {
        Self { min: usize::MAX, cycles: 0 }
    }
}

impl Backlog {
    /// Once per output cycle, before `frames` stereo frames are taken from `ring`.
    fn trim(&mut self, ring: &mut VecDeque<f32>, frames: usize) {
        // more than three cycles is a backlog, not a buffer
        let cap = frames * 2 * 3;
        if ring.len() > cap {
            cut(ring, ring.len() - cap, 2);
        }
        self.min = self.min.min(ring.len().saturating_sub(frames * 2));
        self.cycles += 1;
        if self.cycles == 100 {
            // what never drained in 100 cycles is delay; a little stays for jitter, pairs stay whole
            cut(ring, self.min.saturating_sub(256) & !1, 2);
            *self = Self::default();
        }
    }
}

/// Drops the oldest `n` samples (whole frames of `ch` channels). The first 64 frames after the cut
/// blend in from the audio they replace, so it does not click.
fn cut(ring: &mut VecDeque<f32>, n: usize, ch: usize) {
    let fade = 64.min((ring.len() - n) / ch);
    for k in 0..fade * ch {
        let (old, w) = (ring[k], (k / ch) as f32 / fade as f32);
        ring[n + k] = old + (ring[n + k] - old) * w;
    }
    ring.drain(..n);
}

impl Mix {
    fn new() -> Self {
        Self {
            chat_denoise: ChatDenoise::new(),
            gains: [Smooth::new(0.0, 20.0); N],
            ducker: Ducker::new(),
            ch_eq: Default::default(),
            bass: [Biquad::low_shelf(BASS_FREQ, 0.0); 2],
            spec: dsp::Spectrum::new(),
            bass_db: 0.0,
            bass_head: 0.0,
            clarity: [clarity(); 2],
            leveler: [None; N],
            lev_mode: 0,
            limiter: Limiter::new(-1.0, 120.0),
            backlog: Default::default(),
            held: [(0.0, 0.0); N],
            live: [1.0; N],
        }
    }

    /// Pick up parameter changes once per buffer; coefficients only change when a value did.
    fn update(&mut self, p: &Params, frames: usize) {
        for c in 0..N {
            let gains: [f32; 10] = std::array::from_fn(|i| load(&p.ch_eq[c][i]));
            for e in &mut self.ch_eq[c] {
                e.set(&gains);
            }
        }
        let (db, head) = (load(&p.bass_db), load(&p.bass_head));
        if db != self.bass_db {
            // night mode keeps the channels' headroom and glides at 24 dB/s, half a second for full
            // bass. A change of the bass itself moves the headroom within 20 ms, so the shelf follows
            // at once: gliding behind it would overdrive the limiter for half a second
            let step = 24.0 * frames as f32 / dsp::RATE;
            self.bass_db = if head != self.bass_head { db } else { self.bass_db + (db - self.bass_db).clamp(-step, step) };
            for b in &mut self.bass {
                b.retune(Biquad::low_shelf(BASS_FREQ, self.bass_db));
            }
        }
        self.bass_head = head;
        let mode = p.auto_volume.load(Relaxed);
        if mode != self.lev_mode {
            self.lev_mode = mode;
            // the new mode starts from the gain the old one reached; off glides back to 0 dB first
            let next = Leveler::output_mode(mode).unwrap_or_else(Leveler::neutral);
            for lev in &mut self.leveler {
                *lev = Some(match lev {
                    Some(old) => next.follow(old),
                    None => next,
                });
            }
        }
        if mode == 0 && self.leveler.iter().flatten().all(Leveler::settled) {
            self.leveler = [None; N];
        }
    }
}

/// Microphone chain, owned by the capture stream's realtime callback:
/// gain, RNNoise in 10 ms frames, voice preset, gate, auto level, preset compression, limiter.
struct MicDsp {
    denoise: Box<DenoiseState<'static>>,
    inbuf: [f32; FRAME],
    filled: usize,
    frame_out: [f32; FRAME],
    voice: Chain5,
    voice_idx: u32,
    gate: Gate,
    agc: Agc,
    comp: Option<Leveler>,
    deess: DeEsser,
    deess_idx: u32,
    limiter: Limiter,
    gain: Smooth,
    vad: Smooth,
    /// gain, noise mode, gate and AGC switch the AGC's noise floor was learned with
    agc_seen: (u32, u32, bool, bool, u32),
    noise_was: bool,
    in_prev: f32,
    vad_held: u32,
    /// frames still muted after a new session: RNNoise's first output carries the last one's voice
    quiet: u32,
    stats: [f32; 4],
}

impl MicDsp {
    fn new() -> Self {
        Self {
            denoise: DenoiseState::new(),
            inbuf: [0.0; FRAME],
            filled: 0,
            frame_out: [0.0; FRAME],
            voice: dsp::voice_preset(0),
            voice_idx: 0,
            gate: Gate::new(),
            agc: Agc::voice(),
            comp: None,
            deess: DeEsser::new(1),
            deess_idx: 1,
            limiter: Self::limiter(),
            gain: Smooth::new(1.0, 20.0),
            vad: Smooth::new(1.0, 60.0),
            agc_seen: (0, 0, false, false, 0),
            noise_was: false,
            in_prev: 0.0,
            vad_held: 0,
            quiet: 0,
            stats: [0.0; 4],
        }
    }

    // -3 dBFS leaves headroom for the codecs of voice chat apps
    fn limiter() -> Limiter {
        Limiter::new(-3.0, 80.0)
    }

    /// Returns (processed peak, input peak after gain).
    fn process(&mut self, input: &[f32], p: &Params, out: &mut VecDeque<f32>, mut mon: Option<&mut VecDeque<f32>>) -> (f32, f32) {
        let v = p.mic_voice.load(Relaxed);
        if v != self.voice_idx {
            self.voice_idx = v;
            // new coefficients on the running filters, so switching presets mid-sentence does not click
            for (f, n) in self.voice.iter_mut().zip(dsp::voice_preset(v)) {
                f.retune(n);
            }
            self.comp = match (dsp::voice_comp(v), &self.comp) {
                (Some(n), Some(old)) => Some(n.follow(old)),
                (n, _) => n,
            };
            self.agc.makeup_db = self.comp.as_ref().map_or(0.0, |c| c.makeup());
        }
        let d = p.mic_deess.load(Relaxed);
        if d != self.deess_idx {
            // switched on it starts fresh, it was out of the path; between strengths it keeps its state
            if self.deess_idx == 0 { self.deess = DeEsser::new(d) } else { self.deess.set(d) }
            self.deess_idx = d;
        }
        let (target, noise) = (load(&p.mic_gain), p.mic_noise.load(Relaxed));
        if p.mic_fresh.swap(false, Relaxed) {
            // gliding from the last session's gain would send the first 80 ms of a muted microphone,
            // and the filters and the limiter's look-ahead still ring with the previous session.
            // The AGC keeps what it learned about the voice.
            self.gain.value = target;
            self.filled = 0;
            self.voice = dsp::voice_preset(self.voice_idx);
            self.comp = dsp::voice_comp(self.voice_idx);
            self.agc.makeup_db = self.comp.as_ref().map_or(0.0, |c| c.makeup());
            self.deess = DeEsser::new(self.deess_idx);
            self.limiter = Self::limiter();
            self.quiet = 2;
            self.agc.restart();
        }
        let (gate_on, agc_on) = (p.mic_gate.load(Relaxed), p.mic_agc.load(Relaxed));
        // each of these moves the noise floor in front of the AGC by up to 30 dB at once
        let seen = (target.to_bits(), noise, gate_on, agc_on, p.mic_level_gen.load(Relaxed));
        if seen != self.agc_seen {
            self.agc_seen = seen;
            self.agc.restart();
        }
        let (mut peak, mut in_peak) = (0f32, 0f32);
        for &x in input {
            let x = sanitize(x) * self.gain.next(target);
            in_peak = in_peak.max(x.abs());
            self.inbuf[self.filled] = x;
            self.filled += 1;
            if self.filled < FRAME {
                continue;
            }
            self.filled = 0;
            // RNNoise always runs while the microphone is open, so switching modes is instant and
            // never starts from a stale internal state. It works on 16-bit scale.
            let input = self.inbuf.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
            let mut scaled = self.inbuf;
            for s in &mut scaled {
                *s *= 32768.0;
            }
            let mut vad = self.denoise.process_frame(&mut self.frame_out, &scaled);
            let on = noise > 0;
            for (i, s) in self.frame_out.iter_mut().enumerate() {
                let (den, raw) = (*s / 32768.0, self.inbuf[i]);
                let (new, old) = if on { (den, raw) } else { (raw, den) };
                // switching RNNoise fades over one frame: its output runs about a frame behind the input
                let k = if on == self.noise_was { 1.0 } else { i as f32 / FRAME as f32 };
                *s = old + (new - old) * k;
            }
            self.noise_was = on;
            let heard = input.min(self.in_prev);
            self.in_prev = input;
            if !on {
                vad = 1.0;
            } else if heard > 1e-9 {
                let left = self.frame_out.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
                self.stats[0] = self.stats[0].max(1.0 - (left / heard).sqrt().min(1.0));
            }
            let speech = vad >= 0.5;
            // "strong" also ducks everything RNNoise does not classify as voice
            self.vad_held = if vad >= 0.5 { VAD_HOLD } else { self.vad_held.saturating_sub(1) };
            let vad_target = if noise == 2 && self.vad_held == 0 { 0.1 } else { 1.0 };
            let (mut power, mut before) = (0.0, 0.0);
            for s in &mut self.frame_out {
                let mut y = run5(&mut self.voice, sanitize(*s));
                before += y * y;
                if gate_on {
                    // with RNNoise running its voice detection is the better judge than loudness
                    y = self.gate.run_voice(y, noise == 0 || vad >= 0.5);
                }
                *s = y * self.vad.next(vad_target);
                power += *s * *s;
            }
            // the voice from what the gate let through, so typing it shut out never turns it up;
            // the noise floor from before the gate
            if gate_on {
                self.stats[1] = self.stats[1].max(self.gate.gain());
                self.stats[3] = self.gate.threshold();
            }
            if agc_on {
                self.agc.frame(power / FRAME as f32, before / FRAME as f32, if speech || self.gain.value != target { 0.0 } else { input });
            }
            for i in 0..FRAME {
                let mut y = self.frame_out[i];
                if agc_on {
                    y *= self.agc.gain();
                }
                if let Some(c) = &mut self.comp {
                    y *= c.gain(y);
                }
                // last before the limiter: compression and presence boosts push S sounds forward
                if d > 0 {
                    y = self.deess.run(y);
                    self.stats[2] = self.stats[2].max(self.deess.reduction());
                }
                let (mut y, _) = self.limiter.run(y, y, true);
                if self.quiet > 0 {
                    y = 0.0;
                }
                peak = peak.max(y.abs());
                if out.len() >= MIC_RING_MAX {
                    out.pop_front();
                }
                out.push_back(y);
                if let Some(m) = mon.as_deref_mut() {
                    if m.len() >= MIC_RING_MAX {
                        m.pop_front();
                    }
                    m.push_back(y);
                }
            }
            self.quiet = self.quiet.saturating_sub(1);
        }
        (peak, in_peak)
    }
}

/// The microphone fills its ring on another device's clock, so the reader follows the fill level at up to 0.5 % off speed.
#[derive(Default)]
struct Elastic {
    playing: bool,
    /// position of the next sample between ring[0] and ring[1]
    pos: f32,
    /// the sample before ring[0]
    prev: f32,
    speed: f32,
    low: usize,
    window: usize,
    extra: usize,
    clean: usize,
    frames: usize,
    /// reader frames since a read found the ring short while it still held samples
    stalled: Option<usize>,
    /// samples left to play out fading after the ring ran short, out of `fade`, and the fade-in after
    tail: usize,
    fade: usize,
    live: f32,
}

impl Elastic {
    /// Once per callback, before `next`, with the writer's samples per cycle. False means silence
    /// this time, nothing is taken.
    fn start(&mut self, ring: &mut VecDeque<f32>, frames: usize, block: usize) -> bool {
        let goal = frames + FRAME / 2 + self.extra;
        let block = block.div_ceil(FRAME).max(1) * FRAME;
        let mut len = ring.len();
        if !self.playing {
            if let Some(w) = &mut self.stalled {
                *w += frames;
            }
            if len < goal + FRAME {
                return false;
            }
            // a writer that refilled the ring right away was only late: keep more headroom from now on.
            // One that stopped (another device, a USB hiccup, suspend) says nothing about its timing
            let late = self.stalled.is_some_and(|w| w <= goal + FRAME + 2 * block);
            let extra = if late { (self.extra + FRAME).min(4 * FRAME) } else { self.extra };
            *self = Self { playing: true, low: usize::MAX, extra, frames, ..Self::default() };
        }
        // what this read takes, plus the interpolation's look-ahead
        if len < (self.pos + frames as f32 * (1.0 + self.speed)) as usize + 3 {
            // an empty ring is a paused microphone and a larger read a new quantum, neither is jitter
            self.stalled = (len > 0 && frames == self.frames).then_some(0);
            self.clean = 0;
            self.playing = false;
            // what is left plays out fading, so the dropout does not start with a click
            self.tail = len.min(frames);
            self.fade = self.tail;
            return false;
        }
        self.frames = frames;
        // two writer blocks can land between reads when the clocks slip past each other
        if len > goal + 2 * block + 4 * FRAME {
            // a stall left a backlog: jump instead of catching up for seconds
            cut(ring, len - goal - block, 1);
            len = ring.len();
        }
        self.low = self.low.min(len);
        self.window += frames;
        if self.window >= 24_000 {
            self.speed = ((self.low as f32 - goal as f32) / 96_000.0).clamp(-0.005, 0.005);
            self.low = usize::MAX;
            self.window = 0;
        }
        self.clean += frames;
        if self.clean >= 600 * 48_000 {
            self.extra = self.extra.saturating_sub(FRAME);
            self.clean = 0;
        }
        true
    }

    /// One output sample, `play` from `start`: a dropout fades out over what the ring still held and
    /// the sound fades back in afterwards, so neither edge clicks.
    fn sample(&mut self, ring: &mut VecDeque<f32>, play: bool) -> f32 {
        if !play {
            if self.tail == 0 {
                return 0.0;
            }
            let v = ring.pop_front().unwrap_or(0.0) * self.live * self.tail as f32 / self.fade as f32;
            self.tail -= 1;
            return v;
        }
        let y = self.next(ring) * self.live;
        self.live += (1.0 - self.live) * 0.01;
        y
    }

    fn next(&mut self, ring: &mut VecDeque<f32>) -> f32 {
        let x = |i: usize| ring.get(i).copied().unwrap_or(0.0);
        let (xm, x0, x1, x2, t) = (self.prev, x(0), x(1), x(2), self.pos);
        let y = x0 + 0.5 * t * (x1 - xm + t * (2.0 * xm - 5.0 * x0 + 4.0 * x1 - x2 + t * (3.0 * (x0 - x1) + x2 - xm)));
        self.pos += 1.0 + self.speed;
        while self.pos >= 1.0 {
            self.prev = ring.pop_front().unwrap_or(0.0);
            self.pos -= 1.0;
        }
        y
    }
}

/// target.object entries we own in WirePlumber's "default" metadata. Kept here so they can be
/// written again when WirePlumber restarts and its metadata comes back empty.
#[derive(Default)]
struct Router {
    // listener first so it is dropped before its proxy
    md: Option<(u32, MetadataListener, Metadata)>,
    targets: HashMap<u32, String>,
}

impl Router {
    fn set(&mut self, id: u32, target: &str) {
        // pipewire-rs panics on a NUL byte, inside a loop callback that aborts the core
        if target.contains('\0') {
            return;
        }
        if let Some((_, _, m)) = &self.md {
            m.set_property(id, "target.object", None, Some(target));
        }
        self.targets.insert(id, target.to_string());
    }
    fn clear(&mut self, id: u32) {
        if let Some((_, _, m)) = &self.md {
            m.set_property(id, "target.object", None, None);
        }
        self.targets.remove(&id);
    }
}

/// Audio sinks and sources as the registry reports them: the app's device pickers, the microphone
/// target, and a second running Mixpilot (its channels show up next to ours).
#[derive(serde::Serialize)]
struct Device {
    name: String,
    description: String,
    #[serde(skip)]
    sink: bool,
}

struct App {
    name: String,
    binary: String,
    node: String,
    channel: Option<usize>,
}

impl App {
    fn keys(&self) -> [Option<&str>; 3] {
        [Some(&self.binary), Some(&self.name), Some(&self.node)]
    }
    fn label(&self) -> &str {
        if !self.name.is_empty() { &self.name } else if !self.binary.is_empty() { &self.binary } else { &self.node }
    }
}

/// (time, key, args); the app turns key and args into a sentence in the user's language
type Events = Rc<RefCell<VecDeque<(String, &'static str, Vec<String>)>>>;

/// pw_stream_connect keeps a given target id as the stream property node.target for every later
/// connect, so after one pinned device "system default" would never apply again. Call while disconnected.
#[derive(Default)]
struct ClipGuard {
    clips: VecDeque<u64>,
    loud: u64,
    next: u64,
    steps: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Lower,
    Raise,
}

impl ClipGuard {
    fn tick(&mut self, tick: u64, peak: f32, free: bool) -> Option<Step> {
        if peak >= QUIET_PEAK {
            self.loud = tick;
        }
        if peak >= CLIP {
            self.clips.push_back(tick);
        }
        while self.clips.front().is_some_and(|&t| t + CLIP_WINDOW <= tick) {
            self.clips.pop_front();
        }
        if !free || tick < self.next {
            return None;
        }
        if self.clips.len() >= CLIP_TICKS {
            self.clips.clear();
            self.next = tick + 1000 / TICK_MS;
            return Some(Step::Lower);
        }
        if self.steps > 0 && tick >= self.loud + RAISE_AFTER {
            self.steps -= 1;
            self.loud = tick;
            return Some(Step::Raise);
        }
        None
    }
}

fn pactl(args: &[&str]) -> Option<String> {
    std::process::Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .inspect_err(|e| log!("pactl: {e}"))
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn crash_text(what: &str, trace: &str) -> String {
    let t = config::local_tm();
    let head = format!("mixpilot-core {} {:04}-{:02}-{:02} {:02}:{:02}:{:02}\n{what}\n", env!("CARGO_PKG_VERSION"), t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec);
    head + &trace.lines().take(40).collect::<Vec<_>>().join("\n") + "\n"
}

fn crash_file() -> std::path::PathBuf {
    let home = std::env::var_os("XDG_STATE_HOME").map(std::path::PathBuf::from);
    home.unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")).join("mixpilot/crash.log")
}

fn watch_sources(changed: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut delay = Duration::from_secs(1);
        loop {
            let started = std::time::Instant::now();
            let mut cmd = std::process::Command::new("pactl");
            cmd.arg("subscribe").env("LC_ALL", "C").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
            unsafe {
                std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                    Ok(())
                });
            }
            if let Ok(mut child) = cmd.spawn() {
                if let Some(out) = child.stdout.take() {
                    changed.store(true, Relaxed);
                    for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(Result::ok) {
                        if line.contains(" on source #") {
                            changed.store(true, Relaxed);
                        }
                    }
                }
                let _ = child.wait();
            }
            if started.elapsed() > Duration::from_secs(60) {
                delay = Duration::from_secs(1);
            }
            std::thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_secs(60));
        }
    });
}

fn input_volume(name: &str) -> Option<u32> {
    volume_percent(&pactl(&["get-source-volume", name])?)
}

fn change_input(name: &str, step: Step) -> bool {
    let Some(v) = input_volume(name) else { return false };
    if (step == Step::Lower && v <= INPUT_FLOOR) || (step == Step::Raise && v >= 100) {
        return false;
    }
    pactl(&["set-source-volume", name, if step == Step::Lower { "-3dB" } else { "+3dB" }]).is_some()
}

fn volume_percent(pactl_out: &str) -> Option<u32> {
    pactl_out.split('/').nth(1)?.trim().strip_suffix('%')?.parse().ok()
}

fn forget_target(s: &pw::stream::Stream) {
    let items = [c"node.target", c"target.object"].map(|k| spa::sys::spa_dict_item { key: k.as_ptr(), value: std::ptr::null() });
    let dict = spa::sys::spa_dict { flags: 0, n_items: items.len() as u32, items: items.as_ptr() };
    // a NULL value removes the key; dict and strings outlive the call
    unsafe { pw::sys::pw_stream_update_properties(s.as_raw_ptr(), &dict) };
}

fn local_time() -> (u32, u32) {
    let tm = config::local_tm();
    (tm.tm_hour as u32, tm.tm_min as u32)
}

/// Device names other apps show (Discord's microphone list) follow the system language.
fn german() -> bool {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).is_some_and(|v| v.starts_with("de"))
}

fn event(events: &Events, key: &'static str, args: &[&str]) {
    log!("{key} {args:?}");
    let (h, m) = local_time();
    let mut e = events.borrow_mut();
    // a program that opens one stream after another (a game's voice proxy) would fill the list with copies
    if e.back().is_some_and(|(_, k, a)| *k == key && a.iter().eq(args)) {
        return;
    }
    if e.len() >= 8 {
        e.pop_front();
    }
    e.push_back((format!("{h:02}:{m:02}"), key, args.iter().map(|a| a.to_string()).collect()));
}

/// Without XDG_RUNTIME_DIR (a cron job, some containers): the session's /run/user/<uid>, else a
/// private directory in /tmp. One that another user created or linked there first is never used.
fn runtime_dir() -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let uid = unsafe { libc::getuid() };
    let run = PathBuf::from(format!("/run/user/{uid}"));
    if private_dir(&run, uid) {
        return run;
    }
    let tmp = std::env::temp_dir().join(format!("mixpilot-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&tmp);
    if private_dir(&tmp, uid) {
        return tmp;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache").join(format!("mixpilot-run-{uid}"));
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&home);
    home
}

/// A real directory (no symlink) of this user that nobody else can enter.
fn private_dir(path: &std::path::Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
}

/// A second instance would create duplicate mixpilot_* nodes. The lock dies with the process.
/// Holds our PID for the app, which may not read /proc/<pid>/environ inside the snap.
fn single_instance(path: &Path) -> Option<std::fs::File> {
    // no truncate before the lock, a refused second instance must not wipe the running PID
    let mut file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    // the app probes the lock with a short shared lock many times a second; only a lock still held
    // after 200 ms means another core
    let mut tries = 0;
    while file.try_lock().is_err() {
        tries += 1;
        if tries == 20 {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = file.set_len(0).and_then(|_| write!(file, "{}", std::process::id()));
    Some(file)
}

fn fresh(path: &Path, secs: u64) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() < secs))
}

fn levels_json(l: &[f32; LV_LEN], mic_on: bool) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for (i, ch) in CHANNELS.iter().enumerate() {
        m.insert(ch.id.into(), serde_json::json!([l[2 * i], l[2 * i + 1]]));
    }
    m.insert("master".into(), serde_json::json!([l[LV_MASTER], l[LV_MASTER + 1]]));
    m.insert("mic".into(), serde_json::json!(if mic_on { l[LV_MIC] } else { -1.0 }));
    m.insert("mic_in".into(), serde_json::json!(if mic_on { l[LV_MIC_IN] } else { -1.0 }));
    // at full scale the device clipped before Mixpilot got the signal
    m.insert("mic_raw".into(), serde_json::json!(if mic_on { l[LV_MIC_RAW] } else { -1.0 }));
    let db = |gain: f32| (200.0 * gain.max(1e-3).log10()).round() / 10.0;
    m.insert("limiter_db".into(), serde_json::json!(db(1.0 - l[LV_LIMIT])));
    m.insert("duck_db".into(), serde_json::json!(db(1.0 - l[LV_DUCK])));
    // 0..1 over -60..0 dBFS, like the meters
    m.insert("spectrum".into(), serde_json::json!(l[LV_SPEC..].iter().map(|v| ((20.0 * v.max(1e-3).log10() + 60.0) / 60.0 * 100.0).round() / 100.0).collect::<Vec<_>>()));
    m.insert("mic_nr_db".into(), serde_json::json!(db(1.0 - l[LV_MIC_NR])));
    m.insert("mic_gate".into(), serde_json::json!(l[LV_MIC_GATE]));
    m.insert("mic_gate_thr".into(), serde_json::json!(l[LV_MIC_THR]));
    m.insert("mic_deess_db".into(), serde_json::json!(db(1.0 - l[LV_MIC_DEESS])));
    m.insert("mic_agc_db".into(), serde_json::json!(if mic_on && l[LV_MIC_AGC] > 0.0 { db(l[LV_MIC_AGC]) } else { 0.0 }));
    serde_json::Value::Object(m)
}

/// Atomic replace so the app never reads half a file.
fn write_atomic(path: &Path, data: &[u8]) -> bool {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, path).is_ok()
}

/// Setup failed once streams exist. Returning would drop their listeners before the streams
/// disconnect, while the data thread may still call them; the server cleans up after the exit.
fn die(e: impl std::fmt::Display) -> ! {
    log!("setup failed: {e}");
    std::process::exit(1)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // for the app's "reset everything": the defaults live here only
    if std::env::args().nth(1).as_deref() == Some("--default-config") {
        println!("{}", serde_json::to_string(&Config::default())?);
        return Ok(());
    }
    let run_dir = runtime_dir();
    let Some(lock_file) = single_instance(&run_dir.join("mixpilot.lock")) else {
        log!("already running");
        std::process::exit(3);
    };
    // Block INT/TERM before PipeWire spawns its threads. Otherwise the kernel may deliver the
    // signal to a data thread, whose default action kills the process without cleanup.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    // without XDG_RUNTIME_DIR (su, startx without logind) libpipewire would only look in /run/pipewire,
    // with an empty one in "/"
    if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|d| d.is_empty()) && std::env::var_os("PIPEWIRE_RUNTIME_DIR").is_none() && run_dir.join("pipewire-0").exists() {
        // SAFETY: no other thread exists yet, PipeWire starts its own below
        unsafe { std::env::set_var("PIPEWIRE_RUNTIME_DIR", &run_dir) };
    }
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None).inspect_err(|e| {
        let snap = if std::env::var_os("SNAP").is_some() { ", is the pipewire plug connected?" } else { "" };
        log!("cannot connect to PipeWire ({e}){snap}");
    })?;

    let path = config::path();
    let state_dir = run_dir.join("mixpilot");
    let _ = std::fs::create_dir_all(&state_dir);
    let cfg = Rc::new(RefCell::new(config::load_or_create(&path)));
    let night = Rc::new(Cell::new(cfg.borrow().auto && cfg.borrow().night.active_at(local_time().0)));
    let params = Arc::new(Params::default());
    params.apply(&cfg.borrow(), night.get());
    let levels = Arc::new(Levels::default());
    let events: Events = Rc::new(RefCell::new(VecDeque::new()));
    log!("config {}", path.display());
    let crashed = state_dir.join("crashed");
    if std::fs::remove_file(&crashed).is_ok() {
        event(&events, "core_crashed", &[]);
    }
    let before = std::panic::take_hook();
    let first = AtomicBool::new(true);
    std::panic::set_hook(Box::new(move |info| {
        if first.swap(false, Relaxed) {
            let file = crash_file();
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, crash_text(&info.to_string(), &std::backtrace::Backtrace::force_capture().to_string()));
            let _ = std::fs::write(&crashed, "");
        }
        before(info);
    }));

    // Set when the server connection or a channel fails: exit non-zero instead of hanging silently,
    // the app's watchdog starts a fresh instance.
    let failed = Rc::new(Cell::new(false));
    // the streams also go Unconnected when the core disconnects them on the way out
    let running = Rc::new(Cell::new(true));
    let fail = {
        let (failed, ml) = (failed.clone(), mainloop.downgrade());
        Rc::new(move |why: String| {
            log!("{why}");
            failed.set(true);
            if let Some(ml) = ml.upgrade() {
                ml.quit();
            }
        })
    };

    // All mix nodes share one driver (node.group) so the rings neither starve nor overflow,
    // and every node shares one link group so WirePlumber never links Mixpilot into itself.
    let rings: Arc<[Mutex<VecDeque<f32>>; N]> =
        Arc::new(std::array::from_fn(|_| Mutex::new(VecDeque::with_capacity(RING_MAX + 2))));
    let mic_out: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(MIC_RING_MAX + 1)));
    let mic_mon: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(MIC_RING_MAX + 1)));
    let stereo = format_pod(2);
    let mono = format_pod(1);
    let mut streams = Vec::new();
    let mut listeners = Vec::new();

    for (i, ch) in CHANNELS.iter().enumerate() {
        let stream = StreamRc::new(
            core.clone(),
            &format!("mixpilot-{}", ch.id),
            properties! {
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CLASS => "Audio/Sink",
                *pw::keys::NODE_NAME => ch.node_name(),
                // the only channel name that differs in German, shown in the desktop's sound settings
                *pw::keys::NODE_DESCRIPTION => format!("Mixpilot {}", if ch.id == "music" && german() { "Musik" } else { ch.label }),
                *pw::keys::NODE_GROUP => "mixpilot",
                *pw::keys::NODE_LINK_GROUP => "mixpilot",
                "priority.session" => "0",
            },
        ).unwrap_or_else(|e| die(e));
        let rings = rings.clone();
        let (fail, running) = (fail.clone(), running.clone());
        let l = stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, _, new| match new {
                StreamState::Error(e) => fail(format!("channel {} failed: {e}", CHANNELS[i].id)),
                // PipeWire removed the node; a channel cannot come back in place, so start over
                StreamState::Unconnected if running.get() => fail(format!("channel {} removed by PipeWire", CHANNELS[i].id)),
                _ => {}
            })
            .process(move |s, _| {
                let Some(mut buf) = s.dequeue_buffer() else { return };
                let Some(d) = buf.datas_mut().first_mut() else { return };
                let (off, size) = (d.chunk().offset() as usize, d.chunk().size() as usize);
                let Some(bytes) = d.data() else { return };
                let start = off.min(bytes.len());
                let end = start.saturating_add(size).min(bytes.len());
                // whole L/R frames only, and only the newest that fit, so pairs never shift
                let frames = (end - start) / 8;
                let keep = frames.min(RING_MAX / 2);
                let bytes = &bytes[start + (frames - keep) * 8..start + frames * 8];
                let samples = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
                if samples.clone().any(|v| v.abs() > QUIET) {
                    HEARD.store(true, Relaxed);
                } else if ASLEEP.load(Relaxed) {
                    return;
                }
                let mut ring = lock(&rings[i]);
                // drop oldest first so the push never grows past the preallocated capacity
                let over = (ring.len() + keep * 2).saturating_sub(RING_MAX);
                if over > 0 {
                    let n = over.min(ring.len());
                    cut(&mut ring, n, 2);
                }
                ring.extend(samples);
            })
            .register().unwrap_or_else(|e| die(e));
        stream.connect(
            spa::utils::Direction::Input,
            None,
            StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut [Pod::from_bytes(&stereo).unwrap()],
        ).unwrap_or_else(|e| die(e));
        streams.push(stream);
        listeners.push(l);
    }

    // The output device is chosen through the "default" metadata like any app stream (see the
    // timer), never through the system default.
    let output = StreamRc::new(
        core.clone(),
        "mixpilot-output",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Playback",
            *pw::keys::MEDIA_ROLE => "Music",
            *pw::keys::NODE_NAME => "mixpilot_output",
            *pw::keys::NODE_DESCRIPTION => "Mixpilot Output",
            *pw::keys::NODE_GROUP => "mixpilot",
            *pw::keys::NODE_LINK_GROUP => "mixpilot",
            *pw::keys::APP_NAME => "Mixpilot",
        },
    ).unwrap_or_else(|e| die(e));
    // No output device at all (headset unplugged, nothing else present) puts the stream into an
    // error state it never leaves by itself. Not fatal: the timer reconnects until one appears.
    let out_retry = Rc::new(Cell::new(false));
    let out_reported = Rc::new(Cell::new(false));
    let mut mix = Mix::new();
    let mut mon_el = Elastic::default();
    let (p, lv, out_rings, mon_ring) = (params.clone(), levels.clone(), rings.clone(), mic_mon.clone());
    let (retry, reported) = (out_retry.clone(), out_reported.clone());
    let sinks = streams.clone();
    let out_listener = output
        .add_local_listener_with_user_data(())
        // The channels are tied to the output only through the rings, so PipeWire cannot pass the
        // device's latency on to the apps by itself. Without it a video player does not know how
        // late its sound is heard, which shows with Bluetooth.
        .param_changed(move |_, _, id, pod| {
            if id != spa::param::ParamType::Latency.as_raw() {
                return;
            }
            if let Some(bytes) = pod.and_then(|p| app_latency(p.as_bytes())) {
                for s in &sinks {
                    let _ = s.update_params(&mut [Pod::from_bytes(&bytes).unwrap()]);
                }
            }
        })
        .state_changed(move |_, _, _, new| match new {
            StreamState::Error(e) => {
                if !reported.replace(true) {
                    log!("output: {e}, retrying until a device is available");
                }
                retry.set(true);
            }
            // Paused also shows up briefly before WirePlumber reports "no target", so only Streaming counts
            StreamState::Streaming if reported.replace(false) => log!("output connected again"),
            // PipeWire removed the node; the retry's own disconnect lands here too and clears it afterwards
            StreamState::Unconnected => retry.set(true),
            _ => {}
        })
        .process(move |s, _| {
            let Some(mut buf) = s.dequeue_buffer() else { return };
            let req = buf.requested() as usize;
            let Some(d) = buf.datas_mut().first_mut() else { return };
            let Some(bytes) = d.data() else { return };
            let mut frames = bytes.len() / 8;
            if req > 0 {
                frames = frames.min(req);
            }
            mix.update(&p, frames);
            let limit = p.limiter.load(Relaxed);
            let clarity = p.clarity.load(Relaxed);
            let ducking = load(&p.duck);
            let denoise = p.chat_denoise.load(Relaxed);
            let monitor = p.monitor.load(Relaxed);
            let targets: [f32; N] = std::array::from_fn(|i| load(&p.gain[i]));
            let mut locked: [_; N] = std::array::from_fn(|i| lock(&out_rings[i]));
            for (c, (b, ring)) in mix.backlog.iter_mut().zip(locked.iter_mut()).enumerate() {
                b.trim(ring, frames);
                if (1..frames * 2).contains(&ring.len()) {
                    SHORT[c].fetch_add(1, Relaxed);
                }
            }
            let mut mon = lock(&mon_ring);
            let mon_play = if monitor {
                mon_el.start(&mut mon, frames, p.mic_block.load(Relaxed))
            } else {
                mon.clear();
                mon_el = Elastic::default();
                false
            };
            let mut peaks = [0f32; LV_MASTER + 2];
            let mut limited = 0f32;
            let mut ducked = 0f32;
            let viewer = p.viewer.load(Relaxed);

            for f in 0..frames {
                let mut ch = [(0f32, 0f32); N];
                let mut chat = 0f32;
                for c in 0..N {
                    let g = mix.gains[c].next(targets[c]);
                    let (a, b) = if locked[c].len() >= 2 {
                        let k = mix.live[c];
                        mix.live[c] += (1.0 - k) * 0.01;
                        (sanitize(locked[c].pop_front().unwrap()) * k, sanitize(locked[c].pop_front().unwrap()) * k)
                    } else {
                        // an underrun: the last sample dies away within a millisecond and the sound
                        // fades back in over two, instead of two hard steps
                        mix.live[c] = 0.0;
                        (dsp::flush(mix.held[c].0 * 0.98), dsp::flush(mix.held[c].1 * 0.98))
                    };
                    mix.held[c] = (a, b);
                    // before the ducking listens, so the others' noise alone does not duck the game
                    let (a, b) = if c == 1 { mix.chat_denoise.run(a, b, denoise) } else { (a, b) };
                    if c == 1 && targets[1] > 0.0 {
                        chat = a.abs().max(b.abs());
                    }
                    let k = mix.leveler[c].as_mut().map_or(1.0, |lev| lev.gain(a.abs().max(b.abs())));
                    let (a, b) = (a * k, b * k);
                    // flat bands are skipped, a flat preset costs nothing
                    let [el, er] = &mut mix.ch_eq[c];
                    ch[c] = (el.run(a * g), er.run(b * g));
                }
                // someone talks in Chat: Game, Media and Music step back, Aux stays
                let duck = mix.ducker.run(chat, ducking);
                ducked = ducked.max(1.0 - duck);
                let (mut l, mut r) = (0.0f32, 0.0f32);
                for c in 0..N {
                    let k = if matches!(c, 0 | 2 | 3) { duck } else { 1.0 };
                    let (a, b) = (ch[c].0 * k, ch[c].1 * k);
                    peaks[c * 2] = peaks[c * 2].max(a.abs());
                    peaks[c * 2 + 1] = peaks[c * 2 + 1].max(b.abs());
                    l += a;
                    r += b;
                }
                l = mix.bass[0].run(sanitize(l));
                r = mix.bass[1].run(sanitize(r));
                // runs either way, so switching it on starts from the current sound, not an old state
                let (cl, cr) = (mix.clarity[0].run(l), mix.clarity[1].run(r));
                if clarity {
                    (l, r) = (cl, cr);
                }
                let v = mon_el.sample(&mut mon, mon_play);
                l += v * 0.8;
                r += v * 0.8;
                (l, r) = mix.limiter.run(l, r, limit);
                limited = limited.max(mix.limiter.reduction());
                if viewer {
                    mix.spec.run((l + r) * 0.5);
                }
                peaks[LV_MASTER] = peaks[LV_MASTER].max(l.abs());
                peaks[LV_MASTER + 1] = peaks[LV_MASTER + 1].max(r.abs());
                bytes[f * 8..f * 8 + 4].copy_from_slice(&l.to_le_bytes());
                bytes[f * 8 + 4..f * 8 + 8].copy_from_slice(&r.to_le_bytes());
            }
            drop(mon);
            drop(locked);
            for (i, v) in peaks.iter().enumerate() {
                lv.raise(i, *v);
            }
            lv.raise(LV_LIMIT, limited);
            lv.raise(LV_DUCK, ducked);
            for (i, v) in mix.spec.peak.iter_mut().enumerate() {
                lv.raise(LV_SPEC + i, std::mem::take(v));
            }
            let chunk = d.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 8;
            *chunk.size_mut() = (frames * 8) as u32;
        })
        .register().unwrap_or_else(|e| die(e));
    output.connect(
        spa::utils::Direction::Output,
        None,
        CONNECT_FLAGS,
        &mut [Pod::from_bytes(&stereo).unwrap()],
    ).unwrap_or_else(|e| die(e));

    // Virtual microphone "Mixpilot Mikrofon": apps record the processed voice from here.
    // Its own node.group and link group keep the microphone's clock apart from the output's:
    // a shared link group put both under one driver, so the headset had to be resampled to the
    // microphone's clock (crackling) whenever the microphone was open.
    let mic_src = StreamRc::new(
        core.clone(),
        "mixpilot-mic",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CLASS => "Audio/Source",
            *pw::keys::NODE_NAME => "mixpilot_mic",
            *pw::keys::NODE_DESCRIPTION => if german() { "Mixpilot Mikrofon" } else { "Mixpilot Microphone" },
            *pw::keys::NODE_GROUP => "mixpilot-mic",
            *pw::keys::NODE_LINK_GROUP => "mixpilot-mic",
            "priority.session" => "0",
        },
    ).unwrap_or_else(|e| die(e));
    // A stream node runs even without links (it always gets a driver), so its state says nothing
    // about listeners. Links whose output is this node are counted instead (registry below).
    let src_links: Rc<RefCell<HashSet<u32>>> = Rc::new(RefCell::new(HashSet::new()));
    let (src_out, src_p) = (mic_out.clone(), params.clone());
    let mut src_el = Elastic::default();
    let (src_fail, src_running) = (fail.clone(), running.clone());
    let src_listener = mic_src
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, new| {
            if matches!(new, StreamState::Unconnected) && src_running.get() {
                src_fail("Mixpilot microphone removed by PipeWire".into());
            }
        })
        .process(move |s, _| {
            let Some(mut buf) = s.dequeue_buffer() else { return };
            let req = buf.requested() as usize;
            let Some(d) = buf.datas_mut().first_mut() else { return };
            let Some(bytes) = d.data() else { return };
            let mut frames = bytes.len() / 4;
            if req > 0 {
                frames = frames.min(req);
            }
            let mut ring = lock(&src_out);
            let play = src_el.start(&mut ring, frames, src_p.mic_block.load(Relaxed));
            for f in 0..frames {
                let v = src_el.sample(&mut ring, play);
                bytes[f * 4..f * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            drop(ring);
            let chunk = d.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = 4;
            *chunk.size_mut() = (frames * 4) as u32;
        })
        .register().unwrap_or_else(|e| die(e));
    mic_src.connect(
        spa::utils::Direction::Output,
        None,
        StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
        &mut [Pod::from_bytes(&mono).unwrap()],
    ).unwrap_or_else(|e| die(e));

    // Microphone capture. Only connected while something needs it (an app records from
    // "Mixpilot Mikrofon", monitoring is on, or the app's microphone page is open), so the
    // desktop's microphone indicator is not lit all the time.
    let mic_in = StreamRc::new(
        core.clone(),
        "mixpilot-mic-in",
        properties! {
            *pw::keys::MEDIA_TYPE => "Audio",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Communication",
            *pw::keys::NODE_NAME => "mixpilot_mic_in",
            *pw::keys::NODE_DESCRIPTION => if german() { "Mixpilot Mikrofon-Eingang" } else { "Mixpilot Microphone Input" },
            *pw::keys::NODE_GROUP => "mixpilot-mic",
            *pw::keys::NODE_LINK_GROUP => "mixpilot-mic",
            *pw::keys::APP_NAME => "Mixpilot",
        },
    ).unwrap_or_else(|e| die(e));
    let mic_err = Rc::new(Cell::new(false));
    let mut mic_dsp = MicDsp::new();
    let (me, p, lv, mo, mm) = (mic_err.clone(), params.clone(), levels.clone(), mic_out.clone(), mic_mon.clone());
    let mic_listener = mic_in
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, new| {
            if let StreamState::Error(e) = new {
                log!("microphone: {e}");
                me.set(true);
            }
        })
        .process(move |s, _| {
            let Some(mut buf) = s.dequeue_buffer() else { return };
            let Some(d) = buf.datas_mut().first_mut() else { return };
            let (off, size) = (d.chunk().offset() as usize, d.chunk().size() as usize);
            let Some(bytes) = d.data() else { return };
            let start = off.min(bytes.len());
            let end = start.saturating_add(size).min(bytes.len());
            let frames = (end - start) / 8;
            p.mic_block.store(frames, Relaxed);
            let mut out = lock(&mo);
            let monitor = p.monitor.load(Relaxed);
            let mut mon = lock(&mm);
            let (mut peak, mut in_peak, mut raw) = (0f32, 0f32, 0f32);
            // a quantum above 2048 (raised max-quantum) comes in pieces, the stack buffer stays small
            for chunk in bytes[start..start + frames * 8].chunks(2048 * 8) {
                let mut input = [0f32; 2048];
                let n = chunk.len() / 8;
                // mixed here, not by PipeWire, so a microphone on one input of a stereo interface
                // reaches 1.0 for the clip check instead of 0.5
                for (i, f) in chunk.as_chunks::<8>().0.iter().enumerate() {
                    let l = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
                    let r = f32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                    raw = raw.max(l.abs()).max(r.abs());
                    input[i] = 0.5 * (l + r);
                }
                let (pk, ip) = mic_dsp.process(&input[..n], &p, &mut out, monitor.then_some(&mut *mon));
                peak = peak.max(pk);
                in_peak = in_peak.max(ip);
            }
            drop(mon);
            drop(out);
            lv.raise(LV_MIC, peak);
            lv.raise(LV_MIC_IN, in_peak);
            lv.raise(LV_MIC_RAW, raw);
            for (slot, v) in [LV_MIC_NR, LV_MIC_GATE, LV_MIC_DEESS, LV_MIC_THR].into_iter().zip(std::mem::take(&mut mic_dsp.stats)) {
                lv.raise(slot, v);
            }
            p.mic_peak.fetch_max(raw.to_bits(), Relaxed);
            if p.mic_agc.load(Relaxed) {
                lv.raise(LV_MIC_AGC, mic_dsp.agc.level());
            }
            for (a, v) in p.mic_diag.iter().zip(mic_dsp.agc.diag()) {
                put(a, v);
            }
        })
        .register().unwrap_or_else(|e| die(e));

    // Auto-routing binds each new stream once: the registry global lacks application.process.binary.
    let registry = core.get_registry_rc().unwrap_or_else(|e| die(e));
    let reg = registry.clone();
    let router: Rc<RefCell<Router>> = Rc::new(RefCell::new(Router::default()));
    let apps: Rc<RefCell<HashMap<u32, App>>> = Rc::new(RefCell::new(HashMap::new()));
    // listener first so it is dropped before its proxy
    let bound: Rc<RefCell<HashMap<u32, (NodeListener, Node)>>> = Rc::new(RefCell::new(HashMap::new()));
    let handled: Rc<RefCell<HashSet<u32>>> = Rc::new(RefCell::new(HashSet::new()));
    let (rt, ap, rcfg, b, h, ev) = (router.clone(), apps.clone(), cfg.clone(), bound.clone(), handled.clone(), events.clone());
    let (rt2, ap2, b2, h2) = (router.clone(), apps.clone(), bound.clone(), handled.clone());
    let (sl, sl2, src_node) = (src_links.clone(), src_links.clone(), mic_src.clone());
    let feeds: Rc<RefCell<HashMap<u32, (u32, u32)>>> = Rc::new(RefCell::new(HashMap::new()));
    let (fd, fd2) = (feeds.clone(), feeds.clone());
    // read here instead of from pw-dump, whose output changes between PipeWire versions
    let devices: Rc<RefCell<HashMap<u32, Device>>> = Rc::new(RefCell::new(HashMap::new()));
    let defaults: Rc<RefCell<[String; 2]>> = Rc::new(RefCell::new(Default::default()));
    let (dv, dv2, df) = (devices.clone(), devices.clone(), defaults.clone());
    let placed: Rc<RefCell<HashMap<u32, String>>> = Rc::new(RefCell::new(HashMap::new()));
    let (pl, pl2) = (placed.clone(), placed.clone());
    let _reg_listener = registry
        .add_listener_local()
        .global(move |obj| {
            let Some(props) = obj.props else { return };
            match obj.type_ {
                ObjectType::Metadata if props.get("metadata.name") == Some("default") => match reg.bind::<Metadata, _>(obj) {
                    Ok(m) => {
                        let (df, pl) = (df.clone(), pl.clone());
                        pl.borrow_mut().clear();
                        let listener = m
                            .add_listener_local()
                            .property(move |subject, key, _, value| {
                                match (key, value) {
                                    (Some("target.object"), Some(v)) => drop(pl.borrow_mut().insert(subject, v.to_string())),
                                    (Some("target.object") | None, _) => drop(pl.borrow_mut().remove(&subject)),
                                    _ => {}
                                }
                                if subject != pw::core::PW_ID_CORE {
                                    return 0;
                                }
                                // values look like {"name": "alsa_output..."}
                                let name = || {
                                    value
                                        .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok())
                                        .and_then(|v| v["name"].as_str().map(str::to_string))
                                        .unwrap_or_default()
                                };
                                match key {
                                    Some("default.audio.sink") => df.borrow_mut()[0] = name(),
                                    Some("default.audio.source") => df.borrow_mut()[1] = name(),
                                    None => *df.borrow_mut() = Default::default(),
                                    _ => {}
                                }
                                0
                            })
                            .register();
                        let mut r = rt.borrow_mut();
                        for (id, target) in r.targets.iter() {
                            m.set_property(*id, "target.object", None, Some(target));
                        }
                        r.md = Some((obj.id, listener, m));
                    }
                    Err(e) => log!("cannot bind metadata: {e}"),
                },
                ObjectType::Link => {
                    let node = |k| props.get(k).and_then(|v| v.parse::<u32>().ok());
                    let out_node = node("link.output.node");
                    if out_node.is_some_and(|n| n == src_node.node_id()) {
                        sl.borrow_mut().insert(obj.id);
                    }
                    if let (Some(o), Some(i)) = (out_node, node("link.input.node")) {
                        fd.borrow_mut().insert(obj.id, (o, i));
                    }
                }
                ObjectType::Node => {
                    let name = props.get("node.name").unwrap_or("");
                    let class = props.get("media.class");
                    if matches!(class, Some("Audio/Sink" | "Audio/Source")) {
                        let description = props.get("node.description").unwrap_or(name).to_string();
                        dv.borrow_mut().insert(obj.id, Device { name: name.to_string(), description, sink: class == Some("Audio/Sink") });
                    }
                    if name == "easyeffects_sink" {
                        event(&ev, "easyeffects", &[]);
                    }
                    if class != Some("Stream/Output/Audio") || name.starts_with("mixpilot") {
                        return;
                    }
                    let node: Node = match reg.bind(obj) {
                        Ok(n) => n,
                        Err(e) => return log!("cannot bind node {}: {e}", obj.id),
                    };
                    let (id, rt, ap, rcfg, h, ev) = (obj.id, rt.clone(), ap.clone(), rcfg.clone(), h.clone(), ev.clone());
                    let listener = node
                        .add_listener_local()
                        .info(move |info| {
                            let Some(p) = info.props() else { return };
                            if !h.borrow_mut().insert(id) {
                                return;
                            }
                            let s = |k: &str| p.get(k).unwrap_or("").to_string();
                            let mut app = App { name: s("application.name"), binary: s("application.process.binary"), node: s("node.name"), channel: None };
                            app.channel = rcfg.borrow().channel_for(&app.keys());
                            if let Some(ch) = app.channel {
                                rt.borrow_mut().set(id, &CHANNELS[ch].node_name());
                                event(&ev, "sorted", &[app.label(), CHANNELS[ch].label]);
                            }
                            ap.borrow_mut().insert(id, app);
                        })
                        .register();
                    b.borrow_mut().insert(obj.id, (listener, node));
                }
                _ => {}
            }
        })
        .global_remove(move |id| {
            // runs outside the proxies' own callbacks, so dropping them here is safe
            b2.borrow_mut().remove(&id);
            h2.borrow_mut().remove(&id);
            sl2.borrow_mut().remove(&id);
            fd2.borrow_mut().remove(&id);
            dv2.borrow_mut().remove(&id);
            ap2.borrow_mut().remove(&id);
            pl2.borrow_mut().remove(&id);
            let mut r = rt2.borrow_mut();
            r.targets.remove(&id);
            if r.md.as_ref().is_some_and(|(mid, ..)| *mid == id) {
                r.md = None;
            }
        })
        .register();

    // One 50 ms timer does all control work; stat() and a state file cost less than a socket at this traffic.
    // None: the first tick reads the file once more, which also catches a write since the start
    let last = Cell::new(None);
    // last text that loaded, and the tick since which the file has been unreadable
    let (good, broken) = (RefCell::new(None::<String>), Cell::new(None::<u64>));
    let ticks = Cell::new(0u64);
    let (out_ticks, quiet, settle) = (Cell::new(0u32), Cell::new(0u32), Cell::new(0u32));
    let (out_seen, out_want) = (Cell::new(u32::MAX), RefCell::new(None::<String>));
    let (mic_seen, mic_want) = (Cell::new(u32::MAX), RefCell::new(None::<String>));
    // ticks until a microphone that moved to another device counts as a new session
    let mic_moved = Cell::new(0u32);
    // the default source's name with input "", else the pinned device's id
    let mic_follow = RefCell::new(String::new());
    let (mic_on, mic_idle, mic_wait, mic_pinned) = (Cell::new(false), Cell::new(0u32), Cell::new(0u32), Cell::new(false));
    let mic_up = Cell::new(false);
    let (input_job, guard) = (Arc::new(AtomicU32::new(0)), RefCell::new(ClipGuard::default()));
    let (sys_level, seen_level, last_level) = (Arc::new(AtomicU32::new(u32::MAX)), Cell::new(None::<u32>), Cell::new(u32::MAX));
    let level_changed = Arc::new(AtomicBool::new(true));
    watch_sources(level_changed.clone());
    // failures in a row, the retry doubles up to 64 s; a minute of running or another input resets it
    let (mic_fails, mic_ok, mic_for) = (Cell::new(0u32), Cell::new(0u32), RefCell::new(String::new()));
    let mic_test = state_dir.join("mic-test");
    let viewer = state_dir.join("viewer");
    let spectrum = state_dir.join("spectrum");
    let state_file = state_dir.join("state.json");
    let (p, rcfg, rt, ap, ev, lv) = (params.clone(), cfg.clone(), router.clone(), apps.clone(), events.clone(), levels.clone());
    let (out, src_on, mic, merr, devs, defs) = (output.clone(), src_links.clone(), mic_in.clone(), mic_err.clone(), devices.clone(), defaults.clone());
    let (nightc, state_out) = (night.clone(), state_file.clone());
    let timer = mainloop.loop_().add_timer(move |_| {
        let tick = ticks.get() + 1;
        ticks.set(tick);

        // config
        let now = config::stamp(&path);
        if now != last.get() {
            last.set(now);
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
            match text.and_then(|t| config::parse(&t).map(|c| (c, t))) {
                Ok((c, t)) => {
                    broken.set(None);
                    *good.borrow_mut() = Some(t);
                    let n = c.auto && c.night.active_at(local_time().0);
                    p.apply(&c, n);
                    if n != nightc.get() {
                        nightc.set(n);
                        event(&ev, if n { "night_on" } else { "night_off" }, &[]);
                    }
                    // rules may have changed: move running apps where they belong now
                    let mut r = rt.borrow_mut();
                    for (id, app) in ap.borrow_mut().iter_mut() {
                        let ch = c.channel_for(&app.keys());
                        if ch != app.channel {
                            match ch {
                                Some(i) => {
                                    r.set(*id, &CHANNELS[i].node_name());
                                    event(&ev, "moved", &[app.label(), CHANNELS[i].label]);
                                }
                                None => {
                                    r.clear(*id);
                                    event(&ev, "direct", &[app.label()]);
                                }
                            }
                            app.channel = ch;
                        }
                    }
                    drop(r);
                    *rcfg.borrow_mut() = c;
                }
                Err(e) => {
                    log!("config not applied, keeping previous: {e}");
                    broken.set(Some(tick));
                }
            }
        }
        // an editor writing in place is done within milliseconds, a file broken for 1 s stays broken
        if broken.get().is_some_and(|t| tick - t >= 20) {
            broken.set(None);
            config::recover(&path, good.borrow().as_deref());
        }

        // night mode, checked every 10 s
        if tick.is_multiple_of(200) {
            let short: Vec<String> = (0..N).filter_map(|c| match SHORT[c].swap(0, Relaxed) {
                0 => None,
                n => Some(format!("{} {n}", CHANNELS[c].id)),
            }).collect();
            if !short.is_empty() {
                log!("short cycles in 10 s: {}", short.join(", "));
            }
            let n = rcfg.borrow().auto && rcfg.borrow().night.active_at(local_time().0);
            if n != nightc.get() {
                nightc.set(n);
                p.apply(&rcfg.borrow(), n);
                event(&ev, if n { "night_on" } else { "night_off" }, &[]);
            }
        }

        // device targets: "" follows the system default, a node.name pins it. Applied to every new
        // node id (reconnects) and whenever the setting changes; deleting the key also clears a
        // target WirePlumber may have restored from an earlier session.
        let sync = |id: u32, want: String, seen: &Cell<u32>, last_want: &RefCell<Option<String>>, what: &'static str| {
            let mut r = rt.borrow_mut();
            if id == u32::MAX || r.md.is_none() {
                return false;
            }
            let have = r.targets.get(&id).cloned().unwrap_or_default();
            let moved = placed.borrow_mut().remove(&id).is_some_and(|v| v != want);
            if seen.get() == id && have == want && !moved {
                return false;
            }
            let switch = seen.get() == id;
            seen.set(id);
            if want.is_empty() { r.clear(id) } else { r.set(id, &want) }
            drop(r);
            if last_want.borrow().as_deref() != Some(&want) {
                // an empty device name means the system default
                event(&ev, what, &[&want]);
                *last_want.borrow_mut() = Some(want);
            }
            // true when a running stream moves to another device
            switch
        };
        sync(out.node_id(), rcfg.borrow().output.clone(), &out_seen, &out_want, "output");
        // PipeWire can remove the capture node under a running stream; it then sits silent without an error
        let has_node = mic_on.get() && mic.node_id() != u32::MAX;
        if mic_up.replace(has_node) && !has_node && mic_on.get() {
            log!("microphone node removed by PipeWire");
            merr.set(true);
        }
        if mic_on.get() && sync(mic.node_id(), rcfg.borrow().input.clone(), &mic_seen, &mic_want, "input") {
            // WirePlumber moves the stream a moment later; until then the old device still delivers
            mic_moved.set(4);
        }
        // WirePlumber also moves it on its own when the system default changes (input "") or a pinned
        // microphone leaves and comes back; the core only sees which device that should be
        let follow = {
            let input = &rcfg.borrow().input;
            if input.is_empty() {
                defs.borrow()[1].clone()
            } else {
                devs.borrow().iter().find(|(_, d)| !d.sink && d.name == *input).map_or(String::new(), |(id, _)| id.to_string())
            }
        };
        if *mic_follow.borrow() != follow {
            if mic_on.get() && mic_moved.get() == 0 {
                log!("microphone follows {follow:?}");
                mic_moved.set(4);
            }
            mic_follow.replace(follow);
        }
        if mic_moved.get() > 0 {
            mic_moved.set(mic_moved.get() - 1);
            if mic_moved.get() == 0 {
                // the AGC's noise floor and the filters belong to the old microphone
                p.mic_fresh.store(true, Relaxed);
            }
        }

        // output reconnect, every 2 s while there is no device
        if out_retry.get() {
            out_ticks.set(out_ticks.get() + 1);
            if out_ticks.get() >= RETRY_TICKS {
                out_ticks.set(0);
                let _ = out.disconnect();
                out_retry.set(false);
                // a fresh connection is active
                ASLEEP.store(false, Relaxed);
                quiet.set(0);
                if let Err(e) = out.connect(spa::utils::Direction::Output, None, CONNECT_FLAGS, &mut [Pod::from_bytes(&stereo).unwrap()]) {
                    log!("output reconnect failed: {e}");
                    out_retry.set(true);
                }
            }
        }

        // hearing yourself needs the output as well
        if HEARD.swap(false, Relaxed) || rcfg.borrow().mic.monitor {
            quiet.set(0);
        } else {
            quiet.set(quiet.get() + 1);
        }
        let sleep = quiet.get() >= SLEEP_TICKS && !out_retry.get();
        if sleep != ASLEEP.load(Relaxed) && out.set_active(!sleep).is_ok() {
            ASLEEP.store(sleep, Relaxed);
            if !sleep {
                settle.set(4);
            }
        }
        // the channels start one by one after a wake-up, those partial cycles are no fault
        if settle.get() > 0 {
            settle.set(settle.get() - 1);
            SHORT.iter().for_each(|s| s.store(0, Relaxed));
        }

        // microphone on demand
        // leftovers would read as a late microphone and play stale voice on the next start
        let close_mic = || {
            let _ = mic.disconnect();
            lock(&mic_out).clear();
            lock(&mic_mon).clear();
            mic_on.set(false);
        };
        if mic_on.get() && mic_pinned.get() && rcfg.borrow().input.is_empty() {
            close_mic();
        }
        let mic_backoff = || {
            mic_wait.set(RETRY_TICKS << mic_fails.get().min(5));
            mic_fails.set(mic_fails.get() + 1);
            mic_ok.set(0);
        };
        if merr.replace(false) {
            close_mic();
            mic_backoff();
        }
        mic_wait.set(mic_wait.get().saturating_sub(1));
        if mic_on.get() {
            mic_ok.set(mic_ok.get() + 1);
            if mic_ok.get() >= 60_000 / TICK_MS as u32 {
                mic_fails.set(0);
            }
        }
        if *mic_for.borrow() != rcfg.borrow().input {
            *mic_for.borrow_mut() = rcfg.borrow().input.clone();
            mic_fails.set(0);
            mic_wait.set(0);
        }
        // without a real microphone WirePlumber hands the capture stream an output's monitor, which
        // would put the whole mix into the call as an echo
        let has_source = devs.borrow().values().any(|d| !d.sink && !d.name.starts_with("mixpilot"));
        if mic_on.get() && !has_source {
            close_mic();
            event(&ev, "mic_gone", &[]);
        }
        let wanted = has_source && (!src_on.borrow().is_empty() || rcfg.borrow().mic.monitor || fresh(&mic_test, 3));
        if wanted {
            mic_idle.set(0);
            if !mic_on.get() && mic_wait.get() == 0 {
                let input = rcfg.borrow().input.clone();
                let target = devs.borrow().iter().find(|(_, d)| !d.sink && d.name == input && !input.starts_with("mixpilot")).map(|(id, _)| *id);
                if target.is_none() {
                    forget_target(&mic);
                }
                mic_pinned.set(target.is_some());
                p.mic_fresh.store(true, Relaxed);
                match mic.connect(spa::utils::Direction::Input, target, CONNECT_FLAGS, &mut [Pod::from_bytes(&stereo).unwrap()]) {
                    Ok(()) => {
                        mic_on.set(true);
                        mic_seen.set(u32::MAX);
                        event(&ev, "mic_active", &[]);
                    }
                    Err(e) => {
                        log!("microphone connect failed: {e}");
                        mic_backoff();
                    }
                }
            }
        } else if mic_on.get() {
            mic_idle.set(mic_idle.get() + 1);
            if mic_idle.get() >= RETRY_TICKS {
                close_mic();
                event(&ev, "mic_paused", &[]);
            }
        }

        let ours = matches!(input_job.load(Relaxed), 1..=3);
        match input_job.load(Relaxed) {
            2 => {
                guard.borrow_mut().steps += 1;
                event(&ev, "mic_lowered", &[]);
                input_job.store(0, Relaxed);
            }
            3 => input_job.store(0, Relaxed),
            _ => {}
        }
        let now = sys_level.load(Relaxed);
        if now != u32::MAX && (last_level.get() == u32::MAX || now.abs_diff(last_level.get()) >= 3) {
            if last_level.get() != u32::MAX {
                p.mic_level_gen.fetch_add(1, Relaxed);
                if !ours {
                    guard.borrow_mut().steps = 0;
                }
            }
            last_level.set(now);
        }
        let peak = f32::from_bits(p.mic_peak.swap(0, Relaxed));
        if seen_level.get().is_none() {
            seen_level.set(Some(p.mic_level.load(Relaxed)));
        }
        let dev = if mic_on.get() {
            let node = mic.node_id();
            feeds
                .borrow()
                .values()
                .filter(|(_, i)| *i == node)
                .find_map(|(o, _)| devs.borrow().get(o).filter(|d| !d.sink && !d.name.starts_with("mixpilot")).map(|d| d.name.clone()))
        } else {
            None
        };
        let moved = dev.as_ref().is_some_and(|d| *lock(&p.mic_dev) != *d);
        if moved && let Some(d) = &dev {
            *lock(&p.mic_dev) = d.clone();
            p.apply(&rcfg.borrow(), nightc.get());
            p.mic_level_gen.fetch_add(1, Relaxed);
            seen_level.set(Some(p.mic_level.load(Relaxed)));
            sys_level.store(u32::MAX, Relaxed);
            last_level.set(u32::MAX);
            level_changed.store(true, Relaxed);
            *guard.borrow_mut() = ClipGuard::default();
        }
        let want = p.mic_level.load(Relaxed);
        let free = input_job.load(Relaxed) == 0;
        let step = if dev.is_some() && p.mic_agc.load(Relaxed) {
            guard.borrow_mut().tick(tick, peak, free)
        } else {
            let mut g = guard.borrow_mut();
            g.loud = tick;
            g.clips.clear();
            None
        };
        if let Some(name) = dev.filter(|_| free) {
            let sys = sys_level.load(Relaxed);
            let set = want != u32::MAX && seen_level.replace(Some(want)) != Some(want) && want != sys.min(100);
            let (job, level, pp) = (input_job.clone(), sys_level.clone(), p.clone());
            let read = move |name: &str| {
                let v = input_volume(name).unwrap_or(u32::MAX);
                let same = *lock(&pp.mic_dev) == name;
                if same {
                    level.store(v, Relaxed);
                }
                same
            };
            if set {
                guard.borrow_mut().steps = 0;
                input_job.store(1, Relaxed);
                std::thread::spawn(move || {
                    pactl(&["set-source-volume", &name, &format!("{want}%")]);
                    read(&name);
                    job.store(0, Relaxed);
                });
            } else if let Some(step) = step {
                input_job.store(1, Relaxed);
                std::thread::spawn(move || {
                    let done = change_input(&name, step) && read(&name);
                    job.store(if !done { 0 } else if step == Step::Lower { 2 } else { 3 }, Relaxed);
                });
            } else if level_changed.swap(false, Relaxed) || tick.is_multiple_of(600) {
                input_job.store(4, Relaxed);
                std::thread::spawn(move || {
                    read(&name);
                    job.store(0, Relaxed);
                });
            }
        }

        // state for the app: meters, apps, events; 20 Hz only while a window shows them
        let watched = fresh(&viewer, 3);
        p.viewer.store(watched && fresh(&spectrum, 3), Relaxed);
        if !watched && !tick.is_multiple_of(20) {
            return;
        }
        let l = lv.take();
        let mut list: Vec<_> = ap
            .borrow()
            .values()
            .map(|a| {
                serde_json::json!({
                    "name": a.label(),
                    "key": if a.binary.is_empty() { a.label().to_lowercase() } else { a.binary.to_lowercase() },
                    "channel": a.channel.map(|c| CHANNELS[c].id),
                })
            })
            .collect();
        // one row per key (two Wine games share wine64-preloader), then by name for the list
        list.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()).then(a["name"].as_str().cmp(&b["name"].as_str())));
        list.dedup_by(|a, b| a["key"] == b["key"]);
        list.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let dl = devs.borrow();
        let hw = |sink: bool| {
            let mut v: Vec<&Device> = dl.values().filter(|d| d.sink == sink && !d.name.starts_with("mixpilot")).collect();
            v.sort_by(|a, b| a.description.cmp(&b.description));
            v
        };
        let def = defs.borrow();
        let state = serde_json::json!({
            // the app replaces a running core whose protocol differs (old version after an update)
            "proto": STATE_PROTO,
            "levels": levels_json(&l, mic_on.get()),
            "mic_active": mic_on.get(),
            "mic_level": Some(sys_level.load(Relaxed)).filter(|v| *v != u32::MAX && mic_on.get()),
            "mic_device": Some(lock(&p.mic_dev).clone()).filter(|d| !d.is_empty()),
            "mic_diag": {
                "floor": load(&p.mic_diag[0]),
                "hiss": load(&p.mic_diag[1]),
                "limit": load(&p.mic_diag[2]),
                "clips": guard.borrow().clips.len(),
                "steps": guard.borrow().steps,
            },
            "apps": list,
            "devices": {
                "sinks": hw(true),
                "sources": hw(false),
                "default_sink": def[0],
                "default_source": def[1],
                "duplicate": dl.values().filter(|d| d.name == "mixpilot_game").count() > 1,
            },
            "events": ev.borrow().iter().map(|(t, k, a)| serde_json::json!({"time": t, "key": k, "args": a})).collect::<Vec<_>>(),
        });
        if let Ok(bytes) = serde_json::to_vec(&state)
            && !write_atomic(&state_out, &bytes)
        {
            let _ = lock_file.set_modified(std::time::SystemTime::now());
        }
    });
    timer.update_timer(Some(Duration::from_millis(TICK_MS)), Some(Duration::from_millis(TICK_MS)));

    let quit = |ml: pw::main_loop::MainLoopWeak| {
        move || {
            if let Some(ml) = ml.upgrade() {
                ml.quit();
            }
        }
    };
    let _sigint = mainloop.loop_().add_signal_local(pw::loop_::Signal::INT, quit(mainloop.downgrade()));
    let _sigterm = mainloop.loop_().add_signal_local(pw::loop_::Signal::TERM, quit(mainloop.downgrade()));

    let core_fail = fail.clone();
    let _core_listener = core
        .add_listener_local()
        // "unknown resource" answers the release of a node PipeWire already removed; the timer handles that loss
        .error(move |id, _seq, res, msg| match (id, -res) {
            (pw::core::PW_ID_CORE, libc::ENOENT) => log!("PipeWire error ({res}: {msg})"),
            (pw::core::PW_ID_CORE, _) => core_fail(format!("PipeWire connection lost ({res}: {msg})")),
            _ => {}
        })
        .register();

    log!("running");
    mainloop.run();
    running.set(false);
    // Disconnect first so the data threads are out of our process callbacks before the listeners go.
    for s in &streams {
        let _ = s.disconnect();
    }
    let _ = output.disconnect();
    let _ = mic_in.disconnect();
    let _ = mic_src.disconnect();
    drop((out_listener, listeners, mic_listener, src_listener));
    drop(timer);
    drop((output, streams, mic_in, mic_src));
    let _ = std::fs::remove_file(&state_file);
    if failed.get() {
        log!("stopped after failure");
        std::process::exit(2);
    }
    log!("stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ClipGuard, Step, RAISE_AFTER};
    use std::collections::VecDeque;

    #[test]
    fn clip_guard_ignores_a_single_bump_and_gives_back_when_quiet() {
        let mut g = ClipGuard::default();
        assert_eq!(g.tick(1, 1.0, true), None, "one clipped tick is a bump");
        assert_eq!((2..200).find_map(|t| g.tick(t, 0.1, true)), None);
        let hits: Vec<_> = (200..260).filter_map(|t| g.tick(t, if t % 5 == 0 { 1.0 } else { 0.5 }, true).map(|s| (t, s))).collect();
        assert_eq!(hits, [(210, Step::Lower), (230, Step::Lower), (250, Step::Lower)], "clipping speech, at most once a second");
        assert_eq!((300..303).find_map(|t| g.tick(t, 1.0, false)), None, "nothing while another change runs");
        assert_eq!(g.tick(303, 0.5, true), Some(Step::Lower), "but what clipped meanwhile counts");
        g.steps = 3;
        assert_eq!((304..304 + RAISE_AFTER - 1).find_map(|t| g.tick(t, if t == 400 { 0.6 } else { 0.4 }, true)), None, "a loud word restarts the wait");
        assert_eq!(g.tick(400 + RAISE_AFTER, 0.4, true), Some(Step::Raise), "normal speech does not hold it down");
        g.steps = 0;
        assert_eq!((500 + RAISE_AFTER..500 + 3 * RAISE_AFTER).find_map(|t| g.tick(t, 0.0, true)), None, "never above where it started");
    }

    #[test]
    fn crash_file_names_the_version_and_keeps_the_trace_short() {
        let text = super::crash_text("panicked at src/main.rs:1:1:\nboom", &"frame\n".repeat(200));
        assert!(text.starts_with(concat!("mixpilot-core ", env!("CARGO_PKG_VERSION"), " ")) && text.contains("boom"));
        assert_eq!(text.lines().count(), 43);
    }

    #[test]
    fn reads_the_source_volume_from_pactl() {
        let out = "Volume: front-left: 39322 /  60% / -13.31 dB,   front-right: 39322 /  60% / -13.31 dB\n        balance 0.00\n";
        assert_eq!(super::volume_percent(out), Some(60));
        assert_eq!(super::volume_percent("Volume: mono: 65536 / 100% / 0.00 dB\n"), Some(100));
        assert_eq!(super::volume_percent(""), None);
    }

    #[test]
    fn repeated_events_are_listed_once() {
        let ev = super::Events::default();
        for _ in 0..8 {
            super::event(&ev, "sorted", &["WowVoiceProxy.exe", "Game"]);
        }
        super::event(&ev, "sorted", &["Discord", "Chat"]);
        super::event(&ev, "sorted", &["WowVoiceProxy.exe", "Game"]);
        let keys: Vec<_> = ev.borrow().iter().map(|(_, _, a)| a[0].clone()).collect();
        assert_eq!(keys, ["WowVoiceProxy.exe", "Discord", "WowVoiceProxy.exe"]);
    }

    #[test]
    fn runtime_dir_fallback_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let uid = unsafe { libc::getuid() };
        let dir = std::env::temp_dir().join(format!("mixpilot-private-test-{}", std::process::id()));
        let link = dir.with_extension("link");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        assert!(super::private_dir(&dir, uid));
        assert!(!super::private_dir(&link, uid), "a symlink is never ours");
        assert!(!super::private_dir(&dir, uid + 1), "another owner");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!super::private_dir(&dir, uid), "others can enter");
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn refused_second_instance_keeps_pid() {
        let path = std::env::temp_dir().join(format!("mixpilot-lock-test-{}", std::process::id()));
        let held = super::single_instance(&path).expect("first lock");
        assert!(super::single_instance(&path).is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), std::process::id().to_string());
        drop(held);
        let _ = std::fs::remove_file(&path);
    }

    /// The microphone ring between two clocks: the capture side pushes whole 480-sample blocks once
    /// per `qi` cycle on a clock `ppm` off, the reader takes `qo` per cycle; every callback runs up
    /// to `jitter` seconds late. The signal is a slow ramp, so a skipped or repeated stretch shows as
    /// a jump. Returns callbacks with a dropout or a jump after 3 s of settling, and the mean fill.
    fn simulate(qi: usize, qo: usize, ppm: f64, jitter: f64, secs: f64, mut read: impl FnMut(&mut VecDeque<f32>, &mut [f32]) -> bool) -> (usize, f64) {
        use super::{FRAME, MIC_RING_MAX};
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let (pin, pout) = (qi as f64 / (48_000.0 * (1.0 + ppm * 1e-6)), qo as f64 / 48_000.0);
        let (mut tin, mut tout, mut jin, mut jout) = (0.0, 0.0, rand() * jitter, rand() * jitter);
        let (mut ring, mut out) = (VecDeque::new(), vec![0f32; qo]);
        let (mut acc, mut n, mut last) = (0usize, 0usize, None::<f32>);
        let (mut bad_reads, mut fill, mut reads) = (0, 0.0, 0);
        let step = 1.0 / 4800.0;
        while tout < secs {
            if tin + jin <= tout + jout {
                acc += qi;
                for _ in 0..acc / FRAME * FRAME {
                    if ring.len() >= MIC_RING_MAX {
                        ring.pop_front();
                    }
                    ring.push_back((n % 4800) as f32 * step);
                    n += 1;
                }
                acc %= FRAME;
                tin += pin;
                jin = rand() * jitter;
                continue;
            }
            let settled = tout > 3.0;
            if settled {
                fill += ring.len() as f64;
                reads += 1;
            }
            let mut bad = !read(&mut ring, &mut out);
            if bad {
                last = None;
            } else {
                for &y in &out {
                    if let Some(p) = last {
                        let inner = |v: f32| (0.01..0.99).contains(&v);
                        if inner(p) && inner(y) && !(0.5 * step..1.5 * step).contains(&(y - p)) {
                            bad = true;
                        }
                    }
                    last = Some(y);
                }
            }
            if settled && bad {
                bad_reads += 1;
            }
            tout += pout;
            jout = rand() * jitter;
        }
        (bad_reads, fill / reads as f64)
    }

    fn elastic_run(qi: usize, qo: usize, ppm: f64, jitter: f64) -> (usize, f64) {
        let mut el = super::Elastic::default();
        let (bad, fill) = simulate(qi, qo, ppm, jitter, 300.0, |ring, out| {
            if !el.start(ring, out.len(), qi) {
                out.fill(0.0);
                return false;
            }
            out.iter_mut().for_each(|o| *o = el.next(ring));
            true
        });
        println!("in {qi} out {qo} {ppm:+} ppm jitter {:.0} ms: {bad} bad reads in 5 min, mean fill {fill:.0}", jitter * 1000.0);
        (bad, fill)
    }

    #[test]
    fn microphone_ring_survives_two_clocks() {
        for (qi, qo, ppm, jitter) in [(1024, 1024, 0.0, 0.0), (1024, 1024, 200.0, 0.001), (1024, 1024, -200.0, 0.001), (256, 1024, 500.0, 0.001), (1024, 256, -500.0, 0.001), (480, 2048, 100.0, 0.002), (1024, 1024, 0.0, 0.003)] {
            let (bad, fill) = elastic_run(qi, qo, ppm, jitter);
            // one dropout may teach it the headroom, after that it has to hold, at most ~40 ms behind
            assert!(bad <= 2, "{bad} bad reads with in {qi} out {qo} {ppm} ppm");
            assert!(fill < qo as f64 + 2000.0, "mean fill {fill:.0} with in {qi} out {qo} {ppm} ppm");
        }
    }

    #[test]
    fn microphone_ring_blends_dropouts_and_jumps() {
        let sine = |t: usize| 0.5 * (std::f32::consts::TAU * 440.0 * t as f32 / 48_000.0).sin();
        let (mut el, mut ring, mut t, mut out) = (super::Elastic::default(), VecDeque::new(), 0usize, Vec::new());
        // steady blocks, a writer pause of three cycles (dropout), then a stall's backlog of 14 blocks (jump)
        for cycle in 0..60 {
            let blocks = match cycle {
                20..=22 => 0,
                40 => 14,
                _ => 1,
            };
            for _ in 0..blocks * 480 {
                ring.push_back(sine(t));
                t += 1;
            }
            let play = el.start(&mut ring, 480, 480);
            out.extend((0..480).map(|_| el.sample(&mut ring, play)));
        }
        // the sine's own steepest step is 0.029
        let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.06, "{worst}");
    }

    #[test]
    fn microphone_ring_does_not_grow_after_outages() {
        // the capture side stops for 100 ms every 30 s (another device, a USB hiccup): no extra latency
        let mut el = super::Elastic::default();
        let mut ring = VecDeque::new();
        let mut out = [0f32; 1024];
        for cycle in 0..20_000 {
            if cycle % 1400 < 1395 {
                ring.extend([0.5f32; 1024]);
            }
            if el.start(&mut ring, 1024, 1024) {
                out.iter_mut().for_each(|o| *o = el.next(&mut ring));
            }
        }
        assert_eq!(el.extra, 0, "headroom grew to {} samples", el.extra);
    }

    #[test]
    fn bass_glides_only_where_the_headroom_stays() {
        let (p, mut mix) = (super::Params::default(), super::Mix::new());
        let set = |db: f32, head: f32| (super::put(&p.bass_db, db), super::put(&p.bass_head, head));
        set(12.0, 12.0);
        mix.update(&p, 1024);
        assert_eq!(mix.bass_db, 12.0);
        // night mode: same headroom, the shelf glides about 0.5 dB per 1024 frames
        set(0.0, 12.0);
        mix.update(&p, 1024);
        assert!((mix.bass_db - 11.488).abs() < 0.01, "{}", mix.bass_db);
        // the bass itself turned off: the headroom jumps, so the shelf follows at once
        set(0.0, 0.0);
        mix.update(&p, 1024);
        assert_eq!(mix.bass_db, 0.0);
    }

    #[test]
    fn backlog_drains_left_over_delay() {
        let q = 1024;
        let run = |start: usize| {
            let (mut b, mut ring) = (super::Backlog::default(), VecDeque::from(vec![0.0; start]));
            for _ in 0..200 {
                b.trim(&mut ring, q);
                ring.drain(..q * 2);
                ring.extend(std::iter::repeat_n(0.0, q * 2));
            }
            ring.len()
        };
        // a stall left three cycles; afterwards the apps write exactly what the output reads
        assert_eq!(run(q * 2 * 3), q * 2 + 256);
        // the usual one cycle is left alone
        assert_eq!(run(q * 2), q * 2);
        // the cut blends: a 440 Hz sine read across it never jumps more than its own slope allows
        let (mut b, mut ring) = (super::Backlog::default(), VecDeque::new());
        let mut t = 0usize;
        let mut write = |ring: &mut VecDeque<f32>, n: usize| {
            for _ in 0..n {
                let v = 0.5 * (std::f32::consts::TAU * 440.0 * t as f32 / 48_000.0).sin();
                ring.extend([v, v]);
                t += 1;
            }
        };
        write(&mut ring, q * 3);
        let mut out = Vec::new();
        for _ in 0..120 {
            b.trim(&mut ring, q);
            out.extend(ring.drain(..q * 2).step_by(2));
            write(&mut ring, q);
        }
        let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.06, "{worst}");
        // a quantum drop from 1024 to 256 cuts down to three short cycles, blended the same way
        let (mut b, mut ring) = (super::Backlog::default(), VecDeque::new());
        write(&mut ring, q);
        b.trim(&mut ring, q);
        let mut out: Vec<f32> = ring.drain(..q * 2).step_by(2).collect();
        write(&mut ring, q);
        for _ in 0..8 {
            b.trim(&mut ring, 256);
            assert!(ring.len() <= 256 * 2 * 3);
            out.extend(ring.drain(..256 * 2).step_by(2));
            write(&mut ring, 256);
        }
        let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.06, "{worst}");
    }

    #[test]
    fn chat_denoise_removes_steady_noise_and_is_exact_when_off() {
        let mut d = crate::ChatDenoise::new();
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / 8_388_608.0 * 0.1 - 0.1
        };
        // a fan: noise that falls off above a few hundred hertz
        let mut low = 0f32;
        let mut noise = || {
            low += (noise() - low) * 0.05;
            low
        };
        assert_eq!(d.run(0.3, -0.2, false), (0.3, -0.2));
        let (mut dry, mut wet) = (0f32, 0f32);
        for i in 0..96_000 {
            let x = noise();
            let (l, r) = d.run(x, x, true);
            assert!(l.is_finite() && r.is_finite());
            if i >= 48_000 {
                dry += x * x;
                wet += l * l;
            }
        }
        assert!(wet < dry * 0.1, "hiss down by less than 10 dB: {}", wet / dry);
        // off again: after the blend the sound passes untouched
        for _ in 0..2 * crate::FRAME {
            d.run(0.1, 0.1, false);
        }
        assert_eq!(d.run(0.3, -0.2, false), (0.3, -0.2));
    }

    #[test]
    fn apps_get_the_device_latency_plus_our_own() {
        use crate::spa::{self, sys::*};
        use crate::{app_latency, Cursor, Object, PodSerializer, Value};
        let pod = |dir: u32| {
            let prop = |key, value| spa::pod::Property { key, flags: spa::pod::PropertyFlags::empty(), value };
            let o = Object {
                type_: SPA_TYPE_OBJECT_ParamLatency,
                id: SPA_PARAM_Latency,
                properties: vec![
                    prop(SPA_PARAM_LATENCY_direction, Value::Id(spa::utils::Id(dir))),
                    prop(SPA_PARAM_LATENCY_minQuantum, Value::Float(1.0)),
                    prop(SPA_PARAM_LATENCY_maxQuantum, Value::Float(1.0)),
                    prop(SPA_PARAM_LATENCY_minRate, Value::Int(512)),
                    prop(SPA_PARAM_LATENCY_maxRate, Value::Int(512)),
                    prop(SPA_PARAM_LATENCY_minNs, Value::Long(150_000_000)),
                ],
            };
            PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(o)).unwrap().0.into_inner()
        };
        let out = app_latency(&pod(SPA_DIRECTION_INPUT)).expect("device latency");
        let (_, Value::Object(o)) = spa::pod::deserialize::PodDeserializer::deserialize_any_from(&out).unwrap() else { panic!() };
        let get = |k| o.properties.iter().find(|p| p.key == k).map(|p| p.value.clone());
        assert_eq!(get(SPA_PARAM_LATENCY_minQuantum), Some(Value::Float(2.0)));
        assert_eq!(get(SPA_PARAM_LATENCY_minRate), Some(Value::Int(512 + 48)));
        assert_eq!(get(SPA_PARAM_LATENCY_maxRate), Some(Value::Int(512 + 48 + 128)));
        // a Bluetooth device's own delay passes through untouched
        assert_eq!(get(SPA_PARAM_LATENCY_minNs), Some(Value::Long(150_000_000)));
        // the apps' side is none of the channels' business
        assert!(app_latency(&pod(SPA_DIRECTION_OUTPUT)).is_none());
        assert!(app_latency(b"junk").is_none());
    }

    #[test]
    fn microphone_starts_silent_and_noise_switch_fades() {
        use std::sync::atomic::Ordering::Relaxed;
        let p = super::Params::default();
        super::put(&p.mic_gain, 1.0);
        p.mic_fresh.store(true, Relaxed);
        let mut mic = super::MicDsp::new();
        let mut out = VecDeque::new();
        let x = |i: usize| 0.3 * (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin();
        for b in 0..100 {
            if b == 50 {
                p.mic_noise.store(1, Relaxed);
            }
            let block: Vec<f32> = (b * 480..b * 480 + 480).map(x).collect();
            mic.process(&block, &p, &mut out, None);
        }
        let y: Vec<f32> = out.into_iter().collect();
        // a new session starts with two silent frames, RNNoise's first output is the last session's
        assert!(y[..960].iter().all(|v| *v == 0.0));
        assert!(y[960..1440].iter().any(|v| v.abs() > 0.1));
        // RNNoise switched on mid-sentence: a hard switch jumps by up to 0.6, a 0.3 sine moves 0.02 per sample
        let worst = y[23_000..26_000].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(worst < 0.05, "{worst}");
    }

    #[test]
    fn microphone_ring_keeps_large_blocks() {
        for (qi, qo, ppm, jitter) in [(4096, 1024, 200.0, 0.001), (8192, 1024, -200.0, 0.001), (4096, 4096, 200.0, 0.002), (8192, 8192, -200.0, 0.002), (1024, 8192, 100.0, 0.001)] {
            let (bad, fill) = elastic_run(qi, qo, ppm, jitter);
            assert!(bad <= 2, "{bad} bad reads with in {qi} out {qo} {ppm} ppm");
            // a whole block of either side may sit in the ring, never more
            assert!(fill < (qi + qo) as f64 + 2000.0, "mean fill {fill:.0} with in {qi} out {qo} {ppm} ppm");
        }
    }
}
