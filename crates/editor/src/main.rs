// SPDX-License-Identifier: AGPL-3.0-only
//! The editor of Tonal Alloy: one window with a tab for every instance of the plugin.
//!
//! The plugin starts it with the number of the instance to show. If the editor is running
//! already, the second copy hands the number to the first and ends.
#![windows_subsystem = "windows"]

mod app;
mod model;
mod net;
mod page;
mod preset;
mod speech;

use doorbell::Ring;
use wx_utils::post_to_ui;

fn main() {
    log_panics();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let name = format!("tonal-alloy-editor{}", tonal_alloy_protocol::channel());
    let door = match doorbell::ring(&name, &arguments) {
        Ok(Ring::Delivered) => return,
        Ok(Ring::First(door)) => Some(door),
        // better a second window than none
        Err(_) => None,
    };
    let result = wxdragon::main(move |_| {
        app::start();
        if let Some(door) = door {
            door.listen(|message| post_to_ui(move || app::show(instance(&message))));
        }
        net::start();
        app::show(instance(&arguments));
    });
    if result.is_err() {
        std::process::exit(1);
    }
}

fn instance(arguments: &[String]) -> Option<u64> {
    arguments.first()?.parse().ok()
}

/// Leaves a trace of a crash in `tonal-alloy-editor.log` in the folder for temporary files.
/// Without a console nobody would see it otherwise.
fn log_panics() {
    let standard = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = std::env::temp_dir().join("tonal-alloy-editor.log");
        let trace = std::backtrace::Backtrace::force_capture();
        // a second crash in here would help nobody
        let _ = std::fs::write(path, format!("{info}\n{trace}\n"));
        standard(info);
    }));
}
