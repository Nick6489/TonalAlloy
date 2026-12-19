// SPDX-License-Identifier: AGPL-3.0-only
//! Curves of Tone Trace against the bands that Tonal Alloy makes of them, as the built plugin
//! plays them.

use crate::host::{Module, Result};
use crate::{Random, silence};
use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use tonal_alloy_curve::{Curve, Fit, choices, fits, load};
use tonal_alloy_design::{Complex, FilterType, Slope};
use tonal_alloy_protocol::params::{FREQUENCY, GAIN, Q, SLOPE, STATE, TYPE, Values, of_band};

/// How much farther off the plugin may be than the fit says: it is compared between the points
/// of the fit, too. Measured: 0.21 dB.
const MARGIN_DB: f64 = 0.3;

fn place<T: PartialEq>(all: &[T], one: &T) -> f64 {
    all.iter().position(|x| x == one).unwrap_or(0) as f64
}

fn settings(fit: &Fit) -> Values {
    let values = Values::default();
    for (i, b) in fit.bands.iter().enumerate() {
        values.set(of_band(i, STATE), 2.0);
        values.set(of_band(i, TYPE), place(&FilterType::ALL, &b.kind));
        values.set(of_band(i, SLOPE), place(&Slope::ALL, &b.slope));
        values.set(of_band(i, FREQUENCY), b.frequency_hz);
        values.set(of_band(i, GAIN), b.gain_db);
        values.set(of_band(i, Q), b.q);
    }
    values
}

/// The gain in dB of an impulse response at a frequency.
fn gain(response: &[f64], hz: f64, rate: f64) -> f64 {
    let z = Complex::from_angle(-TAU * hz / rate);
    let sum = response
        .iter()
        .rev()
        .fold(Complex::default(), |sum, x| sum * z + Complex::real(*x));
    sum.db()
}

struct Difference {
    largest_db: f64,
    at_hz: f64,
    /// What is left of noise when one is subtracted from the other, relative to its level.
    left_db: f64,
    /// The same for noise that ends at 19 kHz.
    audible_db: f64,
    /// The highest gains above 20 kHz, of Tone Trace and of the plugin.
    above_db: (f64, f64),
}

/// Removes everything above 19 kHz, with a filter that is done at 20 kHz.
fn without_highs(x: &[f64], rate: f64) -> Vec<f64> {
    let half = (rate * 0.004) as i64;
    let cut = 2.0 * 19_500.0 / rate;
    let weights: Vec<f64> = (-half..=half)
        .map(|n| {
            let angle = std::f64::consts::PI * n as f64;
            let ideal = if n == 0 {
                cut
            } else {
                (cut * angle).sin() / angle
            };
            let t = angle / half as f64;
            ideal * (0.42 + 0.5 * t.cos() + 0.08 * (2.0 * t).cos())
        })
        .collect();
    (0..x.len())
        .map(|i| {
            let from = i.saturating_sub(weights.len() - 1);
            let past = x[from..=i].iter().rev();
            past.zip(&weights).map(|(x, w)| x * w).sum()
        })
        .collect()
}

/// Plays an impulse and noise through the bands, and compares with the impulse response.
fn compare(plugin: &Module, fit: &Fit, response: &[f64], rate: f64) -> Result<Difference> {
    let mut ours = plugin.instance(rate, 2)?;
    ours.load(settings(fit).save())?;
    ours.start();
    ours.process(&mut silence(0.1, rate), &[]);
    let mut impulse = silence(1.0, rate);
    impulse[0][0] = 1.0;
    ours.process(&mut impulse, &[]);
    let (mut largest_db, mut at_hz) = (0.0, 0.0);
    let top = 20_000f64.min(0.45 * rate);
    for i in 0..=400 {
        let hz = 20.0 * (top / 20.0).powf(f64::from(i) / 400.0);
        let d = (gain(&impulse[0], hz, rate) - gain(response, hz, rate)).abs();
        if d.is_nan() || d > largest_db {
            (largest_db, at_hz) = (if d.is_nan() { f64::INFINITY } else { d }, hz);
        }
    }

    let mut above_db = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut hz = 20_000.0;
    while hz < 0.49 * rate {
        above_db.0 = above_db.0.max(gain(response, hz, rate));
        above_db.1 = above_db.1.max(gain(&impulse[0], hz, rate));
        hz += 100.0;
    }

    let noise = Random(99).sound((0.5 * rate) as usize);
    let left = |input: &[f64]| -> Result<f64> {
        let mut ours = plugin.instance(rate, 2)?;
        ours.load(settings(fit).save())?;
        ours.start();
        ours.process(&mut silence(0.1, rate), &[]);
        let mut played = [input.to_vec(), input.to_vec()];
        ours.process(&mut played, &[]);
        let (mut level, mut left) = (0.0, 0.0);
        for (n, out) in played[0].iter().enumerate() {
            let from = n.saturating_sub(response.len() - 1);
            let past = input[from..=n].iter().rev();
            let theirs: f64 = past.zip(response).map(|(x, h)| x * h).sum();
            level += theirs * theirs;
            left += (theirs - out).powi(2);
        }
        Ok(10.0 * (left / level).log10())
    };
    Ok(Difference {
        largest_db,
        at_hz,
        left_db: left(&noise[0])?,
        audible_db: left(&without_highs(&noise[0], rate))?,
        above_db,
    })
}

/// The samples of the files that Tone Trace writes: a header of 44 bytes, then single precision.
fn samples(path: &Path) -> Result<Vec<f64>> {
    let bytes = std::fs::read(path)?;
    let at = bytes
        .windows(4)
        .position(|w| w == b"data")
        .ok_or("no samples")?;
    let samples = bytes[at + 8..].as_chunks::<4>().0.iter();
    Ok(samples.map(|b| f64::from(f32::from_le_bytes(*b))).collect())
}

/// For every `name.ttm` in a folder with `ir-name/ToneTrace_IR_<rate>.wav`, as
/// `tonetrace-match export-ir` writes them. Returns how many comparisons failed.
pub fn run(plugin: &Module, folder: &Path) -> Result<usize> {
    let mut models: Vec<PathBuf> = std::fs::read_dir(folder)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "ttm"))
        .collect();
    models.sort();
    if models.is_empty() {
        return Err("no .ttm files there".into());
    }
    let mut failures = 0;
    println!(
        "curve, source, rate, bands: largest difference in the fit and in the plugin; what is left of noise;"
    );
    println!("the highest gain above 20 kHz in Tone Trace and in the plugin");
    for model in models {
        let name = model.file_stem().unwrap_or_default().to_string_lossy();
        let learned = load(&model)?;
        for rate in [44_100, 48_000, 96_000] {
            let file = folder.join(format!("ir-{name}/ToneTrace_IR_{rate}.wav"));
            let response = samples(&file)?;
            let finished = load(&file)?;
            for (source, curve) in [("wav", &finished), ("ttm", &learned)] {
                failures += one(plugin, &format!("{name} {source}"), curve, &response, rate)?;
            }
        }
    }
    Ok(failures)
}

fn one(plugin: &Module, name: &str, curve: &Curve, response: &[f64], rate: u32) -> Result<usize> {
    let mut failures = 0;
    let some = choices(fits(curve, 24));
    let last = some.len() - 1;
    for (i, fit) in some.iter().enumerate() {
        let count = fit.bands.len();
        if count != 8 && i != last {
            continue;
        }
        let d = compare(plugin, fit, response, f64::from(rate))?;
        // a model knows nothing of the rate, and its impulse response is cut off after 180 ms
        let is_good = !name.ends_with("wav") || d.largest_db <= fit.largest_db + MARGIN_DB;
        failures += usize::from(!is_good);
        println!(
            "{}{name:<15} {rate:>6} {count:>2}: {:.2} dB, {:.2} dB at {:.0} Hz; {:.0} dB, {:.0} to 19 kHz; above 20 kHz {:+.1} and {:+.1}",
            if is_good { "" } else { "FAILED " },
            fit.largest_db,
            d.largest_db,
            d.at_hz,
            d.left_db,
            d.audible_db,
            d.above_db.0,
            d.above_db.1
        );
    }
    Ok(failures)
}
