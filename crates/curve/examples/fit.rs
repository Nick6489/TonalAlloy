// SPDX-License-Identifier: AGPL-3.0-only
//! Shows the bands for curves: `cargo run --release -p tonal-alloy-curve --example fit -- <files>`

use std::time::Instant;
use tonal_alloy_curve::{choices, fits, load};

fn main() {
    for path in std::env::args().skip(1) {
        let curve = match load(path.as_ref()) {
            Ok(curve) => curve,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        let start = Instant::now();
        let all = fits(&curve, 24);
        println!("{path}: {} ms", start.elapsed().as_millis());
        for fit in choices(all) {
            let strongest = fit
                .bands
                .iter()
                .fold(0.0, |a: f64, b| a.max(b.gain_db.abs()));
            println!(
                "  {:2} bands: typically {:.2} dB off, at most {:.2} at {:.0} Hz; strongest {strongest} dB",
                fit.bands.len(),
                fit.typical_db,
                fit.largest_db,
                fit.largest_at_hz,
            );
        }
    }
}
