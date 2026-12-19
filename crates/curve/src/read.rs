// SPDX-License-Identifier: AGPL-3.0-only
//! From a file to a curve.

use std::f64::consts::TAU;
use std::path::Path;
use tonal_alloy_design::Complex;

/// Where a curve comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    /// A correction model of Tone Trace, `.ttm`: what it has learned, before Correction Strength
    /// and the changes by hand.
    Model,
    /// The same with the changes made by hand, as Tone Trace 2 can write it: the curve that is heard.
    Finished,
    /// An impulse response, `.wav`: all that a linear equalizer does, at one sample rate.
    ImpulseResponse,
}

/// Gains over frequency.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    /// Where it comes from.
    pub source: Source,
    /// Frequencies in Hz, rising, with their gains in dB.
    pub points: Vec<(f64, f64)>,
    /// The sample rate it is meant for, if for one only.
    pub sample_rate: Option<f64>,
}

/// The lowest and highest frequency that is read from an impulse response.
const AUDIBLE_HZ: (f64, f64) = (20.0, 20_000.0);
/// Points per octave read from an impulse response. Tone Trace has at most 30 bands per octave.
const PER_OCTAVE: f64 = 36.0;
/// Longer files are recordings.
const MAX_IMPULSE_SECONDS: f64 = 3.0;
/// No file of these kinds is nearly as long.
const MAX_BYTES: u64 = 32 << 20;
/// A gain that no correction has. The same limit as in Tone Trace.
const MAX_DB: f64 = 60.0;

/// Reads a file.
///
/// # Errors
/// A sentence for the user, if it is none of the known files or damaged.
pub fn load(path: &Path) -> Result<Curve, String> {
    let cannot = |e: std::io::Error| format!("The file cannot be read: {e}.");
    if std::fs::metadata(path).map_err(cannot)?.len() > MAX_BYTES {
        return Err("This file is much too large for a correction curve.".into());
    }
    read(&std::fs::read(path).map_err(cannot)?)
}

/// Reads the contents of a file.
///
/// # Errors
/// A sentence for the user, if it is none of the known files or damaged.
pub fn read(bytes: &[u8]) -> Result<Curve, String> {
    if bytes.starts_with(b"RIFF") {
        return impulse_response(bytes);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| UNKNOWN)?;
    let text = text.trim_start_matches('\u{feff}');
    let is_spectrum = text.starts_with("ToneTraceSpectrum");
    // a match preset of ZL Equalizer 2 is nothing but lines of two numbers
    let is_table = text.lines().take(3).count() == 3
        && text.lines().take(3).all(|l| {
            let mut fields = l.split(',').map(|f| f.trim().parse::<f64>().is_ok());
            fields.next() == Some(true) && fields.next() == Some(true) && fields.next().is_none()
        });
    if is_spectrum || is_table {
        return Err(
            "This file holds the spectrum of a recording, not a correction. Match two recordings \
             in Tone Trace, and import the impulse response it exports."
                .into(),
        );
    }
    if text.starts_with("ToneTraceModel") {
        return model(text);
    }
    Err(UNKNOWN.into())
}

const UNKNOWN: &str = "This is not a correction curve. Tonal Alloy reads correction models and \
                       impulse responses of Tone Trace.";
const DAMAGED: &str = "This correction model is damaged.";

// ---- .ttm

fn model(text: &str) -> Result<Curve, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut after = |name: &str| -> Result<&str, String> {
        let (key, value) = lines.next().and_then(|l| l.split_once(' ')).unzip();
        value.filter(|_| key == Some(name)).ok_or(DAMAGED.into())
    };
    let version = after("ToneTraceModel")?.trim();
    if version != "1" && version != "2" {
        return Err("This correction model is of a newer Tone Trace and not known yet.".into());
    }
    for name in ["mode", "range", "resolution"] {
        after(name)?;
    }
    let count = after("nodes")?.trim().parse().map_err(|_| DAMAGED)?;
    let learned = points::<3>(&mut lines, count)?;
    if version == "1" {
        return match lines.next() {
            None => checked(learned, Source::Model),
            Some(_) => Err(DAMAGED.into()),
        };
    }
    // the settings are for Tone Trace. The curve that it makes of everything is for other programs
    let mut curve = None;
    while let Some(line) = lines.next() {
        let words: Vec<_> = line.split_ascii_whitespace().collect();
        let ["section", name, count] = words[..] else {
            return Err(DAMAGED.into());
        };
        let count: usize = count.parse().map_err(|_| DAMAGED)?;
        if name == "curve" {
            curve = Some(points::<2>(&mut lines, count)?);
        } else if (0..count).any(|_| lines.next().is_none()) {
            return Err(DAMAGED.into());
        }
    }
    let curve = curve.ok_or(
        "This correction model does not contain its finished curve. In Tone Trace, choose Export \
         and then Impulse Response, and import that.",
    )?;
    checked(curve, Source::Finished)
}

/// The first two of `N` numbers on each of the next lines: a frequency and a gain.
fn points<'a, const N: usize>(
    lines: &mut impl Iterator<Item = &'a str>,
    count: usize,
) -> Result<Vec<(f64, f64)>, String> {
    let mut all = Vec::new();
    for _ in 0..count {
        let words = lines.next().ok_or(DAMAGED)?.split_ascii_whitespace();
        let numbers: Result<Vec<f64>, _> = words.map(str::parse).collect();
        match numbers.as_deref() {
            Ok([hz, db, rest @ ..]) if rest.len() + 2 == N => all.push((*hz, *db)),
            _ => return Err(DAMAGED.into()),
        }
    }
    Ok(all)
}

fn checked(points: Vec<(f64, f64)>, source: Source) -> Result<Curve, String> {
    let is_rising = points.is_sorted_by(|a, b| a.0 < b.0);
    let is_possible = |(hz, db): &(f64, f64)| *hz > 0.0 && hz.is_finite() && db.abs() <= MAX_DB;
    if points.len() < 2 || !is_rising || !points.iter().all(is_possible) {
        return Err(DAMAGED.into());
    }
    Ok(Curve {
        source,
        points,
        sample_rate: None,
    })
}

// ---- .wav

fn impulse_response(bytes: &[u8]) -> Result<Curve, String> {
    let (samples, rate) = wave(bytes)?;
    let seconds = samples.len() as f64 / rate;
    let peak = samples.iter().fold(0.0f64, |a, x| a.max(x.abs()));
    let first = samples.iter().position(|x| x.abs() >= peak * 0.5);
    // a minimum-phase response starts with its peak
    let starts_at_once = first.is_some_and(|i| i as f64 <= 0.02 * rate);
    if seconds > MAX_IMPULSE_SECONDS || !starts_at_once {
        return Err(
            "This is a recording and not an impulse response. In Tone Trace, choose Export and \
             then Impulse Response."
                .into(),
        );
    }
    if peak == 0.0 || !peak.is_finite() {
        return Err("This impulse response is silent or damaged.".into());
    }
    let top = AUDIBLE_HZ.1.min(0.45 * rate);
    let count = ((top / AUDIBLE_HZ.0).log2() * PER_OCTAVE).ceil();
    let points = (0..=count as usize).map(|i| {
        let hz = AUDIBLE_HZ.0 * (top / AUDIBLE_HZ.0).powf(i as f64 / count);
        // Horner's scheme from the last sample to the first
        let z = Complex::from_angle(-TAU * hz / rate);
        let sum = samples
            .iter()
            .rev()
            .fold(Complex::default(), |sum, x| sum * z + Complex::real(*x));
        (hz, sum.db().clamp(-MAX_DB, MAX_DB))
    });
    Ok(Curve {
        source: Source::ImpulseResponse,
        points: points.collect(),
        sample_rate: Some(rate),
    })
}

/// The samples of a mono file, and its sample rate.
fn wave(bytes: &[u8]) -> Result<(Vec<f64>, f64), String> {
    let damaged = || "This sound file is damaged.".to_string();
    let number = |b: &[u8], at: usize, len: usize| -> Option<u64> {
        let field = b.get(at..at + len)?;
        Some(field.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
    };
    if bytes.get(8..12) != Some(b"WAVE") {
        return Err(damaged());
    }
    let (mut at, mut format) = (12, None);
    while let Some(len) = number(bytes, at + 4, 4) {
        let (id, start) = (&bytes[at..at + 4], at + 8);
        // a writer that was interrupted may leave a length that is too long
        let end = start.saturating_add(len as usize).min(bytes.len());
        let chunk = &bytes[start..end];
        if id == b"fmt " {
            let field = |at, len| number(chunk, at, len).ok_or_else(damaged);
            let mut tag = field(0, 2)?;
            if tag == 0xFFFE {
                // the real one begins the long identifier of the format
                tag = field(24, 2)?;
            }
            format = Some((tag, field(2, 2)?, field(4, 4)? as f64, field(14, 2)?));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = format.ok_or_else(damaged)?;
            if channels != 1 {
                return Err(
                    "This sound file has more than one channel. Impulse responses of Tone Trace \
                     have one."
                        .into(),
                );
            }
            if !(8_000.0..=768_000.0).contains(&rate) {
                return Err(damaged());
            }
            let size = (bits / 8).max(1) as usize;
            let decode = |b: &[u8]| -> Option<f64> {
                Some(match (tag, bits) {
                    (3, 32) => f64::from(f32::from_le_bytes(b.try_into().ok()?)),
                    (3, 64) => f64::from_le_bytes(b.try_into().ok()?),
                    (1, 16 | 24 | 32) => {
                        // moved to the top of 64 bits, the sign is in its place
                        let top = number(b, 0, size)? << (64 - bits);
                        top as i64 as f64 / 2f64.powi(63)
                    }
                    _ => return None,
                })
            };
            let samples: Option<Vec<f64>> = chunk.chunks_exact(size).map(decode).collect();
            let samples = samples.ok_or("This kind of sound file is not supported.")?;
            return Ok((samples, rate));
        }
        at = end + (len & 1) as usize;
    }
    Err(damaged())
}
