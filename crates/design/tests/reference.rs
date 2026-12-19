// SPDX-License-Identifier: AGPL-3.0-only
//! The design against ZL Equalizer 2 at the pinned commit. `tools/reference-harness` writes
//! the golden file by calling the unmodified upstream code.

use std::f64::consts::PI;
use tonal_alloy_design::{
    AnalogSection, Cascade, DirectForm, FilterSpec, FilterType, Response, Slope, StateVariable,
    design, design_factors, design_parallel, design_prototype,
};

struct Case {
    spec: FilterSpec,
    sample_rate: f64,
    direct: Vec<[f64; 5]>,
    state_variable: Vec<[f64; 5]>,
    ideal: Vec<[f64; 5]>,
}

fn kind(name: &str) -> FilterType {
    match name {
        "peak" => FilterType::Peak,
        "low_shelf" => FilterType::LowShelf,
        "low_pass" => FilterType::LowPass,
        "high_shelf" => FilterType::HighShelf,
        "high_pass" => FilterType::HighPass,
        "notch" => FilterType::Notch,
        "band_pass" => FilterType::BandPass,
        "tilt_shelf" => FilterType::TiltShelf,
        "flat_tilt" => FilterType::FlatTilt,
        "all_pass" => FilterType::AllPass,
        "flat_gain" => FilterType::FlatGain,
        other => panic!("unknown type {other}"),
    }
}

fn sections(line: &str, tag: &str) -> Vec<[f64; 5]> {
    let mut words = line.split(' ');
    assert_eq!(words.next(), Some(tag));
    let count: usize = words.next().unwrap().parse().unwrap();
    let values: Vec<f64> = words.map(|w| w.parse().unwrap()).collect();
    assert_eq!(values.len(), 5 * count);
    values.chunks(5).map(|c| c.try_into().unwrap()).collect()
}

/// The filter and the sample rate of a case.
fn described(line: &str) -> (FilterSpec, f64) {
    let w: Vec<&str> = line.split(' ').collect();
    let order: usize = w[2].parse().unwrap();
    let number = |i: usize| w[i].parse::<f64>().unwrap();
    let spec = FilterSpec {
        kind: kind(w[1]),
        slope: *Slope::ALL.iter().find(|s| s.order() == order).unwrap(),
        frequency_hz: number(4),
        gain_db: number(5),
        q: number(6),
        ..FilterSpec::default()
    };
    (spec, number(3))
}

fn cases() -> Vec<Case> {
    let text = include_str!("golden/coefficients.txt");
    let lines: Vec<&str> = text.lines().collect();
    lines
        .chunks(4)
        .map(|c| {
            let (spec, sample_rate) = described(c[0]);
            Case {
                spec,
                sample_rate,
                direct: sections(c[1], "df"),
                state_variable: sections(c[2], "svf"),
                ideal: sections(c[3], "ideal"),
            }
        })
        .collect()
}

/// Largest difference of two sections, relative to the largest coefficient of the pair.
fn distance(a: &[[f64; 5]], b: &[[f64; 5]]) -> f64 {
    assert_eq!(a.len(), b.len());
    let mut worst = 0.0f64;
    for (a, b) in a.iter().zip(b) {
        let scale = b.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        for (a, b) in a.iter().zip(b) {
            worst = worst.max((a - b).abs() / scale);
        }
    }
    worst
}

/// Both sides do the same few dozen rounded operations in another order, and take `exp2`,
/// `log2` and `cos` from different libraries. The worst case measured is 8 ulp; 64 leaves
/// room for another platform's library.
const TOLERANCE: f64 = 64.0 * f64::EPSILON;

#[test]
fn the_golden_file_covers_every_type_and_slope() {
    let cases = cases();
    for kind in FilterType::ALL {
        for slope in Slope::ALL {
            let expected = if kind.has_slope() {
                slope >= kind.min_slope()
            } else {
                slope == Slope::Db12
            };
            let found = cases
                .iter()
                .any(|c| c.spec.kind == kind && c.spec.slope == slope);
            assert_eq!(found, expected, "{kind:?} {slope:?}");
        }
    }
}

#[test]
fn digital_sections_match_the_reference() {
    let mut worst = 0.0f64;
    for case in cases() {
        let direct: Cascade<DirectForm> = design(&case.spec, case.sample_rate);
        let svf: Cascade<StateVariable> = design(&case.spec, case.sample_rate);
        let direct: Vec<_> = direct.sections().iter().map(|s| s.0).collect();
        let svf: Vec<_> = svf.sections().iter().map(|s| s.0).collect();
        // upstream stores a first-order state variable section as [c0, 0, c1, c2, 0], as here
        for (ours, theirs) in [(&direct, &case.direct), (&svf, &case.state_variable)] {
            let d = distance(ours, theirs);
            worst = worst.max(d);
            assert!(
                d < TOLERANCE,
                "{:?} at {} Hz: {d:e}\nours   {ours:?}\ntheirs {theirs:?}",
                case.spec,
                case.sample_rate
            );
        }
    }
    println!("worst relative difference {worst:e}");
}

#[test]
fn parallel_sections_match_the_reference() {
    let text = include_str!("golden/parallel.txt");
    let lines: Vec<&str> = text.lines().collect();
    let mut worst = 0.0f64;
    for case in lines.chunks(2) {
        let (spec, sample_rate) = described(case[0]);
        assert!(spec.has_parallel_form(), "{spec:?}");
        let ours: Cascade<DirectForm> = design_parallel(&spec, sample_rate);
        let ours: Vec<_> = ours.sections().iter().map(|s| s.0).collect();
        let d = distance(&ours, &sections(case[1], "df"));
        worst = worst.max(d);
        assert!(d < TOLERANCE, "{spec:?} at {sample_rate} Hz: {d:e}");
    }
    println!("worst relative difference {worst:e}");
}

/// Only the responses: our sections are arranged in another way.
#[test]
fn partial_passes_match_the_reference() {
    let text = include_str!("golden/partial.txt");
    let lines: Vec<&str> = text.lines().collect();
    let mut worst = 0.0f64;
    for case in lines.chunks(2) {
        let (spec, sample_rate) = described(case[0]);
        // the strength is where others have the gain
        let spec = FilterSpec {
            strength: spec.gain_db,
            gain_db: 0.0,
            ..spec
        };
        let numbers: Vec<f64> = case[1]
            .split(' ')
            .skip(1)
            .map(|w| w.parse().unwrap())
            .collect();
        let direct: Cascade<DirectForm> = design(&spec, sample_rate);
        let svf: Cascade<StateVariable> = design(&spec, sample_rate);
        for (i, h) in numbers.chunks(2).enumerate() {
            let w = PI * 2f64.powf(-0.5 * (30 - i as i32) as f64 - 0.01);
            for ours in [direct.response(w), svf.response(w)] {
                let off = (ours.re - h[0]).hypot(ours.im - h[1]) / h[0].hypot(h[1]).max(1e-9);
                worst = worst.max(off);
            }
        }
    }
    println!("worst relative difference {worst:e}");
    // measured 7.5e-8: the direct form loses digits where the poles are close to DC
    assert!(worst < 3e-7, "{worst:e}");
}

#[test]
fn prototypes_match_the_reference() {
    for case in cases() {
        if case.spec.kind == FilterType::FlatGain {
            continue; // a constant, stored in another form upstream
        }
        let ours: Vec<[f64; 5]> = design_prototype(&case.spec, case.sample_rate)
            .sections()
            .iter()
            .map(|s| match *s {
                AnalogSection::First { a0, b1, b0 } => [a0, 0.0, b1, b0, 0.0],
                AnalogSection::Second { a1, a0, b2, b1, b0 } => [a1, a0, b2, b1, b0],
            })
            .collect();
        if ours.len() == 1
            && case.ideal.len() == 1
            && case.spec.kind == FilterType::Peak
            && case.spec.slope > Slope::Db12
        {
            continue; // both edges out of range: a constant again
        }
        let d = distance(&ours, &case.ideal);
        assert!(d < TOLERANCE, "{:?}: {d:e}", case.spec);
    }
}

/// Compared with the state variable form, which keeps more digits near DC than the direct one.
#[test]
fn the_power_is_that_of_the_response() {
    for case in cases() {
        let svf: Cascade<StateVariable> = design(&case.spec, case.sample_rate);
        let factors = design_factors(&case.spec, case.sample_rate);
        for i in 1..40 {
            let w = PI * f64::from(i) / 40.0;
            let sine = (0.5 * w).sin().powi(2);
            let power: f64 = factors.sections().iter().map(|s| s.power(sine)).product();
            let want = svf.response(w).norm_sqr();
            let error = (power - want).abs();
            assert!(error < 1e-7 * want.max(1e-12), "{:?} w {w}", case.spec);
        }
    }
}

#[test]
fn both_structures_have_the_same_response() {
    for case in cases() {
        let direct: Cascade<DirectForm> = design(&case.spec, case.sample_rate);
        let svf: Cascade<StateVariable> = design(&case.spec, case.sample_rate);
        for i in 1..40 {
            let w = PI * f64::from(i) / 40.0;
            let (a, b) = (direct.response(w), svf.response(w));
            let error = (a - b).norm_sqr().sqrt();
            let scale = b.norm_sqr().sqrt().max(1e-6);
            assert!(error < 1e-7 * scale, "{:?} w {w}: {error:e}", case.spec);
        }
    }
}
