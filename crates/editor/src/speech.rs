// SPDX-License-Identifier: AGPL-3.0-only
//! Short announcements of what no control says by itself.

use prismer::{Features, Prism};
use std::cell::RefCell;

/// The connection to screen readers.
enum Speech {
    NotYet,
    Ready(Prism),
    /// `TONAL_ALLOY_SILENT` is set, for tests beside a working user, or there is none, or the program
    /// is about to end.
    Never,
}

thread_local! {
    static SPEECH: RefCell<Speech> = const { RefCell::new(Speech::NotYet) };
}

/// Says something through the user's screen reader. Silent without one: nobody else should
/// suddenly hear a computer voice.
pub fn say(text: &str) {
    SPEECH.with_borrow_mut(|speech| {
        if matches!(speech, Speech::NotYet) {
            *speech = match std::env::var_os("TONAL_ALLOY_SILENT") {
                None => Prism::new().map_or(Speech::Never, Speech::Ready),
                Some(_) => Speech::Never,
            };
        }
        // chosen anew each time, since a screen reader can be started or changed at any moment
        if let Speech::Ready(prism) = speech
            && let Ok(reader) = prism.create_best()
            && reader.supports(Features::IS_SCREEN_READER)
        {
            // an announcement that fails is only an announcement
            let _ = reader.speak(text, false);
        }
    });
}

/// Lets go of the screen reader, before the program ends.
pub fn end() {
    SPEECH.set(Speech::Never);
}
