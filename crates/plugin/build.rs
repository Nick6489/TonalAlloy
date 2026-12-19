// SPDX-License-Identifier: AGPL-3.0-only
//! Gives the plugin its name and version, as Windows and installers read them.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let part = |name: &str| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap_or_default();
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(part).join(",");
    embed_resource::compile(
        "plugin.rc",
        [
            format!("VERSION_NUMBERS={numbers},0"),
            format!("VERSION_TEXT=\"{}\"", env!("CARGO_PKG_VERSION")),
        ],
    )
    .manifest_required()
    .expect("the name and version could not be embedded");
}
