// SPDX-License-Identifier: AGPL-3.0-only
//! The plugin's end of the connection to the editor.
//!
//! Each instance has a thread for it, from its first activation until the host removes it, so
//! that an open editor shows all instances. It tells the editor every value that changes and passes on what the user does
//! there. If the editor closes or crashes it keeps trying, so that a new editor finds the
//! instance again. The audio thread knows nothing of all this.

use crate::engine::Timing;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};
use tonal_alloy_dsp::{Audition, BAND_COUNT};
use tonal_alloy_protocol::params::{COUNT, Other, param};
use tonal_alloy_protocol::{Connection, Edit, Loudness, Message, PROTOCOL, Track, connect};

/// What the link needs of a plugin, from a thread of its own.
pub trait Target: Send + Sync + 'static {
    /// Counts the blocks processed, to tell whether audio is running.
    fn blocks(&self) -> u64;
    /// The plain value of a parameter, as it is now.
    fn value(&self, index: usize, is_running: bool) -> f64;
    /// The track the plugin is on.
    fn track(&self) -> Track;
    /// Lets something be heard instead of the equalizer, or not.
    fn solo(&self, what: Option<Audition>);
    /// How far the dynamics of a band move its gain, in dB.
    fn movement(&self, band: usize) -> f64;
    /// Starts to measure the loudness anew, or stops.
    fn measure(&self, is_on: bool);
    /// What is known of the loudness.
    fn loudness(&self) -> Loudness;
    /// The setting that is not heard.
    fn other(&self) -> Option<Other>;
    /// Keeps another one.
    fn set_other(&self, other: Option<Other>);
    /// Passes an edit to the host.
    fn edit(&self, edit: Edit);
    /// The timing that the settings ask for, if it is not the one the plugin runs with.
    fn new_timing(&self) -> Option<Timing>;
    /// Gives the plugin that timing, together with the host.
    fn restart(&self);
}

/// How long a new latency has to stay the same before the host is asked to restart the plugin.
/// A slider on its way would interrupt the sound again and again.
const SETTLED: Duration = Duration::from_millis(300);

/// Looks after the latency. It asks once for each new one: a host that does not want to is left
/// alone, and the plugin keeps the latency it has.
#[derive(Default)]
struct Restart {
    wanted: Option<(Timing, Instant)>,
    has_asked: bool,
}

impl Restart {
    fn look(&mut self, target: &dyn Target) {
        let wanted = target.new_timing();
        if wanted != self.wanted.map(|(timing, _)| timing) {
            self.wanted = wanted.map(|timing| (timing, Instant::now()));
            self.has_asked = false;
        }
        if let Some((_, since)) = self.wanted
            && !self.has_asked
            && since.elapsed() >= SETTLED
        {
            self.has_asked = true;
            target.restart();
        }
    }
}

/// How often both directions are looked after.
const TICK: Duration = Duration::from_millis(10);
/// How often changed values are sent at most.
const REPORT: Duration = Duration::from_millis(30);
/// The wait between two attempts to find an editor.
const RETRY: Duration = Duration::from_secs(1);
/// The editor has started after this long, even on a slow computer.
const STARTS: Duration = Duration::from_secs(10);
/// Without a block for this long, audio is not running.
const IDLE: Duration = Duration::from_millis(500);

/// The running link. Dropping it ends it, within a few milliseconds.
pub struct Link {
    instance: u64,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Link {
    pub fn new(target: Arc<dyn Target>) -> io::Result<Self> {
        Self::with(target, connect)
    }

    fn with(
        target: Arc<dyn Target>,
        connect: impl Fn() -> io::Result<Connection> + Send + 'static,
    ) -> io::Result<Self> {
        let instance = RandomState::new().hash_one(std::process::id());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("Tonal Alloy editor link".into())
            .spawn(move || {
                let mut restart = Restart::default();
                while !stopped.load(Relaxed) {
                    if let Ok(connection) = connect() {
                        serve(connection, &*target, instance, &stopped, &mut restart);
                    }
                    let since = Instant::now();
                    while !stopped.load(Relaxed) && since.elapsed() < retry() {
                        restart.look(&*target);
                        sleep(TICK);
                    }
                }
            })?;
        Ok(Self {
            instance,
            stop,
            thread: Some(thread),
        })
    }

    /// The number by which the editor knows this instance.
    pub fn instance(&self) -> u64 {
        self.instance
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            // the thread must not outlive the library its code is in
            let _ = thread.join();
        }
    }
}

fn serve(
    mut connection: Connection,
    target: &dyn Target,
    instance: u64,
    stop: &AtomicBool,
    restart: &mut Restart,
) {
    let mut held = Vec::new();
    // an error ends the connection, and the caller tries again
    let _ = talk(&mut connection, target, instance, stop, restart, &mut held);
    // the editor can no longer let go of what it holds
    for id in held {
        target.edit(Edit::End { id });
    }
    // nor end a solo
    target.solo(None);
    target.measure(false);
}

fn talk(
    connection: &mut Connection,
    target: &dyn Target,
    instance: u64,
    stop: &AtomicBool,
    restart: &mut Restart,
    held: &mut Vec<u32>,
) -> io::Result<()> {
    connection.send(&Message::Hello {
        protocol: PROTOCOL,
        instance,
    });
    let mut is_welcome = false;
    let mut sent_track = None;
    let mut sent = [None; COUNT];
    let mut sent_movement = [0.0; BAND_COUNT];
    let mut sent_loudness = Loudness::default();
    // as both sides know it
    let mut shared_other = None;
    let mut blocks = target.blocks();
    let mut last_block: Option<Instant> = None;
    let mut next_report = Instant::now();
    while !stop.load(Relaxed) {
        for message in connection.poll()? {
            match message {
                // another version says so in its own window
                Message::Welcome { protocol } => is_welcome = protocol == PROTOCOL,
                Message::Solo(what) if is_welcome => target.solo(what),
                Message::Measure(is_on) if is_welcome => target.measure(is_on),
                Message::Other(other) if is_welcome => {
                    shared_other.clone_from(&other);
                    target.set_other(other);
                }
                Message::Edit(edit) if is_welcome => {
                    match edit {
                        Edit::Begin { id } => held.push(id),
                        Edit::End { id } => held.retain(|h| *h != id),
                        Edit::Set { .. } => {}
                    }
                    target.edit(edit);
                }
                _ => {}
            }
        }
        restart.look(target);
        let now = Instant::now();
        if target.blocks() != blocks {
            blocks = target.blocks();
            last_block = Some(now);
        }
        if is_welcome && now >= next_report {
            next_report = now + REPORT;
            let is_running = last_block.is_some_and(|t| now - t < IDLE);
            let mut changed = Vec::new();
            for (i, sent) in sent.iter_mut().enumerate() {
                let value = target.value(i, is_running);
                if sent.replace(value) != Some(value) {
                    changed.push((param(i).id(), value));
                }
            }
            if !changed.is_empty() {
                connection.send(&Message::Values(changed));
            }
            let mut moved = Vec::new();
            for (band, sent) in sent_movement.iter_mut().enumerate() {
                // when nothing is processed, nothing moves
                let now = if is_running {
                    target.movement(band)
                } else {
                    0.0
                };
                let is_news = (now - *sent).abs() >= 0.05 || (now == 0.0 && *sent != 0.0);
                if is_news {
                    *sent = now;
                    moved.push((band as u32, now));
                }
            }
            if !moved.is_empty() {
                connection.send(&Message::Movement(moved));
            }
            let loudness = target.loudness();
            if loudness != sent_loudness {
                sent_loudness = loudness;
                connection.send(&Message::Loudness(loudness));
            }
            let other = target.other();
            if other != shared_other {
                connection.send(&Message::Other(other.clone()));
                shared_other = other;
            }
            let track = target.track();
            if sent_track.as_ref() != Some(&track) {
                connection.send(&Message::Track(track.clone()));
                sent_track = Some(track);
            }
        }
        sleep(TICK);
    }
    Ok(())
}

/// When the user last asked for the editor in this process.
static OPENED: Mutex<Option<Instant>> = Mutex::new(None);

/// How long to wait before looking for the editor again. While it starts, the user waits for it.
fn retry() -> Duration {
    let opened = *OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if opened.is_some_and(|t| t.elapsed() < STARTS) {
        TICK
    } else {
        RETRY
    }
}

const EDITOR: &str = "Tonal Alloy Editor.exe";
/// Where the installer says which folder the editor is in, below `HKEY_LOCAL_MACHINE` and in its part
/// for 64 bits. Installers of other versions rely on it, so it never changes.
const INSTALL_KEY: &str = r"Software\Tonal Alloy";
const INSTALL_VALUE: &str = "InstallFolder";

/// The editor beside the library, or in a folder above it, since a VST3 plugin sits deep in a bundle.
/// That one belongs to this plugin, so it comes before the one that was installed.
fn find_editor(library: &Path, installed: Option<&str>) -> Option<PathBuf> {
    let near = library.ancestors().skip(1).take(5);
    let installed = installed
        .map(Path::new)
        .filter(|folder| folder.is_absolute());
    near.chain(installed)
        .map(|folder| folder.join(EDITOR))
        .find(|file| file.is_file())
}

/// Starts the editor for an instance. If one is running already, the new one hands it the
/// instance and ends.
#[cfg(windows)]
pub fn open_editor(instance: u64) -> Result<(), String> {
    let library = crate::window::library_path();
    let installed = crate::window::machine_setting(INSTALL_KEY, INSTALL_VALUE);
    let editor = find_editor(&library, installed.as_deref()).ok_or_else(|| {
        format!(
            "{EDITOR} is missing. Please install Tonal Alloy again. If you copied the plugin \
             yourself, the editor belongs in the same folder, or above it:\n{}",
            library.display()
        )
    })?;
    std::process::Command::new(&editor)
        .arg(instance.to_string())
        .current_dir(editor.parent().unwrap_or(&editor))
        .spawn()
        .map_err(|e| format!("The editor could not be started: {e}"))?;
    *OPENED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use tonal_alloy_protocol::params::{GAIN, Values, of_band};
    use tonal_alloy_protocol::{Listener, connect_to, listen_on};

    #[test]
    fn the_editor_is_found_near_the_plugin_and_then_where_it_was_installed() {
        let root = std::env::temp_dir().join(format!("tonal-alloy-find-{}", std::process::id()));
        let bundle = root.join(r"Common Files\VST3\Tonal Alloy.vst3\Contents\x86_64-win");
        let (clap, program) = (root.join(r"Common Files\CLAP"), root.join("Program"));
        for folder in [&bundle, &clap, &program] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let installed = program.join(EDITOR);
        std::fs::write(&installed, "").unwrap();
        let plugins = [
            bundle.join("Tonal Alloy.vst3"),
            clap.join("Tonal Alloy.clap"),
        ];
        let folder = program.to_str();
        for plugin in &plugins {
            assert_eq!(find_editor(plugin, None), None);
            assert_eq!(find_editor(plugin, Some("")), None);
            // what is not a full path would depend on the folder of the host
            assert_eq!(find_editor(plugin, Some("Program")), None);
            assert_eq!(find_editor(plugin, folder).as_ref(), Some(&installed));
        }
        let near = root.join("Common Files").join(EDITOR);
        std::fs::write(&near, "").unwrap();
        for plugin in &plugins {
            assert_eq!(find_editor(plugin, folder).as_ref(), Some(&near));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn settings_for_all_users_are_read() {
        let read = crate::window::machine_setting;
        let windows = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let root = read(windows, "SystemRoot").expect("every Windows has it");
        assert!(Path::new(&root).is_dir(), "{root}");
        assert_eq!(read(windows, "No such value"), None);
        assert_eq!(read(r"Software\No such key", "InstallFolder"), None);
    }

    #[derive(Default)]
    struct Plugin {
        values: Values,
        blocks: AtomicU64,
        track: Mutex<Track>,
        edits: Mutex<Vec<Edit>>,
        solo: Mutex<Option<Audition>>,
        movement: Mutex<f64>,
        loudness: Mutex<Loudness>,
        other: Mutex<Option<Other>>,
        new_timing: Mutex<Option<Timing>>,
        restarts: AtomicU64,
    }

    impl Target for Plugin {
        fn blocks(&self) -> u64 {
            self.blocks.load(Relaxed)
        }
        fn value(&self, index: usize, _: bool) -> f64 {
            self.values.get(index)
        }
        fn track(&self) -> Track {
            self.track.lock().unwrap().clone()
        }
        fn solo(&self, what: Option<Audition>) {
            *self.solo.lock().unwrap() = what;
        }
        fn movement(&self, band: usize) -> f64 {
            if band == 7 {
                *self.movement.lock().unwrap()
            } else {
                0.0
            }
        }
        fn measure(&self, is_on: bool) {
            self.loudness.lock().unwrap().seconds = if is_on { 1.0 } else { 0.0 };
        }
        fn loudness(&self) -> Loudness {
            *self.loudness.lock().unwrap()
        }
        fn other(&self) -> Option<Other> {
            self.other.lock().unwrap().clone()
        }
        fn set_other(&self, other: Option<Other>) {
            *self.other.lock().unwrap() = other;
        }
        fn edit(&self, edit: Edit) {
            self.edits.lock().unwrap().push(edit);
        }
        fn new_timing(&self) -> Option<Timing> {
            *self.new_timing.lock().unwrap()
        }
        fn restart(&self) {
            self.restarts.fetch_add(1, Relaxed);
        }
    }

    fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(x) = f() {
                return x;
            }
            assert!(Instant::now() < end, "{what}");
            sleep(Duration::from_millis(1));
        }
    }

    /// With or without an editor, once for each latency that stays, and not on the way there.
    #[test]
    fn a_new_latency_asks_for_one_restart() {
        let plugin = Arc::new(Plugin::default());
        let nobody = || Err(io::ErrorKind::NotFound.into());
        let _link = Link::with(plugin.clone(), nobody).unwrap();
        let asked = || plugin.restarts.load(Relaxed);
        let set = |lookahead: Option<u32>| {
            *plugin.new_timing.lock().unwrap() = lookahead.map(Timing::ahead);
        };
        let start = Instant::now();
        for samples in 1..=20 {
            set(Some(samples));
            sleep(Duration::from_millis(25));
        }
        // unless this machine stood still for longer than it takes to settle
        assert!(asked() == 0 || start.elapsed() > Duration::from_millis(700));
        let before = asked();
        until("no restart", || (asked() == before + 1).then_some(()));
        // the host does not react
        sleep(2 * SETTLED);
        assert_eq!(asked(), before + 1);
        // it does, and later there is another one
        set(None);
        sleep(Duration::from_millis(100));
        set(Some(20));
        until("no second restart", || {
            (asked() == before + 2).then_some(())
        });
    }

    /// Accepts the instance as the editor does, and waits for its first values.
    fn welcome(listener: &Listener) -> (Connection, u64, Vec<(u32, f64)>, Option<Other>) {
        let mut c = listener.accept().unwrap();
        let mut instance = 0;
        let mut all = None;
        let mut other = None;
        until("no values", || {
            for m in c.poll().unwrap() {
                match m {
                    Message::Hello { instance: i, .. } => {
                        instance = i;
                        c.send(&Message::Welcome { protocol: PROTOCOL });
                    }
                    Message::Values(v) => all = Some(v),
                    Message::Other(o) => other = o,
                    // the last of the first report
                    Message::Track(_) => return Some(()),
                    other => panic!("{other:?}"),
                }
            }
            None
        });
        (c, instance, all.unwrap(), other)
    }

    #[test]
    fn values_edits_and_a_crash_of_the_editor() {
        let name = format!("tonal-alloy-test-link-{}", std::process::id());
        let listener = listen_on(&name).unwrap();
        let plugin = Arc::new(Plugin::default());
        let link = Link::with(plugin.clone(), move || connect_to(&name)).unwrap();

        let (mut editor, instance, all, other) = welcome(&listener);
        assert!(other.is_none());
        assert_eq!(instance, link.instance());
        assert_eq!(all.len(), COUNT);

        // a change in the host arrives, alone
        let gain = of_band(2, GAIN);
        let id = param(gain).id();
        plugin.values.set(gain, 4.5);
        let drums = Track {
            number: 4,
            name: "Drums".into(),
        };
        *plugin.track.lock().unwrap() = drums.clone();
        let mut got = Vec::new();
        until("no change", || {
            got.extend(editor.poll().unwrap());
            (got.len() == 2).then_some(())
        });
        // in either order: a report can fall between the two changes
        assert!(got.contains(&Message::Values(vec![(id, 4.5)])), "{got:?}");
        assert!(got.contains(&Message::Track(drums)), "{got:?}");

        // a gain that moves is reported, and rests as soon as the audio stops
        *plugin.movement.lock().unwrap() = -4.5;
        plugin.blocks.fetch_add(1, Relaxed);
        for expected in [-4.5, 0.0] {
            until("no movement", || {
                let wanted = Message::Movement(vec![(7, expected)]);
                editor.poll().unwrap().contains(&wanted).then_some(())
            });
        }

        // the other setting goes both ways, and is not sent back to where it came from
        let setting = |is_a| {
            Some(Other {
                is_a,
                values: Box::new([0.5; COUNT]),
            })
        };
        editor.send(&Message::Other(setting(true)));
        until("no other setting", || {
            // too long to go through at once
            assert!(editor.poll().unwrap().is_empty());
            (*plugin.other.lock().unwrap() == setting(true)).then_some(())
        });
        // the host loads another state
        *plugin.other.lock().unwrap() = setting(false);
        until("no news", || {
            let all = editor.poll().unwrap();
            assert!(!all.contains(&Message::Other(setting(true))));
            all.contains(&Message::Other(setting(false))).then_some(())
        });

        // the loudness is measured on request
        editor.send(&Message::Measure(true));
        let heard = Loudness {
            seconds: 1.0,
            ..Loudness::default()
        };
        until("no loudness", || {
            let all = editor.poll().unwrap();
            all.contains(&Message::Loudness(heard)).then_some(())
        });

        // the editor dies while the user holds a slider and a band is soloed
        editor.send(&Message::Solo(Some(Audition::Detector(4))));
        editor.send(&Message::Edit(Edit::Begin { id }));
        editor.send(&Message::Edit(Edit::Set { id, value: -3.0 }));
        editor.poll().unwrap();
        until("no edit", || {
            (plugin.edits.lock().unwrap().len() == 2).then_some(())
        });
        assert_eq!(*plugin.solo.lock().unwrap(), Some(Audition::Detector(4)));
        drop(editor);
        until("not let go", || {
            (plugin.edits.lock().unwrap().len() == 3).then_some(())
        });
        assert_eq!(
            *plugin.edits.lock().unwrap(),
            [
                Edit::Begin { id },
                Edit::Set { id, value: -3.0 },
                Edit::End { id }
            ]
        );

        until("still soloed", || {
            plugin.solo.lock().unwrap().is_none().then_some(())
        });
        until("still measuring", || {
            (plugin.loudness.lock().unwrap().seconds == 0.0).then_some(())
        });

        // a new editor gets everything again, from the same instance
        let (_editor, again, all, other) = welcome(&listener);
        assert!(other == setting(false));
        assert_eq!(again, instance);
        assert_eq!(all.len(), COUNT);

        // removing the plugin does not wait for the editor
        let start = Instant::now();
        drop(link);
        assert!(start.elapsed() < Duration::from_millis(200));
    }
}
