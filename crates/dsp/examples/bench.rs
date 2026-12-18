// SPDX-License-Identifier: AGPL-3.0-only
//! The same workloads as `harness bench` in `tools/reference-harness`.
//! `cargo run --release --example bench`, with `RUSTFLAGS=-Ctarget-cpu=native` to compare.

use std::hint::black_box;
use std::time::Instant;
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Realization, Slope, StateVariable};
use tonal_alloy_dsp::{ParametricFilter, Smoothing};

const BLOCK: usize = 512;
const BLOCKS: usize = 2000;

fn bench<R: Realization>(name: &str, spec: FilterSpec, bands: usize, ramp: bool) {
    let mut filters: Vec<_> = (0..bands)
        .map(|i| {
            let frequency_hz = spec.frequency_hz * (1.0 + 0.05 * i as f64);
            ParametricFilter::<R>::new(
                FilterSpec {
                    frequency_hz,
                    ..spec
                },
                48_000.0,
                Smoothing::REFERENCE,
            )
        })
        .collect();
    let mut seed = 1u64;
    let source: Vec<f64> = (0..BLOCK)
        .map(|_| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 0.2
        })
        .collect();
    let (mut l, mut r) = (source.clone(), source.clone());
    let best = (0..7)
        .map(|_| {
            let start = Instant::now();
            for b in 0..BLOCKS {
                l.copy_from_slice(&source);
                r.copy_from_slice(&source);
                for f in &mut filters {
                    if ramp {
                        let q = if b % 2 == 1 { 1.0 } else { 2.0 };
                        f.move_to(FilterSpec { q, ..*f.spec() });
                    }
                    f.process(&mut [&mut l, &mut r]);
                }
                black_box((&l, &r));
            }
            start.elapsed().as_secs_f64() * 1e9 / (BLOCK * BLOCKS) as f64
        })
        .fold(f64::MAX, f64::min);
    println!("{name:28} {best:9.2} ns/frame");
}

fn main() {
    let peak = FilterSpec {
        frequency_hz: 500.0,
        gain_db: 6.0,
        q: 1.0,
        ..FilterSpec::default()
    };
    let hp = FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db96,
        frequency_hz: 80.0,
        ..FilterSpec::default()
    };
    bench::<DirectForm>("df peak12 x1", peak, 1, false);
    bench::<DirectForm>("df peak12 x24", peak, 24, false);
    bench::<StateVariable>("svf peak12 x24", peak, 24, false);
    bench::<DirectForm>("df highpass96 x1", hp, 1, false);
    bench::<StateVariable>("svf highpass96 x1", hp, 1, false);
    bench::<DirectForm>("df peak12 x24 Q-ramp", peak, 24, true);
}
