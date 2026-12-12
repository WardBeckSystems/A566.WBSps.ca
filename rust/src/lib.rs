// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A566 rack (MIX): an automatic microphone mixer (user, 2026-12-07: "an automatic multi-mic audio input for
//! mixing automatically", modules "HOST, SIDEKICK, then GUEST 1 2 3 4, then REMOTE 1 and REMOTE 2").
//!
//! Eight inputs, each an MXL flow's first channel, after its SENSITIVITY trim (−20 … +20 dB). Each module (user,
//! 2026-12-07: "a detector for dialog, and one for weight and one for focus and one for reduction and a button for
//! mute and a button for remove from automix"):
//!
//!   DIALOG     lamp: someone is talking into it: the voice band (200 Hz … 4 kHz) 9 dB over the input's own noise
//!              floor (which follows the quietest it has been, rising 10 dB a second: a steady hum or fan is
//!              learned in a few seconds and stops lighting it), held 250 ms
//!   WEIGHT     −20 … +10 dB: how hard this input pulls the mix to itself
//!   FOCUS      0 … 100 %: what the automixer listens to on this input: the whole band (0) or only the voice band
//!              (100 %), so music, rumble and hiss in a microphone win it less of the mix
//!   REDUCTION  how far the automixer has it down now, dB
//!   MUTE       off the mix
//!   AUTO       lit: in the automix; out (removed from the automix): straight through at unity
//!   GROUP      A, B or C: three automixers, each sharing its own one-mic budget among its own inputs; X: a DUCKER
//!              (a music or ambience bed), dipped DUCK dB (−40 … 0, its own knob in WEIGHT's place) while anyone in
//!              A, B or C talks (DIALOG), held 2 s after, down in 50 ms, back up over a second
//!   BUS 1 … 4  the mix assigns: which of the four buses it is on (user, 2026-12-07: "need to be on mix assign
//!              busses and groups")
//!
//! Gain sharing, the Dugan topology (user, 2026-12-07, the "Speech System Automatic Mixer" block diagram): the
//! program path is clean, input → VCA → mix bus; nothing filters it. A side chain taps each input after its
//! SENSITIVITY, × its WEIGHT (−20 … +10 dB, an amplitude), through its frequency weighting (FOCUS) into a level
//! detector (rectified, 5 ms attack, 100 ms release): Lᵢ. The master section sums them, and each input's VCA gets
//!
//! ```text
//! gᵢ = wᵢ·Lᵢ / (ε + Σₖ wₖ·Lₖ)        over the AUTO inputs of its group
//! ```
//!
//! The gains always add up to one, the equivalent of one open microphone: one talker 0 dB and the rest down, two
//! equally −6 dB each (their sum unity), nobody talking 1/N each in the room's tone, so the noise floor never builds
//! up as microphones are added. In digital silence (under −80 dBFS) the gains hold where the last talker left them
//! (LAST MIC HOLD, on by default), or with HOLD off share out evenly. Every gain moves on a 2 ms ramp (no zipper).
//!
//! NOM, the number of open microphones the mix is equivalent to, is 1 / Σ share² (1: one voice has it all; N: all
//! equal).
//!
//! Four transmitters, wbs-a566-bus1 … 4 ("A566 BUS n", 1 ch each): the inputs assigned to the bus, each at its gain,
//! summed, × the bus's OUTPUT (−80 = OFF … +10 dB).
//!
//! GET  /api/a566   {channels: [{ch, name, flow, label, sens_db, weight_db, focus, mute, auto, group: "A"…"X",
//!                  duck_db, buses: [bool ×4], dialog, dbfs, gain_db}] ×8, hold, nom: {A, B, C},
//!                  buses: [{flow, out_db, dbfs}] ×4, error}
//! POST /api/a566   {ch: 1…8, flow?, sens_db?, weight_db?, focus?, mute?, auto?, group?, duck_db?, buses?: [bool ×4] | {"n": bool}}
//!                  · {bus: 1…4, out_db}  ·  {hold}
//! Kept in a566.json beside the log.

mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// the modules, in rack order
pub const NAMES: [&str; 8] = ["HOST", "SIDEKICK", "GUEST 1", "GUEST 2", "GUEST 3", "GUEST 4", "REMOTE 1", "REMOTE 2"];
pub const INPUTS: usize = NAMES.len();
pub const SENS_RANGE: [f64; 2] = [-20.0, 20.0];
pub const WEIGHT_RANGE: [f64; 2] = [-20.0, 10.0];
pub const OUT_RANGE: [f64; 2] = [-80.0, 10.0];
/// the mix assign buses
pub const BUSES: usize = 4;
/// the groups: A, B, C automixers, X the ducker
pub const GROUPS: [&str; 4] = ["A", "B", "C", "X"];
pub const DUCKER: usize = 3;
pub const DUCK_RANGE: [f64; 2] = [-40.0, 0.0];
const DUCK_HOLD_S: f64 = 2.0;
const DUCK_ATT_S: f64 = 0.05;
const DUCK_REL_S: f64 = 1.0;
pub fn bus_flow(j: usize) -> String {
    format!("wbs-a566-bus{}", j + 1)
}
fn bus_label(j: usize) -> String {
    format!("A566 BUS {}", j + 1)
}
const RATE: u32 = 48000;
/// the level detector (the voice band's power for DIALOG), seconds
const DETECT_S: f64 = 0.02;
/// the side chain's level detector: rectified, fast attack, tuned release
const LEVEL_ATT_S: f64 = 0.005;
const LEVEL_REL_S: f64 = 0.1;
/// ε in the divider
const EPS: f64 = 1e-9;
/// the gain ramp, seconds
const RAMP_S: f64 = 0.002;
/// below this the room is silent (mean level, −80 dBFS): the gains hold, or share out evenly
const SILENCE: f64 = 1e-4;
/// DIALOG: the voice band this far over the noise floor (power ratio, 9 dB), and above about −70 dBFS
const DIALOG_OVER: f64 = 7.943;
const DIALOG_MIN: f64 = 1e-7;
/// DIALOG held lit after the voice stops, seconds
const DIALOG_HOLD_S: f64 = 0.25;
/// the noise floor rises this fast, dB a second (it falls at once)
const FLOOR_RISE_DB_S: f64 = 10.0;
/// the noise floor never below this (−90 dBFS), so a steady sound is learned in seconds
const FLOOR_MIN: f64 = 1e-9;
/// the voice band
const VOICE_HZ: [f64; 2] = [200.0, 4000.0];

/// A second-order section (RBJ), direct form I.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn rbj(hp: bool, hz: f64, rate: f64) -> Biquad {
        let w = 2.0 * std::f64::consts::PI * hz / rate;
        let (c, al) = (w.cos(), w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2));
        let a0 = 1.0 + al;
        let b = if hp { [(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0] } else { [(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0] };
        Biquad { b: [b[0] / a0, b[1] / a0, b[2] / a0], a: [-2.0 * c / a0, (1.0 - al) / a0], ..Default::default() }
    }
    fn run(&mut self, v: f64) -> f64 {
        let y = self.b[0] * v + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [v, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Auto,
    Man,
    Off,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Mode::Auto),
            "man" | "manual" => Some(Mode::Man),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Man => "man",
            Mode::Off => "off",
        }
    }
}

fn db_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}
/// OUTPUT: its bottom is off
pub fn out_gain(db: f64) -> f64 {
    if db <= OUT_RANGE[0] { 0.0 } else { db_gain(db.min(OUT_RANGE[1])) }
}

/// The automatic mixer's state: what each input's detector has seen, and the shares it last gave out.
#[derive(Clone)]
pub struct AutoMix {
    /// each input's level Lᵢ, followed (what the automixer hears: FOCUS between the whole band and the voice band)
    pub env: [f64; INPUTS],
    lv_att: f64,
    lv_rel: f64,
    /// each input's voice-band power, followed, and its noise floor
    pub voice: [f64; INPUTS],
    pub floor: [f64; INPUTS],
    /// DIALOG: samples left lit
    hang: [usize; INPUTS],
    band: [[Biquad; 2]; INPUTS],
    /// each input's share of the mix (AUTO inputs; they add up to one)
    pub share: [f64; INPUTS],
    /// each input's gain now (ramped), and where it is going
    pub gain: [f64; INPUTS],
    /// each DUCKER's gain now, and how long anyone in A, B, C has been quiet (samples left of the hold)
    pub duck: [f64; INPUTS],
    duck_hang: usize,
    det: f64,
    ramp: f64,
    rise: f64,
    hang_n: usize,
    duck_n: usize,
    duck_att: f64,
    duck_rel: f64,
}

/// What the automixer is told about each input.
#[derive(Clone)]
pub struct Setup {
    /// WEIGHT as an amplitude
    pub w: [f64; INPUTS],
    pub focus: [f64; INPUTS],
    pub mode: [Mode; INPUTS],
    /// 0 … 2 = A … C, 3 = X (DUCKER)
    pub group: [usize; INPUTS],
    pub duck_db: [f64; INPUTS],
    pub assign: [[bool; BUSES]; INPUTS],
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { w: [1.0; INPUTS], focus: [0.5; INPUTS], mode: [Mode::Auto; INPUTS], group: [0; INPUTS], duck_db: [-15.0; INPUTS], assign: [[true, false, false, false]; INPUTS] }
    }
}

impl Default for AutoMix {
    fn default() -> AutoMix {
        AutoMix::new(RATE)
    }
}

impl AutoMix {
    pub fn new(rate: u32) -> AutoMix {
        let r = rate as f64;
        let band = [Biquad::rbj(true, VOICE_HZ[0], r), Biquad::rbj(false, VOICE_HZ[1], r)];
        AutoMix {
            env: [0.0; INPUTS],
            voice: [0.0; INPUTS],
            floor: [1.0; INPUTS],
            hang: [0; INPUTS],
            band: [band; INPUTS],
            share: [0.0; INPUTS],
            gain: [0.0; INPUTS],
            duck: [1.0; INPUTS],
            duck_hang: 0,
            lv_att: 1.0 - (-1.0 / (LEVEL_ATT_S * r)).exp(),
            lv_rel: 1.0 - (-1.0 / (LEVEL_REL_S * r)).exp(),
            duck_n: (DUCK_HOLD_S * r) as usize,
            duck_att: 1.0 - (-1.0 / (DUCK_ATT_S * r)).exp(),
            duck_rel: 1.0 - (-1.0 / (DUCK_REL_S * r)).exp(),
            det: 1.0 - (-1.0 / (DETECT_S * r)).exp(),
            ramp: 1.0 - (-1.0 / (RAMP_S * r)).exp(),
            rise: 10f64.powf(FLOOR_RISE_DB_S / 10.0 / r),
            hang_n: (DIALOG_HOLD_S * r) as usize,
        }
    }

    /// The shares for this moment. `w`: each input's weight (amplitude), `mode`, `open`: an input is coming in.
    pub fn shares(&mut self, w: &[f64; INPUTS], mode: &[Mode; INPUTS], group: &[usize; INPUTS], open: &[bool; INPUTS], hold: bool) {
        let mut s = self.share;
        for g in 0..DUCKER {
            let auto: Vec<usize> = (0..INPUTS).filter(|&i| group[i] == g && mode[i] == Mode::Auto && open[i]).collect();
            self.group_shares(&auto, w, hold, &mut s);
        }
        for i in 0..INPUTS {
            if group[i] >= DUCKER || mode[i] != Mode::Auto || !open[i] {
                s[i] = 0.0;
            }
        }
        self.share = s;
    }

    /// One group's shares (`auto`: its AUTO inputs coming in), into `s`.
    fn group_shares(&self, auto: &[usize], w: &[f64; INPUTS], hold: bool, s: &mut [f64; INPUTS]) {
        let total: f64 = auto.iter().map(|&i| w[i] * self.env[i]).sum();
        let n = auto.len();
        if n == 0 {
            return;
        }
        // the mean power across the AUTO inputs (unweighted) says whether anyone is talking
        let mean = auto.iter().map(|&i| self.env[i]).sum::<f64>() / n as f64;
        if mean < SILENCE || total <= 0.0 {
            let held: f64 = auto.iter().map(|&i| self.share[i]).sum();
            if hold && held > 0.5 {
                // the last talker keeps it (renormalised: an input that left gives its share back)
                for &i in auto {
                    s[i] = self.share[i] / held;
                }
            } else {
                for &i in auto {
                    s[i] = 1.0 / n as f64;
                }
            }
        } else {
            for &i in auto {
                s[i] = w[i] * self.env[i] / (EPS + total);
            }
        }
    }

    /// DIALOG: input i has someone talking now.
    pub fn dialog(&self, i: usize) -> bool {
        self.hang[i] > 0
    }

    /// Mix one block: `x[i]` input i (after SENSITIVITY; empty: not coming in), onto the buses `out` (each as long
    /// as the block). The shares are worked out every 16 samples (the detector moves slower than that).
    pub fn mix(&mut self, x: &[Vec<f64>], su: &Setup, hold: bool, out: &mut [Vec<f64>]) {
        let open: [bool; INPUTS] = std::array::from_fn(|i| x.get(i).is_some_and(|v| !v.is_empty()));
        let (focus, mode) = (&su.focus, &su.mode);
        let n = out.first().map_or(0, Vec::len);
        let duck_to: [f64; INPUTS] = std::array::from_fn(|i| db_gain(su.duck_db[i].clamp(DUCK_RANGE[0], DUCK_RANGE[1])));
        for t in 0..n {
            for i in 0..INPUTS {
                if open[i] {
                    let v = x[i][t];
                    let hp = self.band[i][0].run(v);
                    let vb = self.band[i][1].run(hp);
                    self.voice[i] += (vb * vb - self.voice[i]) * self.det;
                    let f = focus[i].clamp(0.0, 1.0);
                    let d = v + (vb - v) * f;
                    let a = d.abs();
                    self.env[i] += (a - self.env[i]) * if a > self.env[i] { self.lv_att } else { self.lv_rel };
                    // the noise floor: down at once, up slowly
                    self.floor[i] = if self.voice[i] < self.floor[i] { self.voice[i].max(FLOOR_MIN) } else { self.floor[i] * self.rise };
                    if self.voice[i] > DIALOG_MIN && self.voice[i] > self.floor[i] * DIALOG_OVER {
                        self.hang[i] = self.hang_n;
                    } else if self.hang[i] > 0 {
                        self.hang[i] -= 1;
                    }
                } else {
                    self.env[i] = 0.0;
                    self.voice[i] = 0.0;
                    self.hang[i] = 0;
                }
            }
            if t % 16 == 0 {
                self.shares(&su.w, mode, &su.group, &open, hold);
            }
            // the DUCKER: anyone in A, B or C talking (and not muted) dips it, held DUCK_HOLD_S after
            if (0..INPUTS).any(|i| su.group[i] < DUCKER && mode[i] != Mode::Off && self.hang[i] > 0) {
                self.duck_hang = self.duck_n;
            } else if self.duck_hang > 0 {
                self.duck_hang -= 1;
            }
            for o in out.iter_mut() {
                o[t] = 0.0;
            }
            for i in 0..INPUTS {
                let ducker = su.group[i] >= DUCKER;
                if ducker {
                    let to = if self.duck_hang > 0 { duck_to[i] } else { 1.0 };
                    self.duck[i] += (to - self.duck[i]) * if to < self.duck[i] { self.duck_att } else { self.duck_rel };
                } else {
                    self.duck[i] = 1.0;
                }
                let target = match mode[i] {
                    _ if !open[i] => 0.0,
                    Mode::Off => 0.0,
                    Mode::Man => 1.0,
                    Mode::Auto if ducker => self.duck[i],
                    Mode::Auto => self.share[i],
                };
                self.gain[i] += (target - self.gain[i]) * self.ramp;
                if open[i] {
                    let v = x[i][t] * self.gain[i];
                    for (j, o) in out.iter_mut().enumerate() {
                        if su.assign[i].get(j).copied().unwrap_or(false) {
                            o[t] += v;
                        }
                    }
                }
            }
        }
    }

    /// The number of open microphones a group's mix is equivalent to: 1 / Σ share² (0 with no AUTO input open).
    pub fn nom(&self, group: &[usize; INPUTS], g: usize) -> f64 {
        let q: f64 = (0..INPUTS).filter(|&i| group[i] == g).map(|i| self.share[i] * self.share[i]).sum();
        if q > 0.0 { 1.0 / q } else { 0.0 }
    }
}

#[derive(Clone)]
pub struct Input {
    pub flow: String,
    pub label: String,
    pub sens_db: f64,
    pub weight_db: f64,
    /// FOCUS, 0 … 1
    pub focus: f64,
    pub mute: bool,
    /// in the automix (false: removed from it, straight through)
    pub auto: bool,
    /// 0 … 2 = A … C, 3 = X (DUCKER)
    pub group: usize,
    /// a DUCKER's dip, dB
    pub duck_db: f64,
    /// on BUS 1 … 4
    pub buses: [bool; BUSES],
    peak: Vec<f32>,
    gs: f64,
}

impl Input {
    pub fn new() -> Input {
        Input { flow: String::new(), label: String::new(), sens_db: 0.0, weight_db: 0.0, focus: 0.5, mute: false, auto: true, group: 0, duck_db: -15.0, buses: [true, false, false, false], peak: Vec::new(), gs: 1.0 }
    }
    /// what the mixer does with it: MUTE wins, then AUTO
    pub fn mode(&self) -> Mode {
        if self.mute { Mode::Off } else if self.auto { Mode::Auto } else { Mode::Man }
    }
}

impl Default for Input {
    fn default() -> Input {
        Input::new()
    }
}

struct Rack {
    inputs: Vec<Input>,
    mix: AutoMix,
    hold: bool,
    out_db: [f64; BUSES],
    out_peak: Vec<Vec<f32>>,
    outs: Vec<Arc<MxlFlow>>,
    error: String,
}

fn rack() -> &'static Mutex<Rack> {
    static S: OnceLock<Mutex<Rack>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Rack { inputs: (0..INPUTS).map(|_| Input::new()).collect(), mix: AutoMix::default(), hold: true, out_db: [0.0; BUSES], out_peak: vec![Vec::new(); BUSES], outs: Vec::new(), error: String::new() }))
}

static REV: AtomicU64 = AtomicU64::new(0);

fn db(v: f32) -> f64 {
    if v > 1e-6 { (20.0 * v.log10() as f64 * 10.0).round() / 10.0 } else { -120.0 }
}

pub fn status() -> Value {
    let r = lock(rack());
    let channels: Vec<Value> = r
        .inputs
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let g = r.mix.gain[k];
            json!({"ch": k + 1, "name": NAMES[k], "flow": s.flow, "label": s.label, "sens_db": s.sens_db, "weight_db": s.weight_db,
                "focus": s.focus, "mute": s.mute, "auto": s.auto, "group": GROUPS[s.group.min(DUCKER)], "duck_db": s.duck_db, "buses": s.buses, "dialog": r.mix.dialog(k), "dbfs": db(s.peak.first().copied().unwrap_or(0.0)),
                "gain_db": if g > 1e-6 { (20.0 * g.log10() * 10.0).round() / 10.0 } else { -120.0 }})
        })
        .collect();
    let group: [usize; INPUTS] = std::array::from_fn(|i| r.inputs[i].group);
    let nom: Map<String, Value> = (0..DUCKER).map(|g| (GROUPS[g].to_string(), json!((r.mix.nom(&group, g) * 10.0).round() / 10.0))).collect();
    let buses: Vec<Value> = (0..BUSES)
        .map(|j| json!({"flow": bus_flow(j), "out_db": r.out_db[j], "dbfs": db(r.out_peak[j].first().copied().unwrap_or(0.0))}))
        .collect();
    json!({"channels": channels, "hold": r.hold, "nom": nom, "buses": buses, "error": r.error})
}

/// The devices the A566 made (GET /api/plugins): its eight inputs (HOST … REMOTE 2), then BUS 1 … 4. Cheap: the rack
/// under its lock.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let r = lock(rack());
    let mut v: Vec<wbs_plugin::Device> = r
        .inputs
        .iter()
        .enumerate()
        .map(|(k, s)| wbs_plugin::Device {
            id: format!("ch{}", k + 1),
            label: NAMES[k].into(),
            kind: "automix-input".into(),
            on: !s.mute && !s.flow.is_empty(),
            reads: (!s.flow.is_empty()).then(|| s.flow.clone()).into_iter().collect(),
            endpoints: vec![format!("/api/a566#ch{}", k + 1)],
            extra: json!({"auto": s.auto, "mute": s.mute, "group": GROUPS[s.group.min(DUCKER)], "buses": s.buses, "dialog": r.mix.dialog(k)}),
            ..Default::default()
        })
        .collect();
    v.extend((0..BUSES).map(|j| wbs_plugin::Device {
        id: format!("bus{}", j + 1),
        label: bus_label(j),
        kind: "bus".into(),
        on: r.outs.len() > j && r.out_db[j] > OUT_RANGE[0],
        writes: vec![bus_flow(j)],
        endpoints: vec![format!("/api/a566#bus{}", j + 1)],
        extra: json!({"out_db": r.out_db[j]}),
        ..Default::default()
    }));
    v
}

fn num(d: &Map<String, Value>, k: &str, r: [f64; 2]) -> Result<Option<f64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x.clamp(r[0], r[1]))).ok_or_else(|| format!("{k} must be a number ({} … {})", r[0], r[1])),
    }
}

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(c) = d.get("ch") {
        let k = c.as_u64().filter(|n| (1..=INPUTS as u64).contains(n)).ok_or("ch must be 1 … 8")? as usize - 1;
        let flow = match d.get("flow") {
            None => None,
            Some(v) => {
                let v = v.as_str().ok_or("flow must be a flow id or \"\"")?.trim().to_string();
                if (0..BUSES).any(|j| bus_flow(j) == v) {
                    return Err(format!("{} cannot take the rack's own output", NAMES[k]));
                }
                Some(v)
            }
        };
        let sens = num(d, "sens_db", SENS_RANGE)?;
        let weight = num(d, "weight_db", WEIGHT_RANGE)?;
        let focus = num(d, "focus", [0.0, 1.0])?;
        let duck = num(d, "duck_db", DUCK_RANGE)?;
        let group = match d.get("group") {
            None => None,
            Some(v) => {
                let g = v.as_str().map(|x| x.trim().to_ascii_uppercase()).and_then(|x| GROUPS.iter().position(|g| *g == x));
                Some(g.ok_or("group must be A, B, C or X")?)
            }
        };
        let buses = match d.get("buses") {
            None => None,
            Some(v) => {
                // [bool ×4], or {"n": bool} for BUS n alone (the parameter registry sets one key at a time)
                let mut b = lock(rack()).inputs[k].buses;
                if let Some(o) = v.as_object() {
                    for (n, x) in o {
                        let j = n.parse::<usize>().ok().filter(|n| (1..=BUSES).contains(n)).ok_or("buses {n: bool}: n is 1 … 4")?;
                        b[j - 1] = wbs_pyshim::truthy(x);
                    }
                } else {
                    let a = v.as_array().ok_or("buses must be [bool ×4] or {n: bool}")?;
                    b = [false; BUSES];
                    for (j, x) in a.iter().take(BUSES).enumerate() {
                        b[j] = wbs_pyshim::truthy(x);
                    }
                }
                Some(b)
            }
        };
        let mut r = lock(rack());
        let s = &mut r.inputs[k];
        if let Some(f) = flow {
            if s.flow != f {
                s.flow = f;
                s.label.clear();
                s.peak.clear();
                REV.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(x) = sens {
            s.sens_db = x;
        }
        if let Some(x) = weight {
            s.weight_db = x;
        }
        if let Some(x) = focus {
            s.focus = x;
        }
        if let Some(v) = d.get("mute") {
            s.mute = wbs_pyshim::truthy(v);
        }
        if let Some(v) = d.get("auto") {
            s.auto = wbs_pyshim::truthy(v);
        }
        if let Some(x) = duck {
            s.duck_db = x;
        }
        if let Some(g) = group {
            s.group = g;
        }
        if let Some(b) = buses {
            s.buses = b;
        }
    } else {
        let out = num(d, "out_db", OUT_RANGE)?;
        let bus = match d.get("bus") {
            None => None,
            Some(v) => Some(v.as_u64().filter(|n| (1..=BUSES as u64).contains(n)).ok_or("bus must be 1 … 4")? as usize - 1),
        };
        let mut r = lock(rack());
        if let Some(h) = d.get("hold") {
            r.hold = wbs_pyshim::truthy(h);
        }
        if let Some(x) = out {
            let j = bus.ok_or("out_db needs its bus (1 … 4)")?;
            r.out_db[j] = x;
        }
    }
    save();
    Ok(status())
}

// ── the worker ───────────────────────────────────────────────────────────────────────────────────────────────────

struct In {
    src: String,
    r: Option<Reader>,
    cursor: usize,
}

impl In {
    fn new(src: &str) -> In {
        In { src: src.to_string(), r: None, cursor: 0 }
    }
    /// The engine made this flow again: ours is the old one, let go of unread (see Faders.WBSps.ca In::replaced).
    fn replaced(&self) -> bool {
        match &self.r {
            Some(Reader::Own(f)) => engine().flow(&self.src).is_none_or(|g| !Arc::ptr_eq(&g, f)),
            _ => false,
        }
    }
    fn avail(&mut self) -> usize {
        let Some(r) = &self.r else { return 0 };
        let Some(head) = r.head() else {
            self.r = None;
            return 0;
        };
        let len = r.len().max(1);
        let mut a = (head + len - self.cursor) % len;
        if a > MAX_BLOCK {
            self.cursor = (head + len - MAX_BLOCK) % len;
            a = MAX_BLOCK;
        }
        a
    }
    /// The first channel, `n` frames (zero-padded when this input has fewer).
    fn take(&mut self, n: usize) -> Vec<f64> {
        if self.replaced() {
            self.r = None;
            return Vec::new();
        }
        let a = self.avail().min(n);
        let Some(r) = &self.r else { return Vec::new() };
        let len = r.len().max(1);
        let c = r.read(self.cursor, a);
        self.cursor = (self.cursor + a) % len;
        let mut v: Vec<f64> = c.into_iter().next().unwrap_or_default().into_iter().map(f64::from).collect();
        v.resize(n, 0.0);
        v
    }
}

fn ensure_outs() -> Vec<Arc<MxlFlow>> {
    let mut r = lock(rack());
    if r.outs.len() == BUSES {
        return r.outs.clone();
    }
    let e = engine();
    r.outs = (0..BUSES)
        .map(|j| {
            let (id, label) = (bus_flow(j), bus_label(j));
            let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label, RATE, 1, RATE as usize * RING_S, 256, "rack"));
            wbs_mxl::register_flow(f.clone());
            wbs_log::info("a566", &format!("writing {id} ({label})"));
            f
        })
        .collect();
    r.outs.clone()
}

fn worker() {
    let mut rev = u64::MAX;
    let mut ins: Vec<In> = (0..INPUTS).map(|_| In::new("")).collect();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let mut quiet = Instant::now();
    let mut go = [1.0; BUSES];
    let outs = ensure_outs();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            let want: Vec<String> = lock(rack()).inputs.iter().map(|s| s.flow.clone()).collect();
            for (i, w) in ins.iter_mut().zip(&want) {
                if i.src != *w {
                    *i = In::new(w);
                }
            }
            tries = Instant::now() - Duration::from_secs(10);
            if want.iter().all(String::is_empty) {
                lock(rack()).error.clear();
            }
        }
        for i in ins.iter_mut() {
            if i.replaced() {
                *i = In::new(&i.src.clone());
                tries = Instant::now() - Duration::from_secs(10);
            }
        }
        if ins.iter().any(|i| !i.src.is_empty() && i.r.is_none()) && tries.elapsed() >= Duration::from_secs(1) {
            tries = Instant::now();
            let mut why: Vec<String> = Vec::new();
            for (k, i) in ins.iter_mut().enumerate() {
                if i.src.is_empty() || i.r.is_some() {
                    continue;
                }
                match Reader::open(&i.src) {
                    Some(rd) if (1..=MAX_CHANNELS).contains(&rd.channels()) => {
                        if rd.rate() != RATE {
                            why.push(format!("{}: {} Hz (the rack runs at 48 kHz)", NAMES[k], rd.rate()));
                        }
                        i.cursor = rd.head().unwrap_or(0);
                        lock(rack()).inputs[k].label = rd.label();
                        i.r = Some(rd);
                    }
                    Some(rd) => why.push(format!("{}: {} channels (1 … {MAX_CHANNELS})", NAMES[k], rd.channels())),
                    None => why.push(format!("{}: {} not found", NAMES[k], i.src)),
                }
            }
            lock(rack()).error = why.join("; ");
        } else if ins.iter().all(|i| i.src.is_empty() || i.r.is_some()) {
            let mut r = lock(rack());
            if !r.error.is_empty() && !r.error.contains("Hz") {
                r.error.clear();
            }
        }
        // the clock: the first input open, else the wall clock (silence out)
        let n = match ins.iter().position(|i| i.r.is_some()) {
            Some(lead) => {
                quiet = Instant::now();
                ins[lead].avail()
            }
            None => {
                let n = (RATE as f64 * quiet.elapsed().as_secs_f64()) as usize;
                if n > 0 {
                    quiet = Instant::now();
                }
                n.min(MAX_BLOCK)
            }
        };
        if n == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let raw: Vec<Vec<f64>> = ins.iter_mut().map(|i| if i.r.is_some() { i.take(n) } else { Vec::new() }).collect();
        let mut mixed = vec![vec![0.0; n]; BUSES];
        {
            let mut r = lock(rack());
            let Rack { inputs, mix, hold, out_db, out_peak, .. } = &mut *r;
            // SENSITIVITY, ramped across the block; each input's meter after it
            let x: Vec<Vec<f64>> = raw
                .into_iter()
                .zip(inputs.iter_mut())
                .map(|(b, s)| {
                    if b.is_empty() {
                        s.peak.clear();
                        return b;
                    }
                    let (g0, g1) = (s.gs, db_gain(s.sens_db.clamp(SENS_RANGE[0], SENS_RANGE[1])));
                    s.gs = g1;
                    let v: Vec<f64> = b.iter().enumerate().map(|(i, v)| v * (g0 + (g1 - g0) * (i + 1) as f64 / n as f64)).collect();
                    peaks(&[v.iter().map(|y| *y as f32).collect()], &mut s.peak);
                    v
                })
                .collect();
            let su = Setup {
                w: std::array::from_fn(|i| db_gain(inputs[i].weight_db.clamp(WEIGHT_RANGE[0], WEIGHT_RANGE[1]))),
                focus: std::array::from_fn(|i| inputs[i].focus),
                mode: std::array::from_fn(|i| inputs[i].mode()),
                group: std::array::from_fn(|i| inputs[i].group.min(DUCKER)),
                duck_db: std::array::from_fn(|i| inputs[i].duck_db),
                assign: std::array::from_fn(|i| inputs[i].buses),
            };
            mix.mix(&x, &su, *hold, &mut mixed);
            // each bus's OUTPUT, ramped across the block
            for j in 0..BUSES {
                let g1 = out_gain(out_db[j]);
                for (i, v) in mixed[j].iter_mut().enumerate() {
                    *v *= go[j] + (g1 - go[j]) * (i + 1) as f64 / n as f64;
                }
                go[j] = g1;
                peaks(&[mixed[j].iter().map(|y| *y as f32).collect()], &mut out_peak[j]);
            }
        }
        for (f, b) in outs.iter().zip(&mixed) {
            wbs_mxl::write_planar(f, std::slice::from_ref(b));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ── kept ─────────────────────────────────────────────────────────────────────────────────────────────────────────

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("a566.json")
}

fn save() {
    let v = {
        let r = lock(rack());
        json!({"hold": r.hold, "out_db": r.out_db,
            "channels": r.inputs.iter().map(|s| json!({"flow": s.flow, "sens_db": s.sens_db, "weight_db": s.weight_db, "focus": s.focus, "mute": s.mute, "auto": s.auto,
                "group": GROUPS[s.group.min(DUCKER)], "duck_db": s.duck_db, "buses": s.buses})).collect::<Vec<_>>()})
    };
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("a566", &format!("could not save {}: {e}", f.display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut r = lock(rack());
    r.hold = v.get("hold").and_then(Value::as_bool).unwrap_or(true);
    if let Some(a) = v.get("out_db").and_then(Value::as_array) {
        for (j, x) in a.iter().take(BUSES).enumerate() {
            r.out_db[j] = x.as_f64().unwrap_or(0.0).clamp(OUT_RANGE[0], OUT_RANGE[1]);
        }
    }
    let Some(chs) = v.get("channels").and_then(Value::as_array) else { return };
    for (k, x) in chs.iter().take(INPUTS).enumerate() {
        let s = &mut r.inputs[k];
        s.flow = x.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
        s.sens_db = x.get("sens_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(SENS_RANGE[0], SENS_RANGE[1]);
        s.weight_db = x.get("weight_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(WEIGHT_RANGE[0], WEIGHT_RANGE[1]);
        s.focus = x.get("focus").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0);
        s.mute = x.get("mute").and_then(Value::as_bool).unwrap_or(false);
        s.auto = x.get("auto").and_then(Value::as_bool).unwrap_or(true);
        s.group = x.get("group").and_then(Value::as_str).and_then(|g| GROUPS.iter().position(|x| *x == g)).unwrap_or(0);
        s.duck_db = x.get("duck_db").and_then(Value::as_f64).unwrap_or(-15.0).clamp(DUCK_RANGE[0], DUCK_RANGE[1]);
        if let Some(a) = x.get("buses").and_then(Value::as_array) {
            for (j, y) in a.iter().take(BUSES).enumerate() {
                s.buses[j] = y.as_bool().unwrap_or(false);
            }
        }
    }
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The rack as it was saved, receiving again, its transmitter on.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    restore();
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("a566".into()).spawn(worker).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_eight_inputs_four_buses() {
        let d = devices();
        let ids: Vec<&str> = d.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["ch1", "ch2", "ch3", "ch4", "ch5", "ch6", "ch7", "ch8", "bus1", "bus2", "bus3", "bus4"]);
        assert_eq!((d[0].label.as_str(), d[0].kind.as_str()), ("HOST", "automix-input"));
        assert_eq!(d[11].writes, [bus_flow(3)]);
    }

    const W: [f64; INPUTS] = [1.0; INPUTS];
    const AUTO: [Mode; INPUTS] = [Mode::Auto; INPUTS];
    const F: [f64; INPUTS] = [0.0; INPUTS];

    /// everyone in group A on BUS 1: BUS 1 out
    fn mono(m: &mut AutoMix, x: &[Vec<f64>], w: &[f64; INPUTS], f: &[f64; INPUTS], mode: &[Mode; INPUTS], hold: bool, out: &mut Vec<f64>) {
        let su = Setup { w: *w, focus: *f, mode: *mode, ..Setup::default() };
        let mut b = vec![vec![0.0; out.len()]; BUSES];
        m.mix(x, &su, hold, &mut b);
        *out = b.swap_remove(0);
    }

    fn tone(n: usize, a: f64) -> Vec<f64> {
        (0..n).map(|i| a * (i as f64 * 0.13).sin()).collect()
    }

    #[test]
    fn one_talker_takes_the_mix() {
        let mut m = AutoMix::default();
        let n = 9600;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| tone(n, 0.001)).collect(); // the room
        x[2] = tone(n, 0.5); // GUEST 1 talks
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &W, &F, &AUTO, true, &mut out);
        assert!(m.share[2] > 0.98, "the talker has nearly all of it: {}", m.share[2]);
        assert!((m.share.iter().sum::<f64>() - 1.0).abs() < 1e-6, "the shares add up to one");
        assert!(m.gain[2] > 0.98 && m.gain[0] < 0.05, "talker open, the rest down");
        assert!((m.nom(&[0; INPUTS], 0) - 1.0).abs() < 0.05, "NOM 1");
    }

    #[test]
    fn two_talkers_share_evenly() {
        let mut m = AutoMix::default();
        let n = 9600;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| Vec::new()).collect();
        x[0] = tone(n, 0.3);
        x[1] = tone(n, 0.3);
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &W, &F, &AUTO, true, &mut out);
        assert!((m.share[0] - 0.5).abs() < 0.01 && (m.share[1] - 0.5).abs() < 0.01);
        assert!((20.0 * m.gain[0].log10() + 6.02).abs() < 0.1, "each −6 dB (their sum unity)");
        assert!((m.nom(&[0; INPUTS], 0) - 2.0).abs() < 0.05, "NOM 2");
        assert_eq!(m.share[5], 0.0, "an input not coming in has no share");
    }

    #[test]
    fn weight_favours_an_input() {
        let mut m = AutoMix::default();
        let n = 9600;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| Vec::new()).collect();
        x[0] = tone(n, 0.3);
        x[1] = tone(n, 0.3);
        let mut w = W;
        w[0] = db_gain(6.0); // HOST +6 dB
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &w, &F, &AUTO, true, &mut out);
        assert!(m.share[0] > 0.6 && m.share[1] < 0.4, "the weighted one gets more: {:?}", &m.share[..2]);
    }

    #[test]
    fn silence_holds_or_shares_evenly() {
        let n = 9600;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| tone(n, 0.0)).collect();
        x[3] = tone(n, 0.5);
        let mut out = vec![0.0; n];
        let mut held = AutoMix::default();
        mono(&mut held, &x, &W, &F, &AUTO, true, &mut out);
        x = (0..INPUTS).map(|_| tone(48000, 0.0)).collect();
        out = vec![0.0; 48000];
        let mut even = held.clone();
        mono(&mut held, &x, &W, &F, &AUTO, true, &mut out);
        assert!(held.share[3] > 0.99, "LAST MIC HOLD: the last talker keeps it");
        mono(&mut even, &x, &W, &F, &AUTO, false, &mut out);
        assert!(even.share.iter().all(|s| (s - 1.0 / 8.0).abs() < 1e-9), "HOLD off: even shares");
    }

    #[test]
    fn manual_and_off() {
        let mut m = AutoMix::default();
        let n = 4800;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| Vec::new()).collect();
        x[0] = vec![0.5; n];
        x[1] = vec![0.25; n];
        let mut mode = AUTO;
        mode[0] = Mode::Man;
        mode[1] = Mode::Off;
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &W, &F, &mode, true, &mut out);
        assert!((out[n - 1] - 0.5).abs() < 1e-6, "MAN at unity, OFF silent: {}", out[n - 1]);
        assert_eq!(m.nom(&[0; INPUTS], 0), 0.0, "no AUTO input open");
    }

    #[test]
    fn dialog_and_focus() {
        let r = RATE as f64;
        let sine = |hz: f64, a: f64, n: usize| -> Vec<f64> { (0..n).map(|i| a * (2.0 * std::f64::consts::PI * hz * i as f64 / r).sin()).collect() };
        let mut m = AutoMix::default();
        let mut flat = AutoMix::default();
        // ten seconds: HOST quiet (a faint room), GUEST 1 a steady 50 Hz hum the floor learns
        let n = 480000;
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| Vec::new()).collect();
        x[0] = sine(1000.0, 0.0003, n);
        x[1] = sine(50.0, 0.3, n);
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &W, &[1.0; INPUTS], &AUTO, true, &mut out);
        mono(&mut flat, &x, &W, &F, &AUTO, true, &mut out);
        assert!(!m.dialog(0) && !m.dialog(1), "nobody talking; the hum learned");
        // then HOST talks (1 kHz, as loud as the hum)
        let n = 24000;
        x[0] = sine(1000.0, 0.3, n);
        x[1] = sine(50.0, 0.3, n);
        let mut out = vec![0.0; n];
        mono(&mut m, &x, &W, &[1.0; INPUTS], &AUTO, true, &mut out);
        mono(&mut flat, &x, &W, &F, &AUTO, true, &mut out);
        assert!(m.dialog(0), "the voice lights DIALOG");
        assert!(!m.dialog(1), "a steady hum does not");
        assert!(m.share[0] > 0.9, "FOCUS full: the voice wins over an equally loud hum: {}", m.share[0]);
        assert!(flat.share[1] > 0.3, "FOCUS off: the hum takes its share: {}", flat.share[1]);
    }

    #[test]
    fn groups_buses_and_the_ducker() {
        let n = 24000;
        let r = RATE as f64;
        let sine = |hz: f64, a: f64| -> Vec<f64> { (0..n).map(|i| a * (2.0 * std::f64::consts::PI * hz * i as f64 / r).sin()).collect() };
        let mut x: Vec<Vec<f64>> = (0..INPUTS).map(|_| Vec::new()).collect();
        x[0] = sine(1000.0, 0.3); // HOST, group A, talking
        x[2] = sine(700.0, 0.3); // GUEST 1, group B, talking
        x[3] = sine(500.0, 0.001); // GUEST 2, group B, quiet
        x[7] = sine(300.0, 0.2); // REMOTE 2: music, the ducker
        let mut su = Setup { group: [0, 0, 1, 1, 0, 0, 0, DUCKER], ..Setup::default() };
        su.duck_db[7] = -20.0;
        su.assign[2] = [false, true, false, false];
        su.assign[3] = [false, true, false, false];
        su.assign[7] = [true, false, false, true];
        let mut m = AutoMix::default();
        let mut b = vec![vec![0.0; n]; BUSES];
        m.mix(&x, &su, true, &mut b);
        assert!(m.share[0] > 0.99, "HOST alone in A has all of A: {}", m.share[0]);
        assert!(m.share[2] > 0.99, "GUEST 1 has all of B, beside A: {}", m.share[2]);
        assert!((m.nom(&su.group, 0) - 1.0).abs() < 0.05 && (m.nom(&su.group, 1) - 1.0).abs() < 0.05, "each group its own one-mic budget");
        assert_eq!(m.share[7], 0.0, "the ducker takes no share");
        assert!((20.0 * m.duck[7].log10() + 20.0).abs() < 0.5, "talking dips the ducker 20 dB: {}", 20.0 * m.duck[7].log10());
        assert!(b[2].iter().all(|v| *v == 0.0), "nothing on BUS 3");
        let e = |v: &Vec<f64>| v[n - 4800..].iter().map(|y| y * y).sum::<f64>();
        assert!(e(&b[1]) > 0.0 && e(&b[3]) > 0.0, "GUEST 1 on BUS 2, the ducker on BUS 4");
        // everyone stops: the ducker comes back up after its hold
        let quiet: Vec<Vec<f64>> = x.iter().enumerate().map(|(i, v)| if i == 7 { sine(300.0, 0.2) } else if v.is_empty() { Vec::new() } else { vec![0.0; n] }).collect();
        for _ in 0..16 {
            m.mix(&quiet, &su, true, &mut b);
        }
        assert!(m.duck[7] > 0.9, "back up after the hold: {}", m.duck[7]);
    }

    #[test]
    fn mute_and_auto_keys() {
        let mut s = Input::new();
        assert_eq!(s.mode(), Mode::Auto, "in the automix by default");
        s.auto = false;
        assert_eq!(s.mode(), Mode::Man, "removed from the automix: straight through");
        s.mute = true;
        assert_eq!(s.mode(), Mode::Off, "MUTE wins");
    }

    #[test]
    fn modes_and_names() {
        assert_eq!(Mode::parse("AUTO"), Some(Mode::Auto));
        assert_eq!(Mode::parse("manual"), Some(Mode::Man));
        assert_eq!(Mode::parse("x"), None);
        assert_eq!(NAMES.len(), 8);
        assert_eq!(out_gain(-80.0), 0.0, "OUTPUT's bottom is off");
    }
}
