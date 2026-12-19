// SPDX-License-Identifier: AGPL-3.0-only
//! How loud a click each change makes, for the reference and for us, and how that depends on
//! the smoothing time. A 100 Hz sine at -6 dBFS passes while the change happens; the figure is
//! the peak above 4 kHz. `cargo run --release --example transitions [reference-recordings]`

use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Realization, Slope, StateVariable};
use tonal_alloy_dsp::{Band, BandState, ParametricFilter, Path, Smoothing};

const FS: f64 = 48_000.0;

fn click_db(signal: &[f64]) -> f64 {
    let s = FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db96,
        frequency_hz: 4000.0,
        ..FilterSpec::default()
    };
    let mut x = signal.to_vec();
    ParametricFilter::<StateVariable>::new(s, FS, Smoothing::default()).process(&mut [&mut x]);
    20.0 * x[9500..]
        .iter()
        .fold(1e-20f64, |m, v| m.max(v.abs()))
        .log10()
}

fn ours<R: Realization>(from: FilterSpec, to: Option<FilterSpec>, smoothing: Smoothing) -> f64 {
    let mut x: Vec<f64> = (0..19_200)
        .map(|i| 0.5 * (TAU * 100.0 * f64::from(i + 100) / FS).sin())
        .collect();
    let mut band = Band::<R>::new(from, FS, smoothing);
    band.set_state(BandState::On);
    let (a, b) = x.split_at_mut(9600);
    band.process(&mut [a]);
    match to {
        Some(to) => band.set_spec(to),
        None => band.set_state(BandState::Bypassed),
    }
    band.process(&mut [b]);
    click_db(&x)
}

fn main() {
    let dir = std::env::args().nth(1);
    let recorded = |name: &str| -> String {
        let Some(bytes) = dir
            .as_ref()
            .and_then(|d| std::fs::read(format!("{d}/{name}.f64")).ok())
        else {
            return "-".into();
        };
        let x: Vec<f64> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| f64::from_le_bytes(*b))
            .collect();
        format!("{:.1}", click_db(&x))
    };
    let s = |kind, slope, frequency_hz, gain_db, q| FilterSpec {
        kind,
        slope,
        frequency_hz,
        gain_db,
        q,
        strength: 1.0,
    };
    use FilterType::{LowShelf, Peak};
    use Slope::{Db12, Db24};
    let peak = s(Peak, Db12, 100.0, 12.0, 1.0);
    let cases = [
        ("type", peak, Some(s(LowShelf, Db12, 100.0, 12.0, 1.0))),
        (
            "slope",
            s(LowShelf, Db12, 200.0, 12.0, FRAC_1_SQRT_2),
            Some(s(LowShelf, Db24, 200.0, 12.0, FRAC_1_SQRT_2)),
        ),
        ("gain", s(Peak, Db12, 100.0, 0.0, 1.0), Some(peak)),
        ("freq", peak, Some(s(Peak, Db12, 1000.0, 12.0, 1.0))),
        (
            "q",
            s(Peak, Db12, 150.0, 12.0, 0.5),
            Some(s(Peak, Db12, 150.0, 12.0, 8.0)),
        ),
        ("bypass", peak, None),
    ];
    let reference = Smoothing::REFERENCE;
    println!("click above 4 kHz, dBFS   (DF: direct form, SV: state variable)");
    println!(
        "{:14} {:>8} {:>8} | {:>8} {:>8} | {:>8} {:>8}",
        "change", "ref DF", "ref SV", "same, DF", "same, SV", "ours DF", "ours SV"
    );
    for (name, from, to) in cases {
        println!(
            "{name:14} {:>8} {:>8} | {:8.1} {:8.1} | {:8.1} {:8.1}",
            recorded(&format!("{name}_df")),
            recorded(&format!("{name}_svf")),
            ours::<DirectForm>(from, to, reference),
            ours::<StateVariable>(from, to, reference),
            ours::<DirectForm>(from, to, Smoothing::default()),
            ours::<StateVariable>(from, to, Smoothing::default()),
        );
    }
    println!(
        "{:14} {:>8} {:>8}   (reference, frequency change while dynamics are on)",
        "freq, dynamic",
        recorded("freq_dynamic_df"),
        recorded("freq_dynamic_svf")
    );
    for path in [Path::Linear, Path::Rounded] {
        let reference = Smoothing { path, ..reference };
        println!("\nby time, {path:?} path, state variable / direct");
        println!(
            "{:>6} {:>16} {:>16} {:>16} {:>16}",
            "ms", "gain", "q", "octave", "fade (bypass)"
        );
        for ms in [1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 50.0] {
            let t = ms / 1000.0;
            let at = |i: usize, smoothing: Smoothing| {
                let (_, from, to) = cases[i];
                format!(
                    "{:.1}/{:.1}",
                    ours::<StateVariable>(from, to, smoothing),
                    ours::<DirectForm>(from, to, smoothing)
                )
            };
            println!(
                "{ms:6} {:>16} {:>16} {:>16} {:>16}",
                at(
                    2,
                    Smoothing {
                        gain: t,
                        ..reference
                    }
                ),
                at(4, Smoothing { q: t, ..reference }),
                at(
                    3,
                    Smoothing {
                        octave: t,
                        ..reference
                    }
                ),
                at(
                    5,
                    Smoothing {
                        fade: t,
                        ..reference
                    }
                ),
            );
        }
    }
}
