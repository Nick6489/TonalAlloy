// SPDX-License-Identifier: AGPL-3.0-only
//! Runs the same sound through ZL Equalizer 2 and Tonal Alloy, as whole plugins with the same
//! settings, and measures what is left when one is subtracted from the other.
//!
//! `cargo run --release -p tonal-alloy-null-test -- <ZL Equalizer 2.vst3> <Tonal Alloy.vst3>
//! [options]`
//!
//! `--only <group>` runs one group of random setups, `--shrink` finds the fewest bands that still
//! differ, and `--preset <file>` writes a preset as ZL Equalizer 2 saves it.
//!
//! `null-test --render <plugin> <state or -> <sample rate> <from> <to>` plays a file through any
//! plugin.
//!
//! `null-test - <Tonal Alloy.vst3> --curves <folder>` compares with curves of Tone Trace instead.

mod curves;
mod host;

use host::{Module, Plugin, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use tonal_alloy_protocol::params::*;

/// What is left may be at most this loud, relative to the output of ZL Equalizer 2. Measured:
/// -100 dB at worst, for a low pass at 32 Hz at a sample rate of 192 kHz. Its poles are so close
/// to 1 that the last digit of a coefficient shows. Everything else is below -150 dB.
const LIMIT_DB: f64 = -95.0;
/// The same with a gain scale, which ZL Equalizer 2 applies in single precision. Measured: -127.
const SCALED_LIMIT_DB: f64 = -120.0;
/// The same for a preset imported from it, whose values are rounded. Measured: -110.
const IMPORT_LIMIT_DB: f64 = -90.0;
/// The same with dynamics.
const DYNAMIC_IMPORT_LIMIT_DB: f64 = -80.0;
/// ZL Equalizer 2 keeps the past for its RMS in single precision. Measured: -149.
const RMS_LIMIT_DB: f64 = -140.0;

const TYPES: [&str; 11] = [
    "bell",
    "low shelf",
    "low pass",
    "high shelf",
    "high pass",
    "notch",
    "band pass",
    "tilt shelf",
    "flat tilt",
    "all pass",
    "flat gain",
];
const SLOPES: [usize; 7] = [6, 12, 24, 36, 48, 72, 96];
const MODES: [&str; 5] = ["stereo", "left", "right", "mid", "side"];
const RATES: [f64; 5] = [44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0];

/// The dynamics of a band, with the choices of ZL Equalizer 2.
#[derive(Clone, Copy, Debug)]
struct Dynamic {
    target_db: f64,
    is_bypassed: bool,
    is_automatic: bool,
    is_relative: bool,
    threshold: f64,
    relative: f64,
    offset: f64,
    knee: f64,
    knee_scale: f64,
    attack: f64,
    release: f64,
    smooth: f64,
    rms_ms: f64,
    rms_mix: f64,
    mode: usize,
    kind: usize,
    slope: usize,
    hz: f64,
    q: f64,
}

impl Dynamic {
    const PLAIN: Self = Self {
        target_db: -9.0,
        is_bypassed: false,
        is_automatic: false,
        is_relative: false,
        threshold: -30.0,
        relative: -10.0,
        offset: 0.0,
        knee: 8.0,
        knee_scale: 100.0,
        attack: 20.0,
        release: 80.0,
        smooth: 100.0,
        rms_ms: 0.0,
        rms_mix: 50.0,
        mode: 0,
        kind: 0,
        slope: 1,
        hz: 800.0,
        q: 1.0,
    };
}

#[derive(Clone, Copy)]
struct Band {
    kind: usize,
    slope: usize,
    mode: usize,
    hz: f64,
    db: f64,
    q: f64,
    /// Of a pass, in percent. 100 switches the pass scale off.
    strength: f64,
    is_bypassed: bool,
    dynamics: Option<Dynamic>,
}

/// The settings of a whole equalizer. A band has its place in the list.
#[derive(Clone)]
struct Setup {
    rate: f64,
    channels: usize,
    /// 0 is the direct form, 1 state variable, 2 parallel.
    structure: usize,
    bands: Vec<(usize, Band)>,
    output_db: f64,
    scale: f64,
    lookahead_ms: f64,
    inverts: bool,
    /// Which channels are let through, as in `MODES`.
    through: usize,
    bypass: bool,
    /// Whether the detectors hear the sidechain.
    is_external: bool,
    /// Samples per block of the host.
    block: usize,
}

impl Setup {
    fn of(bands: Vec<(usize, Band)>) -> Self {
        Self {
            rate: 48_000.0,
            channels: 2,
            structure: 0,
            bands,
            output_db: 0.0,
            scale: 100.0,
            lookahead_ms: 0.0,
            inverts: false,
            through: 0,
            bypass: false,
            is_external: false,
            block: host::BLOCK,
        }
    }

    /// How long both need to come to rest, in seconds. ZL Equalizer 2 moves its output gain by a
    /// factor of 1 in half a second, so that +30 dB take 15 seconds.
    fn rest(&self) -> f64 {
        0.1 + 0.55 * (10f64.powf(self.output_db / 20.0) - 1.0).abs()
    }

    fn describe(&self) -> String {
        let mut text = format!("{} Hz, {} ch", self.rate, self.channels);
        if self.through != 0 {
            text += &format!(", only {}", MODES[self.through]);
        }
        if self.lookahead_ms != 0.0 {
            text += &format!(", lookahead {} ms", self.lookahead_ms);
        }
        if (self.output_db, self.scale, self.inverts) != (0.0, 100.0, false) {
            let (db, scale) = (self.output_db, self.scale);
            text += &format!(", output {db}, scale {scale}, inverted {}", self.inverts);
        }
        for (place, b) in &self.bands {
            text += &format!(
                "\n      {}: {} {} dB/oct {} {} Hz {} dB Q {}{}",
                place + 1,
                TYPES[b.kind],
                SLOPES[b.slope],
                MODES[b.mode],
                b.hz,
                b.db,
                b.q,
                if b.is_bypassed { " bypassed" } else { "" }
            );
            if b.strength != 100.0 {
                text += &format!(" {} %", b.strength);
            }
            if let Some(d) = &b.dynamics {
                text += &format!("\n         {d:?}");
            }
        }
        text
    }

    /// The parameters of ZL Equalizer 2, as a host would send them.
    fn for_zl(&self, zl: &Plugin) -> Result<Vec<(u32, f64)>> {
        let mut all = vec![
            zl.choice("Filter Structure", self.structure, 6)?,
            zl.choice("Bypass", usize::from(self.bypass), 2)?,
            zl.choice("Phase Flip", usize::from(self.inverts), 2)?,
            zl.choice("Output Stereo", self.through, 5)?,
            zl.find("Output Gain", &self.output_db.to_string())?,
            zl.find("Gain Scale", &self.scale.to_string())?,
            zl.find("Lookahead", &self.lookahead_ms.to_string())?,
            zl.choice("External Side", usize::from(self.is_external), 2)?,
        ];
        for (n, b) in &self.bands {
            let state = if b.is_bypassed { 1 } else { 2 };
            all.extend([
                zl.choice(&format!("Filter Status{n}"), state, 3)?,
                zl.choice(&format!("Filter Type{n}"), b.kind, 11)?,
                zl.choice(&format!("Order{n}"), b.slope, 7)?,
                zl.choice(&format!("LRMode{n}"), b.mode, 5)?,
                zl.find(&format!("Freq{n}"), &b.hz.to_string())?,
                zl.find(&format!("Gain{n}"), &b.db.to_string())?,
                zl.find(&format!("Q{n}"), &b.q.to_string())?,
                zl.choice(
                    &format!("Pass Scale ON{n}"),
                    usize::from(b.strength != 100.0),
                    2,
                )?,
                zl.find(&format!("Pass Scale (%){n}"), &b.strength.to_string())?,
                zl.choice(
                    &format!("Dynamic ON{n}"),
                    usize::from(b.dynamics.is_some()),
                    2,
                )?,
            ]);
            let Some(d) = b.dynamics else { continue };
            for (name, on) in [
                ("Dynamic Bypass", d.is_bypassed),
                ("Threshold Mode", d.is_automatic),
                ("Threshold Reference", d.is_relative),
                ("Side Link", false),
            ] {
                all.push(zl.choice(&format!("{name}{n}"), usize::from(on), 2)?);
            }
            all.extend([
                zl.choice(&format!("Side Stereo Mode{n}"), d.mode, 5)?,
                zl.choice(&format!("Side Filter Type{n}"), d.kind, 4)?,
                zl.choice(&format!("Side Order{n}"), d.slope, 7)?,
            ]);
            for (name, value) in [
                ("Target Gain", d.target_db),
                ("Absolute Threshold (dB)", d.threshold),
                ("Relative Threshold (dB)", d.relative),
                ("Auto Threshold Offset (dB)", d.offset),
                ("Knee Width", d.knee),
                ("Auto Knee Scale (%)", d.knee_scale),
                ("Attack", d.attack),
                ("Release", d.release),
                ("Dynamic Smooth", d.smooth),
                ("Dynamic RMS Length", d.rms_ms),
                ("Dynamic RMS Mix", d.rms_mix),
                ("Side Freq", d.hz),
                ("Side Q", d.q),
            ] {
                all.push(zl.find(&format!("{name}{n}"), &value.to_string())?);
            }
        }
        Ok(all)
    }
}

const INPUT_PEAK: f64 = 0.25;
const PARTIAL_GROUP: &str = "passes at partial strength";
const LOOKAHEAD_GROUP: &str = "dynamics with lookahead";

/// Numbers that look random and are the same every time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64) as usize
    }

    /// Between two values, rounded to a step.
    fn between(&mut self, min: f64, max: f64, steps_per_unit: f64) -> f64 {
        ((min + self.next() * (max - min)) * steps_per_unit).round() / steps_per_unit
    }

    fn log(&mut self, min: f64, max: f64, steps_per_unit: f64) -> f64 {
        let x = min * (max / min).powf(self.next());
        (x * steps_per_unit).round() / steps_per_unit
    }

    fn sound(&mut self, len: usize) -> [Vec<f64>; 2] {
        [(); 2].map(|()| {
            (0..len)
                .map(|_| (self.next() * 2.0 - 1.0) * INPUT_PEAK)
                .collect()
        })
    }

    fn on(&mut self) -> bool {
        self.next() < 0.5
    }

    /// Noise whose level jumps every 60 ms, so that detectors have something to do.
    fn lively(&mut self, len: usize, rate: f64) -> [Vec<f64>; 2] {
        let mut sound = self.sound(len);
        let piece = (0.06 * rate) as usize;
        for from in (0..len).step_by(piece) {
            let gain = 10f64.powf(-2.5 * self.next());
            for channel in &mut sound {
                let end = (from + piece).min(len);
                channel[from..end].iter_mut().for_each(|x| *x *= gain);
            }
        }
        sound
    }

    /// `follows` allows thresholds that follow the signal.
    fn dynamic(&mut self, follows: bool, has_rms: bool) -> Dynamic {
        Dynamic {
            target_db: self.between(-15.0, 15.0, 100.0),
            is_bypassed: self.next() < 0.1,
            is_automatic: follows && self.on(),
            is_relative: follows && self.on(),
            threshold: self.between(-60.0, -10.0, 10.0),
            relative: self.between(-30.0, 0.0, 10.0),
            offset: self.between(-12.0, 12.0, 10.0),
            knee: self.between(0.0, 32.0, 100.0),
            knee_scale: self.between(0.0, 200.0, 10.0),
            attack: self.log(0.5, 300.0, 10.0),
            release: self.log(5.0, 1000.0, 10.0),
            smooth: [0.0, 100.0, 37.5][self.below(3)],
            rms_ms: if has_rms {
                self.between(1.0, 40.0, 10.0)
            } else {
                0.0
            },
            rms_mix: self.between(0.0, 100.0, 10.0),
            mode: self.below(5),
            kind: self.below(4),
            slope: self.below(7),
            hz: self.log(40.0, 12_000.0, 10.0),
            q: self.log(0.2, 6.0, 1000.0),
        }
    }

    /// A few bands, most of them dynamic.
    fn dynamic_setup(&mut self, channels: usize, follows: bool, has_rms: bool) -> Setup {
        let count = 1 + self.below(6);
        let gains = [0, 1, 3, 7, 8, 10];
        let bands = (0..count).map(|place| {
            let band = Band {
                kind: gains[self.below(6)],
                slope: self.below(7),
                mode: self.below(5),
                hz: self.log(30.0, 16_000.0, 10.0),
                db: self.between(-9.0, 9.0, 100.0),
                q: self.log(0.2, 6.0, 1000.0),
                strength: 100.0,
                is_bypassed: self.next() < 0.1,
                dynamics: (self.next() < 0.8).then(|| self.dynamic(follows, has_rms)),
            };
            (place, band)
        });
        let bands = bands.collect();
        Setup {
            rate: RATES[self.below(4)],
            channels,
            is_external: self.on(),
            ..Setup::of(bands)
        }
    }

    fn setup(&mut self, channels: usize, structure: usize, is_scaled: bool) -> Setup {
        let count = 1 + self.below(24);
        // many strong bands would leave nothing, or far too much
        let range = if count > 6 { 9.0 } else { 30.0 };
        let mut places: Vec<usize> = (0..24).collect();
        let bands = (0..count).map(|_| {
            let place = places.swap_remove(self.below(places.len()));
            // passes and notches take sound away, so there are fewer of them
            let gentle = [0, 1, 3, 7, 8, 9, 10];
            let kind = if count > 6 && self.next() < 0.85 {
                gentle[self.below(7)]
            } else {
                self.below(11)
            };
            let band = Band {
                kind,
                slope: self.below(7),
                mode: self.below(5),
                hz: self.log(10.0, 160_000.0, 10.0),
                db: self.between(-range, range, 100.0),
                q: self.log(0.025, 25.0, 1000.0),
                strength: 100.0,
                is_bypassed: self.next() < 0.1,
                dynamics: None,
            };
            (place, band)
        });
        let bands = bands.collect();
        Setup {
            rate: RATES[self.below(5)],
            channels,
            structure,
            bands,
            output_db: self.between(-12.0, 12.0, 100.0),
            scale: if is_scaled {
                self.between(-100.0, 200.0, 10.0)
            } else {
                100.0
            },
            lookahead_ms: 0.0,
            inverts: self.next() < 0.5,
            through: 0,
            bypass: false,
            is_external: false,
            block: host::BLOCK,
        }
    }
}

// ---- the state of ZL Equalizer 2

/// The text inside a saved state of a JUCE plugin, as the tree its presets contain.
fn tree(state: &[u8]) -> Result<Value> {
    let text = String::from_utf8_lossy(state);
    let start = text.find("<ParaState").ok_or("no state of ZL")?;
    let mut open: Vec<Value> = Vec::new();
    for tag in text[start..].split('<').skip(1) {
        let (tag, _) = tag.split_once('>').ok_or("a tag without end")?;
        let is_end = tag.starts_with('/');
        if !is_end {
            let name = tag.split([' ', '/']).next().unwrap_or_default();
            let mut parts = tag[name.len()..].split('"');
            let mut properties = serde_json::Map::new();
            while let (Some(key), Some(value)) = (parts.next(), parts.next()) {
                properties.insert(key.trim().trim_end_matches('=').into(), value.into());
            }
            open.push(json!({"type": name, "properties": properties, "children": []}));
        }
        if is_end || tag.ends_with('/') {
            let done = open.pop().ok_or("an end without a start")?;
            match open.last_mut() {
                Some(parent) => parent["children"]
                    .as_array_mut()
                    .ok_or("no children")?
                    .push(done),
                None => return Ok(done),
            }
        }
    }
    Err("the state stops early".into())
}

/// The values ZL Equalizer 2 really has. It keeps them in single precision.
fn values(tree: &Value) -> HashMap<String, f64> {
    let all = tree["children"].as_array().into_iter().flatten();
    let all = all.filter(|n| n["type"] == "Para");
    let all = all.flat_map(|n| n["children"].as_array().into_iter().flatten());
    all.filter_map(|n| {
        let of = |key: &str| n["properties"][key].as_str();
        let value: f64 = of("value")?.parse().ok()?;
        Some((of("id")?.to_owned(), f64::from(value as f32)))
    })
    .collect()
}

/// The same settings for Tonal Alloy, written down here once more and not taken from the import
/// of presets, so that each checks the other.
fn translate(zl: &HashMap<String, f64>) -> Values {
    let ours = Values::default();
    let set = |index: usize, id: String| {
        if let Some(value) = zl.get(&id) {
            ours.set(index, *value);
        }
    };
    set(BYPASS, "total_bypass".into());
    set(OUTPUT_GAIN, "total_output_gain".into());
    set(GAIN_SCALE, "total_gain_scale".into());
    set(INVERT, "total_phase_flip".into());
    set(OUTPUT_CHANNELS, "total_output_stereo".into());
    set(LOOKAHEAD, "total_lookahead".into());
    let structure = zl.get("total_filter_structure").copied();
    ours.set(PARALLEL, f64::from(u8::from(structure == Some(2.0))));
    for b in 0..24 {
        for (field, id) in [
            (STATE, "filter_status"),
            (TYPE, "filter_type"),
            (SLOPE, "order"),
            (CHANNELS, "lr_mode"),
            (FREQUENCY, "freq"),
            (GAIN, "gain"),
            (Q, "q"),
            (TARGET_GAIN, "target_gain"),
            (THRESHOLD_MODE, "threshold_mode"),
            (THRESHOLD_REFERENCE, "threshold_reference"),
            (THRESHOLD, "absolute_threshold"),
            (RELATIVE_THRESHOLD, "relative_threshold"),
            (THRESHOLD_OFFSET, "auto_threshold_offset"),
            (KNEE, "knee_width"),
            (KNEE_SCALE, "auto_knee_scale"),
            (ATTACK, "attack"),
            (RELEASE, "release"),
            (SMOOTHNESS, "dynamic_smooth"),
            (RMS_LENGTH, "dynamic_rms_length"),
            (RMS_MIX, "dynamic_rms_mix"),
            (DETECTOR_CHANNELS, "side_lr_mode"),
            (DETECTOR_FILTER, "side_link"),
            (DETECTOR_TYPE, "side_filter_type"),
            (DETECTOR_SLOPE, "side_order"),
            (DETECTOR_FREQUENCY, "side_freq"),
            (DETECTOR_Q, "side_q"),
        ] {
            set(of_band(b, field), format!("{id}{b}"));
        }
        set(of_band(b, DETECTOR_SOURCE), "total_external_side".into());
        let is_on = |id: &str| zl.get(&format!("{id}{b}")).is_some_and(|v| *v > 0.5);
        if is_on("pass_scale_on") {
            set(of_band(b, STRENGTH), format!("pass_scale_v{b}"));
        }
        if is_on("dynamic_on") {
            let state = if is_on("dynamic_bypass") { 1.0 } else { 2.0 };
            ours.set(of_band(b, DYNAMICS), state);
        }
    }
    ours
}

// ---- the comparison

struct Both {
    zl: Module,
    ours: Module,
}

struct Outcome {
    /// What is left with exactly the same values.
    exact: f64,
    /// What is left when the settings went through a preset.
    imported: f64,
    /// Of both, in samples.
    latency: (u32, u32),
    preset: String,
}

/// The loudest difference, in dB relative to the loudest sample of `zl`. Filters against each
/// other can leave nothing but rounding errors, so that counts as at least 120 dB below the input.
fn left_over(zl: &[Vec<f64>; 2], ours: &[Vec<f64>; 2], channels: usize) -> f64 {
    let (mut peak, mut most) = (INPUT_PEAK * 1e-6, 0.0f64);
    for c in 0..channels {
        for (a, b) in zl[c].iter().zip(&ours[c]) {
            peak = peak.max(a.abs());
            let d = (a - b).abs();
            // not a number must not pass for silence
            most = if d.is_nan() {
                f64::INFINITY
            } else {
                most.max(d)
            };
        }
    }
    // an exact null has no level
    20.0 * (most / peak).log10().max(-20.0)
}

fn silence(seconds: f64, rate: f64) -> [Vec<f64>; 2] {
    [(); 2].map(|()| vec![0.0; (seconds * rate) as usize])
}

impl Both {
    fn compare(&self, setup: &Setup, random: &mut Random) -> Result<Outcome> {
        let (rate, channels) = (setup.rate, setup.channels);
        let mut zl = self.zl.instance(rate, channels)?;
        zl.start();
        zl.block = setup.block;
        // in silence, so that nothing of the change is left in any filter
        zl.process(&mut silence(setup.rest(), rate), &setup.for_zl(&zl)?);
        let tree = tree(&zl.save())?;
        let has = values(&tree);
        for (n, b) in &setup.bands {
            let near = |id: &str, want: f64| {
                let got = has.get(&format!("{id}{n}")).copied().unwrap_or(f64::NAN);
                if (got - want).abs() <= 1e-3 * want.abs().max(0.1) {
                    Ok(())
                } else {
                    Err(format!("{id}{n} is {got} and not {want}"))
                }
            };
            near("filter_type", b.kind as f64)?;
            near("order", b.slope as f64)?;
            near("lr_mode", b.mode as f64)?;
            near("freq", b.hz)?;
            near("gain", b.db)?;
            near("q", b.q)?;
        }
        let preset = json!({"format": "ZLEqualizerPreset", "version": 1, "state": tree});
        let preset = serde_json::to_string_pretty(&preset)?;
        let imported = Values::default();
        for (i, value) in tonal_alloy_preset::read(&preset)?.changes {
            imported.set(i, value);
        }
        imported.set(BYPASS, f64::from(u8::from(setup.bypass)));

        let is_dynamic = setup.bands.iter().any(|(_, b)| b.dynamics.is_some());
        let len = rate as usize;
        let (sound, side) = if is_dynamic {
            (random.lively(len, rate), random.lively(len, rate))
        } else {
            (random.sound(len), random.sound(len))
        };
        let mut reference = sound.clone();
        zl.process_with(&mut reference, Some(&side), &[]);
        let run = |values: &Values| -> Result<(f64, u32)> {
            let mut ours = self.ours.instance(rate, channels)?;
            ours.load(values.save())?;
            ours.start();
            ours.process(&mut silence(0.1, rate), &[]);
            let mut result = sound.clone();
            ours.process_with(&mut result, Some(&side), &[]);
            Ok((left_over(&reference, &result, channels), ours.latency()))
        };
        let (exact, latency) = run(&translate(&has))?;
        Ok(Outcome {
            exact,
            imported: run(&imported)?.0,
            latency: (zl.latency(), latency),
            preset,
        })
    }

    /// The fewest bands of a setup that does not null which still leave more than `limit`.
    fn shrink(&self, setup: &Setup, limit: f64) -> Result<Setup> {
        let mut least = setup.clone();
        let mut i = 0;
        while i < least.bands.len() {
            let mut less = least.clone();
            less.bands.remove(i);
            if self.compare(&less, &mut Random(1))?.exact > limit {
                least = less;
            } else {
                i += 1;
            }
        }
        Ok(least)
    }

    /// Changes settings during sound. Returns what is left around the change and well after it.
    fn move_one(&self, random: &mut Random) -> Result<(f64, f64)> {
        let rate = 48_000.0;
        let mut setup = Setup::of(vec![(
            0,
            Band {
                kind: 0,
                slope: 1,
                mode: 0,
                hz: 400.0,
                db: 6.0,
                q: 1.0,
                strength: 100.0,
                is_bypassed: false,
                dynamics: None,
            },
        )]);
        let mut zl = self.zl.instance(rate, 2)?;
        zl.start();
        zl.process(&mut silence(0.1, rate), &setup.for_zl(&zl)?);
        let mut ours = self.ours.instance(rate, 2)?;
        ours.load(translate(&values(&tree(&zl.save())?)).save())?;
        ours.start();
        let mut a = random.sound(48_000);
        let mut b = a.clone();
        zl.process(&mut a, &[]);
        ours.process(&mut b, &[]);
        let band = &mut setup.bands[0].1;
        (band.hz, band.db, band.q) = (2500.0, -6.0, 0.5);
        let for_zl = setup.for_zl(&zl)?;
        let for_ours = [
            ours.find("Band 1 Frequency", "2500")?,
            ours.find("Band 1 Gain", "-6")?,
            ours.find("Band 1 Q", "0.5")?,
        ];
        let mut moving = random.sound(4_800);
        let mut moved = moving.clone();
        zl.process(&mut moving, &for_zl);
        ours.process(&mut moved, &for_ours);
        let around = left_over(&moving, &moved, 2);
        for _ in 0..2 {
            a = random.sound(48_000);
            b = a.clone();
            zl.process(&mut a, &[]);
            ours.process(&mut b, &[]);
        }
        Ok((around, left_over(&a, &b, 2)))
    }
}

/// The worst of several comparisons.
struct Group {
    name: &'static str,
    count: usize,
    exact: (f64, String),
    imported: (f64, String),
    failures: usize,
}

impl Group {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            count: 0,
            exact: (f64::NEG_INFINITY, String::new()),
            imported: (f64::NEG_INFINITY, String::new()),
            failures: 0,
        }
    }

    fn add(&mut self, setup: &Setup, outcome: &Outcome) {
        self.count += 1;
        let dynamics = || setup.bands.iter().filter_map(|(_, b)| b.dynamics);
        let has_rms = dynamics().any(|d| d.rms_ms > 0.0);
        let import_limit = if dynamics().next().is_some() {
            DYNAMIC_IMPORT_LIMIT_DB
        } else {
            IMPORT_LIMIT_DB
        };
        let limit = if has_rms {
            RMS_LIMIT_DB
        } else if setup.scale == 100.0 {
            LIMIT_DB
        } else {
            SCALED_LIMIT_DB
        };
        let expected = (setup.lookahead_ms / 1000.0 * setup.rate).round() as u32;
        let is_in_time = outcome.latency == (expected, expected);
        if outcome.exact > limit || outcome.imported > import_limit || !is_in_time {
            self.failures += 1;
            if self.failures <= 3 {
                println!(
                    "FAILED {}: {:.0} dB, imported {:.0} dB, latency {:?}\n      {}",
                    self.name,
                    outcome.exact,
                    outcome.imported,
                    outcome.latency,
                    setup.describe()
                );
            }
        }
        if outcome.exact > self.exact.0 {
            self.exact = (outcome.exact, setup.describe());
        }
        if outcome.imported > self.imported.0 {
            self.imported = (outcome.imported, setup.describe());
        }
    }

    fn report(self) -> usize {
        println!(
            "{:<28} {:>4} setups  {:>5} dB  imported {:>5} dB  {} failed",
            self.name,
            self.count,
            self.exact.0.round(),
            self.imported.0.round(),
            self.failures
        );
        self.failures
    }
}

/// Plays a file through a plugin in a saved state, or with settings from a text file with lines
/// such as `Output Gain = 3`. The files are raw 64-bit samples: main left
/// and right and sidechain left and right in turn, and left and right of the result.
fn render(plugin: &Path, state: &str, rate: f64, from: &str, to: &str) -> Result<()> {
    let module = Module::open(plugin)?;
    let mut plugin = module.instance(rate, 2)?;
    let mut changes = Vec::new();
    if state.ends_with(".txt") {
        for line in std::fs::read_to_string(state)?.lines() {
            let (name, value) = line.split_once(" = ").ok_or("not `name = value`")?;
            changes.push(plugin.choose(name, value)?);
        }
    } else if state != "-" {
        plugin.load(std::fs::read(state)?)?;
    }
    plugin.start();
    plugin.process(&mut silence(0.5, rate), &changes);
    println!("latency {}, 64 bits {}", plugin.latency(), plugin.is_double);
    for (name, value) in plugin.describe() {
        println!("{name} = {value}");
    }
    let bytes = std::fs::read(from)?;
    let samples: Vec<f64> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b))
        .collect();
    let channel = |c: usize| samples.iter().skip(c).step_by(4).copied().collect();
    let mut sound = [channel(0), channel(1)];
    let side = [channel(2), channel(3)];
    plugin.process_with(&mut sound, Some(&side), &[]);
    let pairs = sound[0].iter().zip(&sound[1]);
    let bytes: Vec<u8> = pairs
        .flat_map(|(l, r)| [*l, *r])
        .flat_map(f64::to_le_bytes)
        .collect();
    std::fs::write(to, bytes)?;
    Ok(())
}

fn run() -> Result<usize> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [what, plugin, state, rate, from, to] = &arguments[..]
        && what == "--render"
    {
        host::prepare();
        render(Path::new(plugin), state, rate.parse()?, from, to)?;
        return Ok(0);
    }
    let option = |name: &str| {
        let at = arguments.iter().position(|a| a == name)?;
        arguments.get(at + 1).map(String::as_str)
    };
    let (only, preset) = (option("--only"), option("--preset"));
    let shrinks = arguments.iter().any(|a| a == "--shrink");
    let [zl, ours, ..] = &arguments[..] else {
        return Err("usage: null-test <ZL Equalizer 2.vst3> <Tonal Alloy.vst3> [options]".into());
    };
    host::prepare();
    if let Some(folder) = option("--curves") {
        return curves::run(&Module::open(Path::new(ours))?, Path::new(folder));
    }
    let both = Both {
        zl: Module::open(Path::new(zl))?,
        ours: Module::open(Path::new(ours))?,
    };
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    let mut failures = 0;

    let mut group = Group::new("each type and slope");
    for kind in 0..if only.is_some() { 0 } else { 11 } {
        for slope in 0..7 {
            let band = Band {
                kind,
                slope,
                mode: 0,
                hz: 1234.5,
                db: -7.5,
                q: 1.25,
                strength: 100.0,
                is_bypassed: false,
                dynamics: None,
            };
            let setup = Setup::of(vec![(slope, band)]);
            group.add(&setup, &both.compare(&setup, &mut random)?);
        }
    }
    failures += group.report();

    let mut group = Group::new("one control at a time");
    let plain = Band {
        kind: 0,
        slope: 1,
        mode: 0,
        hz: 800.0,
        db: 6.0,
        q: 1.0,
        strength: 100.0,
        is_bypassed: false,
        dynamics: None,
    };
    let mut setups = Vec::new();
    let mut with = |change: &dyn Fn(&mut Setup)| {
        let mut setup = Setup::of(vec![(3, plain)]);
        change(&mut setup);
        setups.push(setup);
    };
    for rate in RATES {
        with(&|s| s.rate = rate);
    }
    for mode in 0..5 {
        with(&|s| s.bands[0].1.mode = mode);
        with(&|s| {
            s.bands[0].1.mode = mode;
            s.channels = 1;
        });
        with(&|s| {
            s.bands.push((
                1,
                Band {
                    mode,
                    hz: 3000.0,
                    ..plain
                },
            ))
        });
        with(&|s| {
            s.bands.push((
                9,
                Band {
                    mode,
                    hz: 3000.0,
                    ..plain
                },
            ))
        });
    }
    for scale in [-100.0, 0.0, 50.0, 200.0] {
        with(&|s| s.scale = scale);
    }
    for db in [-7.5, 11.25] {
        with(&|s| s.output_db = db);
    }
    with(&|s| s.inverts = true);
    with(&|s| s.bands[0].1.is_bypassed = true);
    for hz in [10.0, 23_000.0, 30_000.0, 160_000.0] {
        with(&|s| s.bands[0].1.hz = hz);
    }
    for q in [0.025, 25.0] {
        with(&|s| s.bands[0].1.q = q);
    }
    for through in 1..5 {
        with(&|s| s.through = through);
        with(&|s| (s.through, s.inverts) = (through, true));
        with(&|s| (s.through, s.channels) = (through, 1));
    }
    for setup in setups.iter().filter(|_| only.is_none()) {
        let outcome = both.compare(setup, &mut random)?;
        group.add(setup, &outcome);
    }
    failures += group.report();

    let mut group = Group::new(PARTIAL_GROUP);
    if only.is_none_or(|o| o == PARTIAL_GROUP) {
        let mut random = Random(77);
        for slope in (0..7).cycle().take(210) {
            let count = 1 + random.below(3);
            let bands = (0..count).map(|place| {
                let band = Band {
                    kind: [2, 4][random.below(2)],
                    slope: if place == 0 { slope } else { random.below(7) },
                    mode: random.below(5),
                    hz: random.log(10.0, 160_000.0, 10.0),
                    q: random.log(0.1, 10.0, 1000.0),
                    strength: random.between(0.0, 99.9, 10.0),
                    ..plain
                };
                (place, band)
            });
            let bands = bands.collect();
            let setup = Setup {
                rate: RATES[random.below(5)],
                channels: 1 + random.below(2),
                ..Setup::of(bands)
            };
            let outcome = both.compare(&setup, &mut random)?;
            group.add(&setup, &outcome);
        }
    }
    failures += group.report();

    for (name, count, channels, structure, is_scaled) in [
        ("random, stereo", 300, 2, 0, false),
        ("random, mono", 100, 1, 0, false),
        ("random with gain scale", 100, 2, 0, true),
        ("ZL in state variable form", 60, 2, 1, false),
        ("parallel form, random", 150, 2, 2, false),
        ("parallel form, random, mono", 60, 1, 2, false),
    ] {
        // each group has numbers of its own, so that it can run alone
        let seed = name.bytes().fold(7, |a, b| a * 31 + u64::from(b));
        let mut random = Random(seed);
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let mut group = Group::new(name);
        for _ in 0..count {
            let setup = random.setup(channels, structure, is_scaled);
            let outcome = both.compare(&setup, &mut random)?;
            if shrinks && outcome.exact > -120.0 && group.failures < 8 {
                let least = both.shrink(&setup, -120.0)?;
                println!("{:.0} dB, least: {}", outcome.exact, least.describe());
            }
            if let Some(file) = preset
                && setup.bands.len() == 5
                && !Path::new(file).exists()
            {
                std::fs::write(file, &outcome.preset)?;
                println!("preset written to {file}:\n      {}", setup.describe());
            }
            group.add(&setup, &outcome);
        }
        failures += group.report();
    }
    let plain_dynamic = |change: &dyn Fn(&mut Dynamic)| {
        let mut d = Dynamic::PLAIN;
        change(&mut d);
        let mut setup = Setup::of(vec![(
            2,
            Band {
                dynamics: Some(d),
                ..plain
            },
        )]);
        if d.is_automatic || d.is_relative {
            setup.block = 1;
        }
        setup
    };
    let mut group = Group::new("dynamics, one at a time");
    let mut setups = vec![
        plain_dynamic(&|_| {}),
        plain_dynamic(&|d| d.target_db = 12.0),
        plain_dynamic(&|d| d.is_bypassed = true),
        plain_dynamic(&|d| d.knee = 0.0),
        plain_dynamic(&|d| d.smooth = 0.0),
        plain_dynamic(&|d| d.smooth = 40.0),
        plain_dynamic(&|d| (d.attack, d.release) = (0.0, 0.0)),
        plain_dynamic(&|d| (d.rms_ms, d.rms_mix) = (10.0, 100.0)),
        plain_dynamic(&|d| (d.rms_ms, d.rms_mix) = (25.0, 50.0)),
        plain_dynamic(&|d| d.is_relative = true),
        plain_dynamic(&|d| d.is_automatic = true),
        plain_dynamic(&|d| (d.is_automatic, d.is_relative) = (true, true)),
    ];
    for mode in 1..5 {
        setups.push(plain_dynamic(&|d| d.mode = mode));
    }
    for kind in 1..4 {
        setups.push(plain_dynamic(&|d| d.kind = kind));
    }
    for slope in 0..7 {
        setups.push(plain_dynamic(&|d| d.slope = slope));
    }
    for kind in [1, 3, 7, 8, 10] {
        for slope in [0, 1, 3] {
            let mut setup = plain_dynamic(&|_| {});
            (setup.bands[0].1.kind, setup.bands[0].1.slope) = (kind, slope);
            setups.push(setup);
        }
    }
    let mut external = plain_dynamic(&|_| {});
    external.is_external = true;
    setups.push(external);
    for setup in &setups {
        if only.is_some_and(|o| o != group.name) {
            break;
        }
        let outcome = both.compare(setup, &mut random)?;
        if arguments.iter().any(|a| a == "--each") {
            println!("{:.0} dB  {}", outcome.exact, setup.describe());
        }
        group.add(setup, &outcome);
    }
    failures += group.report();

    for (name, count, channels, follows, has_rms, block, structure) in [
        ("dynamics, random", 150, 2, false, false, host::BLOCK, 0),
        (
            "dynamics, random, mono",
            60,
            1,
            false,
            false,
            host::BLOCK,
            0,
        ),
        ("dynamics with RMS", 60, 2, false, true, host::BLOCK, 0),
        ("dynamics that learn", 60, 2, true, false, 1, 0),
        (LOOKAHEAD_GROUP, 100, 2, false, false, host::BLOCK, 0),
        (
            "dynamics, parallel form",
            100,
            2,
            false,
            false,
            host::BLOCK,
            2,
        ),
    ] {
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let seed = name.bytes().fold(7, |a, b| a * 31 + u64::from(b));
        let mut random = Random(seed);
        let mut group = Group::new(name);
        for _ in 0..count {
            let mut setup = random.dynamic_setup(channels, follows, has_rms);
            (setup.block, setup.structure) = (block, structure);
            if name == LOOKAHEAD_GROUP {
                setup.lookahead_ms = random.between(0.1, 20.0, 10.0);
            }
            let outcome = both.compare(&setup, &mut random)?;
            if shrinks && outcome.exact > -100.0 && group.failures < 4 {
                let least = both.shrink(&setup, -100.0)?;
                println!("{:.0} dB, least: {}", outcome.exact, least.describe());
            }
            group.add(&setup, &outcome);
        }
        failures += group.report();
    }
    if only.is_some() {
        return Ok(failures);
    }

    let mut group = Group::new("bypass of the equalizer");
    for channels in [1, 2] {
        let mut setup = random.setup(channels, 0, true);
        setup.bypass = true;
        group.add(&setup, &both.compare(&setup, &mut random)?);
    }
    failures += group.report();

    let mut group = Group::new("parallel form, each alone");
    for kind in 0..11 {
        for slope in 0..7 {
            let band = Band {
                kind,
                slope,
                ..plain
            };
            let mut setup = Setup::of(vec![(0, band)]);
            setup.structure = 2;
            group.add(&setup, &both.compare(&setup, &mut random)?);
        }
    }
    failures += group.report();

    let (around, after) = both.move_one(&mut random)?;
    println!("a band that moves: {around:.0} dB at the change, {after:.0} dB a second later");
    failures += usize::from(after > LIMIT_DB);

    Ok(failures)
}

fn main() -> ExitCode {
    match run() {
        Ok(0) => ExitCode::SUCCESS,
        Ok(n) => {
            println!("{n} comparisons failed");
            ExitCode::FAILURE
        }
        Err(e) => {
            println!("FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}
