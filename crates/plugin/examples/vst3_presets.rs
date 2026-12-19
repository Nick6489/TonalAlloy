// SPDX-License-Identifier: AGPL-3.0-only
//! Writes the factory presets as files for VST3 hosts, below a folder named `VST3 Presets`:
//! `cargo run -p tonal-alloy-plugin --example vst3_presets -- <folder>`

use std::path::Path;
use tonal_alloy_plugin::{NAME, VENDOR, VST3_CLASS};
use tonal_alloy_preset::FACTORY;
use tonal_alloy_protocol::params::Values;

/// The state with a header and a list of where things are, as the VST3 SDK describes it.
fn file(state: &[u8]) -> Vec<u8> {
    const HEADER: i64 = 48;
    let size = state.len() as i64;
    let class = VST3_CLASS.map(|x| format!("{x:08X}")).concat();
    let mut out = b"VST3".to_vec();
    out.extend(1i32.to_le_bytes());
    out.extend(class.as_bytes());
    out.extend((HEADER + size).to_le_bytes());
    out.extend(state);
    out.extend(b"List");
    out.extend(1i32.to_le_bytes());
    out.extend(b"Comp");
    out.extend(HEADER.to_le_bytes());
    out.extend(size.to_le_bytes());
    out
}

fn main() -> std::io::Result<()> {
    let folder = std::env::args()
        .nth(1)
        .expect("usage: vst3_presets <folder>");
    let folder = Path::new(&folder).join(VENDOR).join(NAME);
    std::fs::create_dir_all(&folder)?;
    for preset in &FACTORY {
        let values = Values::default();
        for (index, value) in preset.preset().changes {
            values.set(index, value);
        }
        let path = folder.join(format!("{}.vstpreset", preset.name));
        std::fs::write(path, file(&values.save()))?;
    }
    println!("{} presets in {}", FACTORY.len(), folder.display());
    Ok(())
}
