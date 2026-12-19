// SPDX-License-Identifier: AGPL-3.0-only
//! Null tests against ZL Equalizer 2 at the pinned commit: the same noise through the
//! unmodified upstream filters (`tools/reference-harness`) and through ours, at rest and while
//! gain, frequency and Q move.

use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Realization, Slope, StateVariable};
use tonal_alloy_dsp::{ParametricFilter, Smoothing};

fn kind(name: &str) -> FilterType {
    match name {
        "peak" => FilterType::Peak,
        "low_shelf" => FilterType::LowShelf,
        "low_pass" => FilterType::LowPass,
        "high_shelf" => FilterType::HighShelf,
        "high_pass" => FilterType::HighPass,
        "notch" => FilterType::Notch,
        "band_pass" => FilterType::BandPass,
        "flat_tilt" => FilterType::FlatTilt,
        "all_pass" => FilterType::AllPass,
        "flat_gain" => FilterType::FlatGain,
        other => panic!("unknown type {other}"),
    }
}

fn samples(line: &str, tag: &str) -> Vec<f64> {
    let mut words = line.split(' ');
    assert_eq!(words.next(), Some(tag));
    words.map(|w| w.parse().unwrap()).collect()
}

fn run<R: Realization>(from: FilterSpec, to: FilterSpec, input: &[f64]) -> Vec<f64> {
    let mut filter = ParametricFilter::<R>::new(from, 48_000.0, Smoothing::REFERENCE);
    let mut out = input.to_vec();
    let (before, after) = out.split_at_mut(256);
    filter.process(&mut [before]);
    filter.move_to(to);
    filter.process(&mut [after]);
    out
}

#[test]
fn audio_nulls_against_the_reference() {
    let text = include_str!("golden/audio.txt");
    let lines: Vec<&str> = text.lines().collect();
    for case in lines.chunks(4) {
        let w: Vec<&str> = case[0].split(' ').collect();
        let order: usize = w[3].parse().unwrap();
        let spec = |i: usize| FilterSpec {
            kind: kind(w[2]),
            slope: *Slope::ALL.iter().find(|s| s.order() == order).unwrap(),
            frequency_hz: w[i].parse().unwrap(),
            gain_db: w[i + 1].parse().unwrap(),
            q: w[i + 2].parse().unwrap(),
            strength: 1.0,
        };
        let (from, to) = (spec(4), spec(7));
        let input = samples(case[1], "in");
        for (name, ours, theirs) in [
            (
                "direct",
                run::<DirectForm>(from, to, &input),
                samples(case[2], "df"),
            ),
            (
                "state variable",
                run::<StateVariable>(from, to, &input),
                samples(case[3], "svf"),
            ),
        ] {
            let peak = theirs.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let residue = ours
                .iter()
                .zip(&theirs)
                .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
            let db = 20.0 * (residue / peak).log10();
            println!("{:8} {:10} {order:2} {name:15} {db:8.1} dB", w[1], w[2]);
            // the worst case measured is -272 dB, the rounding of double precision;
            // 24-bit audio ends at -144 dB
            assert!(db < -250.0, "{} {name}: {db} dB", case[0]);
        }
    }
}
