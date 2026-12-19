// SPDX-License-Identifier: AGPL-3.0-only
//! Gives the program the manifest that native Windows controls need, and its name and version.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    embed_manifest::embed_manifest(embed_manifest::new_manifest("TonalAlloy.Editor"))
        .expect("the manifest could not be embedded");
    let part = |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap_or_default();
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(part).join(",");
    embed_resource::compile(
        "editor.rc",
        [
            format!("VERSION_NUMBERS={numbers},0"),
            format!("VERSION_TEXT=\"{}\"", env!("CARGO_PKG_VERSION")),
        ],
    )
    .manifest_required()
    .expect("the name and version could not be embedded");
}
