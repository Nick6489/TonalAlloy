// SPDX-License-Identifier: AGPL-3.0-only
//! Files that Tone Trace 1.3 and the coming version 2 wrote, and files that are none of its curves.

use std::f64::consts::TAU;
use tonal_alloy_curve::{Curve, Source, choices, fits, read};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Response, design};

const MODEL: &[u8] = include_bytes!("files/voice.ttm");
const IMPULSE: &[u8] = include_bytes!("files/voice-48000.wav");
/// The same model with edits: a strength of 70 %, a sharpness of 1.2, a gain of -1.5 dB, a range from
/// 40 Hz to 16 kHz, and two bands moved. Then what Tone Trace makes of exactly that.
const EDITED: &[u8] = include_bytes!("files/edited.ttm");
const EDITED_IMPULSE: &[u8] = include_bytes!("files/edited-48000.wav");

/// Measured: 0.40 dB. The points of the two are up to half of 1/36 octave apart.
const EDITED_LIMIT_DB: f64 = 0.45;

fn at(curve: &Curve, hz: f64) -> f64 {
    let near = |a: &&(f64, f64), b: &&(f64, f64)| {
        let far = |p: &(f64, f64)| (p.0 / hz).ln().abs();
        far(a).total_cmp(&far(b))
    };
    curve.points.iter().min_by(near).unwrap().1
}

/// The same curve, once as it was learned and once as it sounds.
#[test]
fn both_kinds_of_files_hold_the_same_curve() {
    let (model, impulse) = (read(MODEL).unwrap(), read(IMPULSE).unwrap());
    assert_eq!((model.source, model.points.len()), (Source::Model, 300));
    assert_eq!(impulse.source, Source::ImpulseResponse);
    assert_eq!(impulse.sample_rate, Some(48_000.0));
    for hz in [100.0, 300.0, 1000.0, 3000.0, 8000.0, 15_000.0] {
        let (a, b) = (at(&model, hz), at(&impulse, hz));
        assert!((a - b).abs() < 0.4, "{hz} Hz: {a} and {b}");
    }
}

#[test]
fn a_model_with_edits_holds_what_is_heard() {
    let (model, impulse) = (read(EDITED).unwrap(), read(EDITED_IMPULSE).unwrap());
    assert_eq!((model.source, model.points.len()), (Source::Finished, 361));
    let mut worst = (0.0f64, 0.0);
    for (hz, db) in &model.points {
        let off = (db - at(&impulse, *hz)).abs();
        if off > worst.0 {
            worst = (off, *hz);
        }
    }
    assert!(worst.0 < EDITED_LIMIT_DB, "{worst:?}");
    // and that is something else than what was learned
    let learned = read(MODEL).unwrap();
    assert!((at(&model, 30.0) - at(&learned, 30.0)).abs() > 1.0);
}

#[test]
fn bands_come_as_close_as_they_say() {
    // the edited one breaks off at 16 kHz in one step, which 8 bands miss by 2.14 dB
    // and 4 bands need one of 11.3 dB for
    for (file, largest_db, typical_db, most_db) in [
        (MODEL, 1.1, 0.35, 10.0),
        (IMPULSE, 1.1, 0.35, 10.0),
        (EDITED, 2.3, 0.45, 12.0),
    ] {
        let curve = read(file).unwrap();
        let all = fits(&curve, 24);
        assert!(all.is_sorted_by(|a, b| a.typical_db > b.typical_db));
        let some = choices(all);
        let counts: Vec<_> = some.iter().map(|f| f.bands.len()).collect();
        assert!(counts.is_sorted() && counts.len() >= 5 && counts[counts.len() - 1] <= 24);
        for fit in &some {
            let filters: Vec<_> = fit
                .bands
                .iter()
                .map(|b| design::<DirectForm>(&b.sanitized(), 48_000.0))
                .collect();
            for (hz, want) in &curve.points {
                if (25.0..19_000.0).contains(hz) {
                    let got: f64 = filters
                        .iter()
                        .map(|f| f.response(TAU * hz / 48_000.0).db())
                        .sum();
                    assert!((got - want).abs() < fit.largest_db + 1e-9, "{hz} Hz");
                }
            }
            // low to high, after the overall gain
            assert!(
                fit.bands
                    .is_sorted_by_key(|b| if b.kind == FilterType::FlatGain {
                        0
                    } else {
                        (b.frequency_hz * 1e3) as u64
                    })
            );
        }
        let eight = some.iter().find(|f| f.bands.len() == 8).unwrap();
        assert!(eight.largest_db < largest_db && eight.typical_db < typical_db);
        // no band works hard against another
        let is_gentle = |b: &FilterSpec| b.gain_db.abs() < most_db;
        assert!(some.iter().all(|f| f.bands.iter().all(is_gentle)));
    }
}

fn model(points: &[(f64, f64)]) -> String {
    let mut text = format!(
        "ToneTraceModel 1\nmode voice\nrange 10 20000\nresolution 30\nnodes {}\n",
        points.len()
    );
    for (hz, db) in points {
        text += &format!("{hz} {db} 1\n");
    }
    text
}

#[test]
fn a_curve_of_one_bell_is_one_bell() {
    let bell = FilterSpec {
        frequency_hz: 2000.0,
        gain_db: -6.0,
        q: 2.0,
        ..FilterSpec::default()
    };
    let filter = design::<DirectForm>(&bell, 48_000.0);
    let points: Vec<_> = (0..=400)
        .map(|i| {
            let hz = 10.0 * 2000f64.powf(f64::from(i) / 400.0);
            (hz, filter.response(TAU * hz / 48_000.0).db())
        })
        .collect();
    let all = fits(&read(model(&points).as_bytes()).unwrap(), 24);
    let best = all.last().unwrap();
    assert!(best.largest_db < 0.25);
    let found = best.bands.iter().find(|b| b.gain_db < -5.0).unwrap();
    assert!((found.frequency_hz - 2000.0).abs() < 20.0, "{found:?}");
    assert!((found.q - 2.0).abs() < 0.2, "{found:?}");
}

#[test]
fn a_flat_curve_needs_no_bands_and_a_level_needs_one() {
    let flat = read(model(&[(20.0, 0.0), (20_000.0, 0.0)]).as_bytes()).unwrap();
    assert!(fits(&flat, 24).is_empty());
    let level = read(model(&[(20.0, 3.0), (20_000.0, 3.0)]).as_bytes()).unwrap();
    let all = fits(&level, 24);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].bands.len(), 1);
    let band = all[0].bands[0];
    assert_eq!((band.kind, band.gain_db), (FilterType::FlatGain, 3.0));
}

#[test]
fn there_are_never_more_bands_than_asked_for() {
    let curve = read(MODEL).unwrap();
    for most in [0, 1, 2, 5] {
        assert!(fits(&curve, most).iter().all(|f| f.bands.len() <= most));
    }
}

#[test]
fn other_files_are_refused_with_a_reason() {
    let good = String::from_utf8(MODEL.to_vec()).unwrap();
    let edited = String::from_utf8(EDITED.to_vec()).unwrap();
    // sections of later versions are skipped
    let later = edited.replacen(
        "section curve",
        "section news 1\nhello world\nsection curve",
        1,
    );
    assert_eq!(read(later.as_bytes()), read(EDITED));
    let recording = {
        // the same file with its peak in the middle
        let mut wave = IMPULSE.to_vec();
        let middle = wave.len() - wave.len() % 4 - 4000;
        wave[middle..middle + 4].copy_from_slice(&50f32.to_le_bytes());
        wave
    };
    let cut = IMPULSE[..30].to_vec();
    for (bytes, part) in [
        (b"hello".to_vec(), "not a correction curve"),
        (vec![0xFF, 0xFE, 1], "not a correction curve"),
        (b"".to_vec(), "not a correction curve"),
        (
            b"ToneTraceSpectrum 1\n...".to_vec(),
            "spectrum of a recording",
        ),
        (
            b"20,1.5\n25,1.25\n30,0\n".to_vec(),
            "spectrum of a recording",
        ),
        (good.replacen("Model 1", "Model 3", 1).into(), "newer"),
        (
            good.replacen("Model 1", "Model 2", 1).into(),
            "finished curve",
        ),
        (edited.replacen("Model 2", "Model 1", 1).into(), "damaged"),
        (
            edited.replacen("curve 361", "curve 362", 1).into(),
            "damaged",
        ),
        (
            edited.replacen("curve 361", "curve 360", 1).into(),
            "damaged",
        ),
        (
            edited.replacen("settings 7", "settings 999", 1).into(),
            "damaged",
        ),
        (good.replacen("nodes 300", "nodes 301", 1).into(), "damaged"),
        (
            good.replacen("resolution", "revolution", 1).into(),
            "damaged",
        ),
        (model(&[(50.0, 1.0), (40.0, 1.0)]).into(), "damaged"),
        (model(&[(50.0, 1.0), (60.0, 99.0)]).into(), "damaged"),
        (model(&[(50.0, 1.0), (60.0, f64::NAN)]).into(), "damaged"),
        (b"ToneTraceModel".to_vec(), "damaged"),
        (recording, "recording"),
        (cut, "damaged"),
        (b"RIFF".to_vec(), "damaged"),
    ] {
        let problem = read(&bytes).unwrap_err();
        assert!(problem.contains(part), "{problem} instead of {part}");
    }
}
