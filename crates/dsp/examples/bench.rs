// SPDX-License-Identifier: AGPL-3.0-only
//! The same workloads as `harness bench` in `tools/reference-harness`.
//! `cargo run --release --example bench`, with `RUSTFLAGS=-Ctarget-cpu=native` to compare.

use std::hint::black_box;
use std::time::Instant;
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Realization, Slope, StateVariable};
use tonal_alloy_dsp::{
    BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, LinearPhase, ParametricFilter,
    Smoothing, Spectral, Threshold,
};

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

/// Dynamic bands whose gain moves all the time, or rests because the signal stays quiet.
fn bench_dynamic(
    name: &str,
    slope: Slope,
    bands: usize,
    threshold_db: f64,
    is_relative: bool,
    is_parallel: bool,
) {
    let mut eq = Equalizer::<DirectForm>::new(48_000.0, Smoothing::default());
    eq.set_parallel(is_parallel);
    for i in 0..bands {
        let spec = FilterSpec {
            slope,
            frequency_hz: 300.0 * (1.0 + 0.3 * i as f64),
            gain_db: 3.0,
            q: 1.0,
            ..FilterSpec::default()
        };
        let dynamics = Dynamics {
            state: DynamicsState::On,
            target_db: -6.0,
            threshold: Threshold::Manual(threshold_db),
            is_relative,
            filter: FilterSpec {
                kind: FilterType::BandPass,
                slope: Slope::Db12,
                ..spec
            },
            ..Dynamics::default()
        };
        eq.set_band(i, spec, BandState::On, ChannelMode::Stereo);
        eq.set_dynamics(i, dynamics);
    }
    eq.settle();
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
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..BLOCKS / 4 {
                l.copy_from_slice(&source);
                r.copy_from_slice(&source);
                eq.process(&mut [&mut l, &mut r]);
                black_box((&l, &r));
            }
            start.elapsed().as_secs_f64() * 1e9 / (BLOCK * BLOCKS / 4) as f64
        })
        .fold(f64::MAX, f64::min);
    println!("{name:28} {best:9.2} ns/frame");
}

/// Static bands in linear phase: on average, and the longest block of 64 frames. One band moves in
/// the second round.
fn bench_linear(name: &str, half: usize) {
    for moves in [false, true] {
        let linear = Box::new(LinearPhase::new(half, 48_000.0));
        let mut eq = Equalizer::<DirectForm>::new(48_000.0, Smoothing::default())
            .with_linear_phase(Some(linear));
        let spec = |i: usize| FilterSpec {
            frequency_hz: 300.0 * (1.0 + 0.3 * i as f64),
            gain_db: 3.0,
            slope: if i == 0 { Slope::Db96 } else { Slope::Db12 },
            ..FilterSpec::default()
        };
        for i in 0..24 {
            let mode = if i % 2 == 0 {
                ChannelMode::Stereo
            } else {
                ChannelMode::Side
            };
            eq.set_band(i, spec(i), BandState::On, mode);
        }
        eq.settle();
        let (mut l, mut r) = ([0.01; 64], [0.02; 64]);
        let mut times: Vec<f64> = (0..20_000)
            .map(|n| {
                if moves {
                    let gain_db = f64::from(n % 100) * 0.1;
                    let spec = FilterSpec { gain_db, ..spec(0) };
                    eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
                }
                let start = Instant::now();
                eq.process(&mut [&mut l, &mut r]);
                start.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        black_box((&l, &r));
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        times.sort_by(f64::total_cmp);
        // the few longest are the system's
        let long = times[times.len() - 40];
        let what = if moves { "moving" } else { "at rest" };
        println!(
            "{name:28} {:9.2} ns/frame, longest block {long:.0} of 1333 µs, {what}",
            mean * 1000.0 / 64.0
        );
    }
}

/// Dynamic bells in linear phase, whose gains all move.
fn bench_linear_dynamic(name: &str, half: usize, bands: usize, spectral: Option<Spectral>) {
    let linear = Box::new(LinearPhase::new(half, 48_000.0));
    let mut eq = Equalizer::<DirectForm>::new(48_000.0, Smoothing::default())
        .with_linear_phase(Some(linear));
    eq.set_linear_dynamics(true);
    for i in 0..bands {
        let spec = FilterSpec {
            frequency_hz: 300.0 * (1.0 + 0.3 * i as f64),
            gain_db: 3.0,
            q: 1.0,
            ..FilterSpec::default()
        };
        let dynamics = Dynamics {
            state: DynamicsState::On,
            target_db: -6.0,
            threshold: Threshold::Manual(-40.0),
            attack_ms: 5.0,
            release_ms: 50.0,
            spectral,
            filter: FilterSpec {
                kind: FilterType::BandPass,
                ..spec
            },
            ..Dynamics::default()
        };
        eq.set_band(i, spec, BandState::On, ChannelMode::Stereo);
        eq.set_dynamics(i, dynamics);
    }
    eq.settle();
    let (mut seed, mut total) = (1u64, 0.0);
    let mut times: Vec<f64> = (0..20_000)
        .map(|n| {
            let level = if n % 400 < 200 { 0.2 } else { 0.002 };
            let mut l = [0.0; 64];
            for x in &mut l {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *x = ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * level;
            }
            let mut r = l;
            let start = Instant::now();
            eq.process(&mut [&mut l, &mut r]);
            let time = start.elapsed().as_secs_f64() * 1e6;
            total += time;
            black_box((l, r));
            time
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let long = times[times.len() - 40];
    println!(
        "{name:28} {:9.2} ns/frame, longest block {long:.0} of 1333 µs, moving",
        total * 1000.0 / (64.0 * 20_000.0)
    );
}

/// What the loudness costs while a band moves with every block of 64 frames.
fn bench_loudness(name: &str, is_compensated: bool, is_measuring: bool) {
    let mut eq = Equalizer::<DirectForm>::new(48_000.0, Smoothing::default());
    eq.set_compensated(is_compensated);
    eq.set_measuring(is_measuring);
    let spec = |i: usize, gain_db: f64| FilterSpec {
        frequency_hz: 300.0 * (1.0 + 0.3 * i as f64),
        gain_db,
        ..FilterSpec::default()
    };
    for i in 0..24 {
        eq.set_band(i, spec(i, 3.0), BandState::On, ChannelMode::Stereo);
    }
    eq.settle();
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            for n in 0..5000 {
                let gain_db = f64::from(n % 100) * 0.1;
                eq.set_band(0, spec(0, gain_db), BandState::On, ChannelMode::Stereo);
                let (mut l, mut r) = ([0.01; 64], [0.02; 64]);
                eq.process(&mut [&mut l, &mut r]);
                black_box((&l, &r));
            }
            start.elapsed().as_secs_f64() * 1e9 / (64.0 * 5000.0)
        })
        .fold(f64::MAX, f64::min);
    println!("{name:28} {best:9.2} ns/frame");
}

fn main() {
    bench_dynamic("24 bells, moving", Slope::Db12, 24, -40.0, false, false);
    bench_dynamic(
        "24 bells, moving, relative",
        Slope::Db12,
        24,
        -20.0,
        true,
        false,
    );
    bench_dynamic("24 bells, at rest", Slope::Db12, 24, 0.0, false, false);
    bench_dynamic(
        "24 steep bells, moving",
        Slope::Db48,
        24,
        -40.0,
        false,
        false,
    );
    bench_dynamic(
        "24 parallel bells, moving",
        Slope::Db12,
        24,
        -40.0,
        false,
        true,
    );
    bench_dynamic(
        "24 parallel bells, at rest",
        Slope::Db12,
        24,
        0.0,
        false,
        true,
    );
    for (name, half) in [
        ("24 bells, linear, low", 2048),
        ("24 bells, linear, medium", 4096),
        ("24 bells, linear, very high", 16_384),
    ] {
        bench_linear(name, half);
    }
    for (name, half) in [
        ("24 dynamic, linear, low", 2048),
        ("24 dynamic, linear, medium", 4096),
        ("24 dynamic, linear, very high", 16_384),
    ] {
        bench_linear_dynamic(name, half, 24, None);
    }
    let spectral = Some(Spectral {
        threshold_db: 1.0,
        width_octaves: 0.2,
    });
    for (name, half, bands) in [
        ("1 spectral, low", 2048, 1),
        ("1 spectral, medium", 4096, 1),
        ("1 spectral, very high", 16_384, 1),
        ("4 spectral, medium", 4096, 4),
        ("24 spectral, medium", 4096, 24),
    ] {
        bench_linear_dynamic(name, half, bands, spectral);
    }
    for (name, is_compensated, is_measuring) in [
        ("24 bells, one moves", false, false),
        ("the same, compensated", true, false),
        ("the same, measured", false, true),
    ] {
        bench_loudness(name, is_compensated, is_measuring);
    }
    if std::env::args().any(|a| a == "dynamic") {
        return;
    }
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
