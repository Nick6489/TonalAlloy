// SPDX-License-Identifier: AGPL-3.0-only
//! Gives the program the manifest that native Windows controls need.

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest::embed_manifest(embed_manifest::new_manifest("TonalAlloy.Editor"))
            .expect("the manifest could not be embedded");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
