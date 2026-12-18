// SPDX-License-Identifier: AGPL-3.0-only
//! Largest deviation from the analog prototype, for this design and for the bilinear transform
//! (what the common "cookbook" biquads do). `cargo run --release --example accuracy`

use std::f64::consts::{PI, TAU};
use tonal_alloy_design::{
    Cascade, FilterSpec, FilterType, Response, StateVariable, design, design_prototype,
};

/// The response of the prewarped bilinear transform of the prototype, which is the prototype
/// itself seen through `2 tan(w / 2)`.
fn bilinear(spec: &FilterSpec, fs: f64, w: f64) -> f64 {
    let warped = FilterSpec {
        frequency_hz: fs / PI * (PI * spec.frequency_hz / fs).tan(),
        ..*spec
    };
    design_prototype(&warped, fs)
        .response(2.0 * (0.5 * w).tan())
        .db()
}

fn main() {
    println!("largest error in dB where the prototype is above -60 dB; Q 1, gain 12 dB, 12 dB/oct");
    println!(
        "{:10} {:>7} {:>6} | {:>9} {:>9} | {:>9} {:>9}",
        "type", "rate", "freq", "to 20k", "bilinear", "to Nyq.", "bilinear"
    );
    for kind in [
        FilterType::Peak,
        FilterType::LowShelf,
        FilterType::HighShelf,
        FilterType::LowPass,
        FilterType::HighPass,
        FilterType::BandPass,
    ] {
        for (fs, freqs) in [
            (48_000.0, &[1000.0, 5000.0, 10_000.0, 16_000.0][..]),
            (96_000.0, &[16_000.0][..]),
        ] {
            for &frequency_hz in freqs {
                let spec = FilterSpec {
                    kind,
                    frequency_hz,
                    gain_db: 12.0,
                    q: 1.0,
                    ..FilterSpec::default()
                };
                let ours: Cascade<StateVariable> = design(&spec, fs);
                let analog = design_prototype(&spec, fs);
                let mut worst = [[0.0f64; 2]; 2];
                for i in 1..2000 {
                    let w = PI * f64::from(i) / 2000.0;
                    let want = analog.response(w).db();
                    if want < -60.0 {
                        continue;
                    }
                    let errors = [
                        (ours.response(w).db() - want).abs(),
                        (bilinear(&spec, fs, w) - want).abs(),
                    ];
                    for (k, e) in errors.into_iter().enumerate() {
                        worst[1][k] = worst[1][k].max(e);
                        if w * fs / TAU <= 20_000.0 {
                            worst[0][k] = worst[0][k].max(e);
                        }
                    }
                }
                println!(
                    "{:10} {fs:7} {frequency_hz:6} | {:9.3} {:9.2} | {:9.3} {:9.2}",
                    format!("{kind:?}"),
                    worst[0][0],
                    worst[0][1],
                    worst[1][0],
                    worst[1][1]
                );
            }
        }
    }
}
