// SPDX-License-Identifier: AGPL-3.0-only
//! Reads preset files as the editor does, and writes the state of the plugin for each:
//! `cargo run -p tonal-alloy-preset --example check -- <preset> [state]`

use tonal_alloy_protocol::params::Values;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let preset = match tonal_alloy_preset::load(arguments[0].as_ref()) {
        Ok(preset) => preset,
        Err(problem) => {
            println!("{problem}");
            std::process::exit(1);
        }
    };
    println!("{} bands, {} notes", preset.bands, preset.notes.len());
    preset.notes.iter().for_each(|n| println!("{n}"));
    if let Some(path) = arguments.get(1) {
        let values = Values::default();
        for (index, value) in preset.changes {
            values.set(index, value);
        }
        std::fs::write(path, values.save()).expect("the state can be written");
    }
}
