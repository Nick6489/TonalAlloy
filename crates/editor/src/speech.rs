// SPDX-License-Identifier: AGPL-3.0-only
//! Short announcements of what no control says by itself.

use prismer::{Features, Prism};

/// Says something through the user's screen reader. Silent without one: nobody else should
/// suddenly hear a computer voice.
pub fn say(text: &str) {
    thread_local! {
        /// Absent when `TONAL_ALLOY_SILENT` is set, for tests beside a working user.
        static PRISM: Option<Prism> = match std::env::var_os("TONAL_ALLOY_SILENT") {
            None => Prism::new().ok(),
            Some(_) => None,
        };
    }
    PRISM.with(|prism| {
        // chosen anew each time, since a screen reader can be started or changed at any moment
        if let Some(reader) = prism.as_ref().and_then(|p| p.create_best().ok())
            && reader.supports(Features::IS_SCREEN_READER)
        {
            // an announcement that fails is only an announcement
            let _ = reader.speak(text, false);
        }
    });
}
