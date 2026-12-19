// SPDX-License-Identifier: AGPL-3.0-only
//! What linear phase does to dynamic bands, compared with minimum phase: when the gain moves, and
//! what is heard before a hit. With a folder, it writes files to listen to as well.
//! `cargo run --release -p tonal-alloy-dsp --example linear_dynamics [folder]`

use std::f64::consts::TAU;
use std::path::Path;
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType};
use tonal_alloy_dsp::{
    BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, LinearPhase, Smoothing, Threshold,
};

const FS: f64 = 48_000.0;

/// Half the length of the kernels; 0 is minimum phase.
const MODES: [(&str, usize); 5] = [
    ("minimum", 0),
    ("low", 2048),
    ("medium", 4096),
    ("high", 8192),
    ("very high", 16_384),
];

/// One band over a mono sound. The latency is taken away from the result.
fn play(half: usize, spec: FilterSpec, dynamics: Dynamics, sound: &[f64]) -> Vec<f64> {
    let linear = (half > 0).then(|| Box::new(LinearPhase::new(half, FS)));
    let mut eq = Equalizer::<DirectForm>::new(FS, Smoothing::default()).with_linear_phase(linear);
    eq.set_linear_dynamics(true);
    eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
    eq.set_dynamics(0, dynamics);
    eq.settle();
    let latency = eq.latency();
    let mut all = [sound, &vec![0.0; latency]].concat();
    for block in all.chunks_mut(512) {
        eq.process(&mut [block]);
    }
    all.split_off(latency)
}

fn dynamics(target_db: f64, attack_ms: f64, release_ms: f64) -> Dynamics {
    Dynamics {
        state: DynamicsState::On,
        target_db,
        threshold: Threshold::Manual(-30.0),
        knee_db: 3.0,
        attack_ms,
        release_ms,
        filter: FilterSpec {
            kind: FilterType::FlatGain,
            ..FilterSpec::default()
        },
        ..Dynamics::default()
    }
}

/// A constant that jumps up and down again. A flat gain shows its own movement in it.
fn timing() {
    println!("When a gain of -12 dB moves, in ms after the sound becomes loud or quiet:");
    println!(
        "{:11}{:>9}{:>10}{:>10}{:>10}{:>10}{:>10}",
        "", "attack", "at once", "10 %", "90 %", "back 10 %", "back 90 %"
    );
    let (up, down) = (48_000, 96_000);
    let sound: Vec<f64> = (0..192_000)
        .map(|i| if (up..down).contains(&i) { 0.5 } else { 1e-3 })
        .collect();
    let spec = FilterSpec {
        kind: FilterType::FlatGain,
        ..FilterSpec::default()
    };
    for attack_ms in [1.0, 10.0, 50.0] {
        for (name, half) in MODES {
            let out = play(half, spec, dynamics(-12.0, attack_ms, 200.0), &sound);
            let moved: Vec<f64> = out
                .iter()
                .zip(&sound)
                .map(|(y, x)| (y / x).log10() * 20.0 / -12.0)
                .collect();
            let ms = |i: usize, from: usize| (i as f64 - from as f64) / 48.0;
            let rises = |to: f64| (24_000..).find(|i| moved[*i] >= to).unwrap();
            let falls = |to: f64| (down - 12_000..).find(|i| moved[*i] <= to).unwrap();
            println!(
                "{name:11}{attack_ms:6} ms{:8.0} %{:10.1}{:10.1}{:10.1}{:10.1}",
                moved[up] * 100.0,
                ms(rises(0.1), up),
                ms(rises(0.9), up),
                ms(falls(0.9), down),
                ms(falls(0.1), down),
            );
        }
    }
}

struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }
}

const HIT: usize = 24_000;
const HITS: usize = 5;

/// Hits half a second apart, the first after half a second of silence.
fn hits(one: impl Fn(f64, &mut Noise) -> f64) -> Vec<f64> {
    hits_from(HIT, one)
}

fn hits_from(first: usize, one: impl Fn(f64, &mut Noise) -> f64) -> Vec<f64> {
    let mut noise = Noise(7);
    (0..HIT * (HITS + 1))
        .map(|i| match i.checked_sub(first) {
            None => 0.0,
            Some(i) => one((i % HIT) as f64 / FS, &mut noise),
        })
        .collect()
}

fn kick(t: f64) -> f64 {
    let sweep = 55.0 * t + 4.0 * (1.0 - (-t / 0.03).exp());
    0.8 * (TAU * sweep).sin() * (-t / 0.09).exp()
}

fn snare(t: f64, noise: &mut Noise) -> f64 {
    let body = 0.35 * (TAU * 190.0 * t).sin() * (-t / 0.05).exp();
    body + 0.45 * noise.next() * (-t / 0.06).exp()
}

/// The loudest sample from 200 to 1 ms before the first hit, in dB below the loudest of all.
fn before(sound: &[f64], first: usize) -> f64 {
    let peak = |x: &[f64]| x.iter().fold(1e-12f64, |m, x| m.max(x.abs()));
    20.0 * (peak(&sound[first - 9600..first - 48]) / peak(sound)).log10()
}

fn swell() {
    println!(
        "\nThe loudest sound before a hit, in dB below the hit, for the worst of 8 places of the"
    );
    println!("hit among the segments. The band goes from 0 dB to:");
    println!(
        "{:34}{:>10}{:>10}{:>10}{:>10}",
        "", "low", "medium", "high", "very high"
    );
    let places = (0..8).map(|i| HIT + 137 * i);
    let drum: Vec<_> = places
        .clone()
        .map(|first| (first, hits_from(first, |t, _| kick(t))))
        .collect();
    let noisy: Vec<_> = places
        .map(|first| (first, hits_from(first, snare)))
        .collect();
    for (name, sounds, hz, q, db) in [
        ("kick, +9 dB at 100 Hz, Q 4", &drum, 100.0, 4.0, 9.0),
        ("kick, +9 dB at 100 Hz, Q 1", &drum, 100.0, 1.0, 9.0),
        ("kick, -12 dB at 60 Hz, Q 1", &drum, 60.0, 1.0, -12.0),
        ("snare, -12 dB at 4 kHz, Q 1", &noisy, 4000.0, 1.0, -12.0),
        ("snare, +9 dB at 200 Hz, Q 4", &noisy, 200.0, 4.0, 9.0),
    ] {
        let at = |gain_db| FilterSpec {
            frequency_hz: hz,
            gain_db,
            q,
            ..FilterSpec::default()
        };
        for is_dynamic in [false, true] {
            let what = if is_dynamic { "dynamic" } else { "static" };
            print!("{:34}", format!("{name}, {what}"));
            for (_, half) in &MODES[1..] {
                let worst = sounds.iter().map(|(first, sound)| {
                    let out = if is_dynamic {
                        play(*half, at(0.0), dynamics(db, 5.0, 100.0), sound)
                    } else {
                        play(*half, at(db), Dynamics::default(), sound)
                    };
                    before(&out, *first)
                });
                print!("{:10.0}", worst.fold(f64::NEG_INFINITY, f64::max));
            }
            println!();
        }
    }
}

/// 24 bits, the same in both channels.
fn write(path: &Path, sound: &[f64]) -> std::io::Result<()> {
    let size = (sound.len() * 6) as u32;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    for x in [1u16, 2] {
        out.extend(x.to_le_bytes());
    }
    out.extend(48_000u32.to_le_bytes());
    out.extend(288_000u32.to_le_bytes());
    for x in [6u16, 24] {
        out.extend(x.to_le_bytes());
    }
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    for x in sound {
        let x = (x * 8_388_607.0).round() as i32;
        for _ in 0..2 {
            out.extend(&x.to_le_bytes()[..3]);
        }
    }
    std::fs::write(path, out)
}

/// Each file has the same sound twice: first with minimum phase, and after a second of silence with
/// linear phase.
fn files(folder: &Path) -> std::io::Result<()> {
    let chord = |i: usize| {
        let t = i as f64 / FS;
        let tones = [220.0, 277.18, 329.63, 440.0, 554.37, 659.26];
        let sum: f64 = tones.iter().map(|hz| (TAU * hz * t).sin()).sum();
        0.035 * sum * (t / 0.3).min(1.0)
    };
    let drum = hits(|t, _| kick(t));
    let mixed: Vec<f64> = hits(snare)
        .iter()
        .enumerate()
        .map(|(i, x)| 0.7 * x + chord(i))
        .collect();
    let bell = |frequency_hz, q| FilterSpec {
        frequency_hz,
        q,
        ..FilterSpec::default()
    };
    for (name, sound, spec, dynamics) in [
        (
            "1 attack of a snare",
            hits(snare),
            bell(4000.0, 0.7),
            dynamics(-15.0, 10.0, 100.0),
        ),
        (
            "2 swell before a kick",
            drum,
            bell(100.0, 4.0),
            dynamics(12.0, 5.0, 100.0),
        ),
        (
            "3 chord under a snare",
            mixed,
            bell(400.0, 0.5),
            Dynamics {
                threshold: Threshold::Manual(-14.0),
                ..dynamics(-18.0, 1.0, 120.0)
            },
        ),
    ] {
        let both = [0, 4096].map(|half| play(half, spec, dynamics, &sound));
        let peak = both.iter().flatten().fold(0.0f64, |m, x| m.max(x.abs()));
        let all = [&both[0][..], &[0.0; 48_000], &both[1][..]].concat();
        let all: Vec<f64> = all.iter().map(|x| x * 0.5 / peak).collect();
        write(&folder.join(format!("{name}.wav")), &all)?;
        let far = both[0].iter().zip(&both[1]);
        let far = far.fold(0.0f64, |m, (a, b)| m.max((a - b).abs())) / peak;
        println!(
            "{name}: {:.1} s, linear phase from {:.1} s on; the two differ by {:.0} dB at most",
            all.len() as f64 / FS,
            (both[0].len() + 48_000) as f64 / FS,
            20.0 * far.log10()
        );
    }
    Ok(())
}

fn main() -> std::io::Result<()> {
    timing();
    swell();
    if let Some(folder) = std::env::args().nth(1) {
        println!();
        std::fs::create_dir_all(&folder)?;
        files(Path::new(&folder))?;
    }
    Ok(())
}
