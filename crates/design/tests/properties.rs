// SPDX-License-Identifier: AGPL-3.0-only
//! What every design must satisfy, whatever the reference does.

use std::f64::consts::{PI, TAU};
use tonal_alloy_design::{
    Cascade, DirectForm, FilterSpec, FilterType, Response, Slope, StateVariable, design,
    design_prototype,
};

const RATES: [f64; 7] = [
    8_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0, 384_000.0, 768_000.0,
];

/// Every type and slope over the whole range of every parameter, Nyquist included.
fn every_spec(mut check: impl FnMut(FilterSpec, f64)) {
    for kind in FilterType::ALL {
        for slope in Slope::ALL {
            if slope < kind.min_slope() {
                continue;
            }
            for fs in RATES {
                let nyquist = 0.5 * fs;
                for frequency_hz in [
                    10.0,
                    63.0,
                    1000.0,
                    0.5 * nyquist,
                    0.999 * nyquist,
                    nyquist,
                    1.02 * nyquist,
                    160_000.0,
                ] {
                    for gain_db in [-30.0, -0.01, 0.0, 6.0, 30.0] {
                        for q in [0.025, 0.5, 4.0, 25.0] {
                            let spec = FilterSpec {
                                kind,
                                slope,
                                frequency_hz,
                                gain_db,
                                q,
                                // passes have this instead of a gain
                                strength: (gain_db + 30.0) / 60.0,
                            };
                            check(spec.sanitized(), fs);
                        }
                    }
                }
            }
        }
    }
}

/// Measured: 0.329 dB, at 20 kHz below a low pass of 96 dB per octave at 10 kHz.
const LIMIT_PARTIAL_DB: f64 = 0.35;

/// The strength multiplies the dB of the whole curve.
#[test]
fn a_partial_pass_has_a_part_of_every_db() {
    let mut worst = (0.0f64, String::new());
    for kind in [FilterType::LowPass, FilterType::HighPass] {
        for slope in Slope::ALL {
            for strength in [0.1, 0.5, 0.9] {
                for hz in [30.0, 1000.0, 10_000.0] {
                    let full = FilterSpec {
                        kind,
                        slope,
                        frequency_hz: hz,
                        ..FilterSpec::default()
                    };
                    let part = FilterSpec { strength, ..full };
                    for i in 0..=60 {
                        let at = 20.0 * 1000f64.powf(f64::from(i) / 60.0);
                        let [full, part] =
                            [full, part].map(|s| magnitude_db::<DirectForm>(&s, 48_000.0, at));
                        if full < -120.0 {
                            continue;
                        }
                        let off = (part - strength * full).abs();
                        if off > worst.0 {
                            worst = (off, format!("{kind:?} {slope:?} {strength} {hz} {at}"));
                        }
                    }
                }
            }
        }
    }
    println!("at most {:.3} dB off: {}", worst.0, worst.1);
    assert!(worst.0 < LIMIT_PARTIAL_DB, "{worst:?}");
}

fn magnitude_db<R: tonal_alloy_design::Realization>(spec: &FilterSpec, fs: f64, hz: f64) -> f64 {
    design::<R>(spec, fs).response(TAU * hz / fs).db()
}

#[test]
fn every_section_is_finite_and_stable() {
    every_spec(|spec, fs| {
        let cascade: Cascade<DirectForm> = design(&spec, fs);
        assert!(!cascade.sections().is_empty());
        for s in cascade.sections() {
            let [a1, a2, ..] = s.0;
            assert!(s.0.iter().all(|c| c.is_finite()), "{spec:?} {fs} {s:?}");
            // the stability triangle: both poles inside the unit circle
            assert!(a2.abs() < 1.0 && a1.abs() < 1.0 + a2, "{spec:?} {fs} {s:?}");
        }
        let svf: Cascade<StateVariable> = design(&spec, fs);
        for s in svf.sections() {
            assert!(s.0.iter().all(|c| c.is_finite()), "{spec:?} {fs} {s:?}");
        }
    });
}

#[test]
fn hostile_parameters_still_give_a_filter() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0, 1e300] {
        for kind in FilterType::ALL {
            let spec = FilterSpec {
                kind,
                slope: Slope::Db96,
                frequency_hz: bad,
                gain_db: bad,
                q: bad,
                strength: bad,
            };
            let cascade: Cascade<DirectForm> = design(&spec.sanitized(), 48_000.0);
            assert!(
                cascade
                    .sections()
                    .iter()
                    .all(|s| s.0.iter().all(|c| c.is_finite()))
            );
        }
    }
}

#[test]
fn gain_lands_where_the_definition_says() {
    let fs = 48_000.0;
    let spec = |kind, slope, gain_db| FilterSpec {
        kind,
        slope,
        frequency_hz: 1000.0,
        gain_db,
        ..FilterSpec::default()
    };
    let near = |got: f64, want: f64, by: f64| {
        assert!((got - want).abs() < by, "got {got} dB, wanted {want} dB");
    };
    for slope in Slope::ALL {
        for gain in [-18.0, 12.0] {
            let at = |kind, hz| magnitude_db::<StateVariable>(&spec(kind, slope, gain), fs, hz);
            if slope >= Slope::Db12 {
                near(
                    at(FilterType::Peak, 1000.0),
                    gain,
                    if slope == Slope::Db12 { 0.01 } else { 2.0 },
                );
            }
            near(at(FilterType::LowShelf, 1000.0), gain / 2.0, 0.01);
            near(at(FilterType::LowShelf, 1.0), gain, 0.01);
            near(at(FilterType::HighShelf, 1000.0), gain / 2.0, 0.01);
            near(at(FilterType::HighShelf, 1.0), 0.0, 0.01);
            near(at(FilterType::TiltShelf, 1000.0), 0.0, 0.01);
            near(at(FilterType::TiltShelf, 1.0), -gain / 2.0, 0.01);
        }
        let at = |kind, hz| magnitude_db::<StateVariable>(&spec(kind, slope, 0.0), fs, hz);
        near(at(FilterType::LowPass, 1000.0), -3.01, 0.01);
        near(at(FilterType::HighPass, 1000.0), -3.01, 0.01);
        near(at(FilterType::BandPass, 1000.0), 0.0, 0.01);
    }
    near(
        magnitude_db::<DirectForm>(&spec(FilterType::FlatGain, Slope::Db12, -7.5), fs, 5000.0),
        -7.5,
        1e-9,
    );
}

#[test]
fn the_named_slope_is_the_measured_slope() {
    let fs = 192_000.0;
    for slope in Slope::ALL {
        let spec = FilterSpec {
            kind: FilterType::HighPass,
            slope,
            frequency_hz: 8000.0,
            ..FilterSpec::default()
        };
        // far enough below the cutoff for the asymptote, high enough for the arithmetic
        let at = |hz| magnitude_db::<StateVariable>(&spec, fs, hz);
        let measured = at(1000.0) - at(500.0);
        let named = 6.0206 * slope.order() as f64;
        assert!(
            (measured - named).abs() < 0.1 * slope.order() as f64,
            "{slope:?}: {measured}"
        );
    }
}

#[test]
fn an_all_pass_passes_all_and_a_notch_nulls() {
    for fs in RATES {
        for f in [20.0, 1000.0, 0.3 * fs, 0.49 * fs] {
            for slope in Slope::ALL {
                let spec = FilterSpec {
                    kind: FilterType::AllPass,
                    slope,
                    frequency_hz: f,
                    ..FilterSpec::default()
                };
                let h: Cascade<StateVariable> = design(&spec, fs);
                for i in 1..50 {
                    let db = h.response(PI * f64::from(i) / 50.0).db();
                    assert!(db.abs() < 1e-6, "{spec:?} {fs}: {db}");
                }
            }
            let notch = FilterSpec {
                kind: FilterType::Notch,
                frequency_hz: f,
                q: 2.0,
                ..FilterSpec::default()
            };
            assert!(
                magnitude_db::<StateVariable>(&notch, fs, f) < -120.0,
                "{f} {fs}"
            );
        }
    }
}

/// The bilinear transform of the prototype, prewarped to keep its frequency: the prototype seen
/// through `2 tan(w / 2)`.
fn bilinear_db(spec: &FilterSpec, fs: f64, w: f64) -> f64 {
    let warped = FilterSpec {
        frequency_hz: fs / PI * (PI * spec.frequency_hz / fs).tan(),
        ..*spec
    };
    design_prototype(&warped, fs)
        .response(2.0 * (0.5 * w).tan())
        .db()
}

/// The point of the design. `examples/accuracy.rs` prints the figures behind the limits: at
/// 48 kHz it stays within 0.5 dB of the prototype over the audible range, and over the whole
/// spectrum it is at least twice as close as the bilinear transform.
#[test]
fn the_response_follows_the_prototype() {
    let fs = 48_000.0;
    for kind in [
        FilterType::Peak,
        FilterType::LowShelf,
        FilterType::HighShelf,
    ] {
        for frequency_hz in [1000.0, 5000.0, 10_000.0, 16_000.0] {
            for gain_db in [-12.0, 12.0] {
                let spec = FilterSpec {
                    kind,
                    frequency_hz,
                    gain_db,
                    q: 1.0,
                    ..FilterSpec::default()
                };
                let digital: Cascade<StateVariable> = design(&spec, fs);
                let analog = design_prototype(&spec, fs);
                let (mut worst, mut bilinear) = (0.0f64, 0.0f64);
                for i in 1..240 {
                    let w = PI * f64::from(i) / 240.0;
                    let want = analog.response(w).db();
                    let error = (digital.response(w).db() - want).abs();
                    worst = worst.max(error);
                    bilinear = bilinear.max((bilinear_db(&spec, fs, w) - want).abs());
                    let hz = w * fs / TAU;
                    assert!(
                        hz > 20_000.0 || error < 0.5,
                        "{spec:?} at {hz} Hz: {error} dB"
                    );
                }
                assert!(
                    worst < 0.5 * bilinear,
                    "{spec:?}: {worst} against {bilinear}"
                );
            }
        }
    }
}

#[test]
fn group_delay_agrees_with_a_known_case() {
    // a first-order all pass with pole p delays DC by (1 + p) / (1 - p) samples
    let spec = FilterSpec {
        kind: FilterType::AllPass,
        slope: Slope::Db6,
        frequency_hz: 1000.0,
        ..FilterSpec::default()
    };
    let h: Cascade<DirectForm> = design(&spec, 48_000.0);
    let p = -h.sections()[0].0[0];
    let expected = (1.0 + p) / (1.0 - p);
    assert!((h.group_delay(1e-3) / expected - 1.0).abs() < 1e-3);
}
