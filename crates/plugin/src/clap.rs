// SPDX-License-Identifier: AGPL-3.0-only
//! The CLAP side.

use crate::engine::{Engine, Latency, Level, Movement, Solo, Spare};
use crate::params::{COUNT, Other, Values, index_of, param};
use clack_extensions::audio_ports::*;
use clack_extensions::latency::{HostLatency, PluginLatency, PluginLatencyImpl};
use clack_extensions::params::*;
use clack_extensions::preset_discovery::PluginPresetLoad;
use clack_extensions::state::{PluginState, PluginStateImpl};
use clack_extensions::track_info::{
    HostTrackInfo, PluginTrackInfo, PluginTrackInfoImpl, TrackInfoBuffer,
};
use clack_plugin::events::event_types::{
    ParamGestureBeginEvent, ParamGestureEndEvent, ParamValueEvent,
};
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;
use clack_plugin::stream::{InputStream, OutputStream};
use std::ffi::CStr;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use tonal_alloy_protocol::{Edit, Track};

/// The identifier of the plugin. Projects refer to it, so it never changes.
pub const ID: &str = "io.github.nick6489.tonal-alloy";

pub struct Shell;

/// What every thread sees.
pub struct Shared<'a> {
    core: Arc<Core>,
    #[cfg_attr(not(windows), allow(dead_code))]
    host: HostSharedHandle<'a>,
}

struct Core {
    values: Values,
    /// What the editor did to each parameter that the host has not heard of: a set of the
    /// `BEGIN`, `VALUE` and `END` bits.
    unreported: [AtomicU8; COUNT],
    /// `HELD` while the host believes that the user holds the parameter.
    held: [AtomicU8; COUNT],
    blocks: AtomicU64,
    track: Mutex<Track>,
    solo: Solo,
    movement: Movement,
    level: Level,
    other: Spare,
    latency: Latency,
}

const BEGIN: u8 = 1;
const VALUE: u8 = 2;
const END: u8 = 4;

impl<'a> PluginShared<'a> for Shared<'a> {}

pub struct MainThread<'a> {
    host: HostMainThreadHandle<'a>,
    shared: &'a Shared<'a>,
    /// The latency the host knows of.
    told: std::cell::Cell<u32>,
    /// Declared before anything it uses, so that it ends first.
    #[cfg(windows)]
    link: std::cell::RefCell<Option<crate::link::Link>>,
    #[cfg(windows)]
    window: std::cell::RefCell<Option<crate::window::ButtonWindow<'a>>>,
}

impl<'a> PluginMainThread<'a, Shared<'a>> for MainThread<'a> {}

impl Plugin for Shell {
    type AudioProcessor<'a> = Processor<'a>;
    type Shared<'a> = Shared<'a>;
    type MainThread<'a> = MainThread<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _: Option<&Shared>) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginLatency>()
            .register::<PluginParams>()
            .register::<PluginPresetLoad>()
            .register::<PluginState>()
            .register::<PluginTrackInfo>();
        #[cfg(windows)]
        builder.register::<clack_extensions::gui::PluginGui>();
    }
}

impl DefaultPluginFactory for Shell {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new(ID, crate::NAME)
            .with_vendor(crate::VENDOR)
            .with_url(crate::URL)
            .with_version(crate::VERSION)
            .with_features([AUDIO_EFFECT, EQUALIZER, STEREO])
    }

    fn new_shared(host: HostSharedHandle<'_>) -> Result<Shared<'_>, PluginError> {
        Ok(Shared {
            core: Arc::new(Core {
                values: Values::default(),
                unreported: [const { AtomicU8::new(0) }; COUNT],
                held: [const { AtomicU8::new(0) }; COUNT],
                blocks: AtomicU64::new(0),
                track: Mutex::default(),
                solo: Solo::default(),
                movement: Movement::default(),
                level: Level::default(),
                other: Spare::default(),
                latency: Latency::default(),
            }),
            host,
        })
    }

    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        shared: &'a Shared<'a>,
    ) -> Result<MainThread<'a>, PluginError> {
        Ok(MainThread {
            host,
            shared,
            told: 0.into(),
            #[cfg(windows)]
            link: None.into(),
            #[cfg(windows)]
            window: None.into(),
        })
    }
}

impl Core {
    /// The parameter and value an event sets, if it sets one of ours.
    fn change(event: &UnknownEvent) -> Option<(usize, f64)> {
        let Some(CoreEventSpace::ParamValue(event)) = event.as_core_event() else {
            return None;
        };
        let index = index_of(event.param_id()?.get())?;
        Some((index, param(index).clap_to_plain(event.value())))
    }

    /// Reports what the editor did as gestures, which hosts record as automation.
    fn report(&self, out: &mut OutputEvents) {
        for (i, unreported) in self.unreported.iter().enumerate() {
            let what = unreported.swap(0, Relaxed);
            if what == 0 {
                continue;
            }
            let id = ClapId::new(param(i).id());
            // a full queue loses the report, not the value
            if what & BEGIN != 0 && self.held[i].swap(1, Relaxed) == 0 {
                let _ = out.try_push(ParamGestureBeginEvent::new(0, id));
            }
            if what & VALUE != 0 {
                let value = param(i).to_clap(self.values.get(i));
                let _ = out.try_push(ParamValueEvent::new(0, id, Pckn::match_all(), value));
            }
            if what & END != 0 && self.held[i].swap(0, Relaxed) == 1 {
                let _ = out.try_push(ParamGestureEndEvent::new(0, id));
            }
        }
    }

    /// Takes note of an edit, for the next [`report`](Self::report).
    #[cfg_attr(not(windows), allow(dead_code))]
    fn edit(&self, edit: Edit) {
        let (id, value, what) = match edit {
            Edit::Begin { id } => (id, None, BEGIN),
            Edit::Set { id, value } => (id, Some(value), VALUE),
            Edit::End { id } => (id, None, END),
        };
        let Some(i) = index_of(id) else { return };
        if let Some(value) = value {
            self.values.set(i, value);
        }
        if what == BEGIN {
            // taken up again before the host heard of the end: it was never let go
            self.unreported[i].fetch_and(!END, Relaxed);
        }
        self.unreported[i].fetch_or(what, Relaxed);
    }

    fn flush(&self, input: &InputEvents, output: &mut OutputEvents) {
        for (i, value) in input.iter().filter_map(Self::change) {
            self.values.set(i, value);
        }
        self.report(output);
    }
}

pub struct Processor<'a> {
    shared: &'a Shared<'a>,
    engine: Engine,
}

impl<'a> PluginAudioProcessor<'a, Shared<'a>, MainThread<'a>> for Processor<'a> {
    fn activate(
        _: HostAudioProcessorHandle<'a>,
        main: &MainThread<'a>,
        shared: &'a Shared<'a>,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        main.read_track();
        #[cfg(windows)]
        // without a link everything but the editor works
        let _ = main.link_up();
        let frames = config.max_frames_count as usize;
        let engine = Engine::new(config.sample_rate, frames, &shared.core.values);
        let latency = &shared.core.latency;
        latency.set(Some((config.sample_rate, &engine)));
        // CLAP allows the latency to change here and nowhere else
        let now = latency.get().unwrap_or(0);
        if main.told.replace(now) != now
            && let Some(host) = main.host.get_extension::<HostLatency>()
        {
            host.changed(&main.host);
        }
        Ok(Self { shared, engine })
    }

    fn deactivate(self, _: &MainThread<'a>) {
        self.shared.core.latency.set(None);
    }

    fn process(
        &mut self,
        _: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        self.shared.core.blocks.fetch_add(1, Relaxed);
        self.engine.follow(&self.shared.core.values);
        self.engine.solo(self.shared.core.solo.get());
        self.shared.core.level.instruct(&mut self.engine);
        let len = audio.frames_count() as usize;
        match audio.input_port(1).map(|port| port.channels()) {
            Some(Ok(SampleType::F64(c) | SampleType::Both(_, c))) => {
                self.engine.side.fill(c.iter(), len);
            }
            Some(Ok(SampleType::F32(c))) => self.engine.side.fill(c.iter(), len),
            _ => self.engine.side.fill::<f64>(std::iter::empty(), 0),
        }
        let mut pair = audio
            .port_pair(0)
            .ok_or(PluginError::Message("no audio ports"))?;
        match pair.channels()? {
            SampleType::F64(mut c) | SampleType::Both(_, mut c) => {
                let mut io = outputs(c.iter_mut());
                self.run(&events, &mut io, Engine::process);
            }
            SampleType::F32(mut c) => {
                let mut io = outputs(c.iter_mut());
                self.run(&events, &mut io, Engine::process_single);
            }
        }
        self.shared.core.report(events.output);
        self.shared.core.movement.report(&self.engine);
        self.shared.core.level.report(&self.engine);
        Ok(ProcessStatus::ContinueIfNotQuiet)
    }
}

/// The output channels, already holding the input.
fn outputs<'b, S: Copy + 'b>(pairs: impl Iterator<Item = ChannelPair<'b, S>>) -> [&'b mut [S]; 2] {
    let mut out = [&mut [][..], &mut []];
    for (out, pair) in out.iter_mut().zip(pairs) {
        match pair {
            ChannelPair::InPlace(b) => *out = b,
            ChannelPair::InputOutput(i, o) => {
                o.copy_from_slice(i);
                *out = o;
            }
            ChannelPair::InputOnly(_) | ChannelPair::OutputOnly(_) => {}
        }
    }
    out
}

impl Processor<'_> {
    /// Processes up to each event, then applies it.
    fn run<S>(
        &mut self,
        events: &Events,
        io: &mut [&mut [S]; 2],
        process: fn(&mut Engine, &mut [&mut [S]]),
    ) {
        let len = io[0].len();
        if io[1].len() != len {
            return;
        }
        let mut done = 0;
        for event in events.input {
            let Some((i, value)) = Core::change(event) else {
                continue;
            };
            let at = (event.header().time() as usize).clamp(done, len);
            process(
                &mut self.engine,
                &mut io.each_mut().map(|c| &mut c[done..at]),
            );
            done = at;
            self.shared.core.values.set(i, value);
            self.engine.apply(i, value);
        }
        process(&mut self.engine, &mut io.each_mut().map(|c| &mut c[done..]));
    }
}

impl PluginAudioProcessorParams for Processor<'_> {
    fn flush(&mut self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.core.flush(input, output);
    }
}

impl PluginAudioPortsImpl for MainThread<'_> {
    fn count(&self, is_input: bool) -> u32 {
        if is_input { 2 } else { 1 }
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index == 1 && is_input {
            writer.set(&AudioPortInfo {
                id: ClapId::new(1),
                name: b"Sidechain",
                channel_count: 2,
                // the same as for the main port: REAPER 7.86 ignores all ports but the main one
                // if they differ in what they say about 64 bits
                flags: AudioPortFlags::SUPPORTS_64BITS | AudioPortFlags::PREFERS_64BITS,
                port_type: Some(AudioPortType::STEREO),
                in_place_pair: None,
            });
        }
        if index == 0 {
            writer.set(&AudioPortInfo {
                id: ClapId::new(0),
                name: b"Main",
                channel_count: 2,
                flags: AudioPortFlags::IS_MAIN
                    | AudioPortFlags::SUPPORTS_64BITS
                    | AudioPortFlags::PREFERS_64BITS,
                port_type: Some(AudioPortType::STEREO),
                in_place_pair: Some(ClapId::new(0)),
            });
        }
    }
}

impl PluginMainThreadParams for MainThread<'_> {
    fn count(&self) -> u32 {
        COUNT as u32
    }

    fn get_info(&self, index: u32, writer: &mut ParamInfoWriter) {
        let index = index as usize;
        if index >= COUNT {
            return;
        }
        let p = param(index);
        // The bypass is not marked as such: REAPER 7.86 then switches the whole effect off with it,
        // and refuses to switch it on again when the plugin says so.
        let mut flags = ParamInfoFlags::empty();
        if p.is_automatable() {
            flags |= ParamInfoFlags::IS_AUTOMATABLE;
        }
        if p.steps() > 0 {
            flags |= ParamInfoFlags::IS_STEPPED | ParamInfoFlags::IS_ENUM;
        }
        let (min_value, max_value) = p.clap_range();
        writer.set(&ParamInfo {
            id: ClapId::new(p.id()),
            flags,
            cookie: Default::default(),
            name: p.name().as_bytes(),
            module: p.group().as_bytes(),
            min_value,
            max_value,
            default_value: p.to_clap(p.field.default),
        });
    }

    fn get_value(&self, id: ClapId) -> Option<f64> {
        let i = index_of(id.get())?;
        Some(param(i).to_clap(self.shared.core.values.get(i)))
    }

    fn value_to_text(
        &self,
        id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> std::fmt::Result {
        let p = param(index_of(id.get()).ok_or(std::fmt::Error)?);
        writer.write_str(&p.format(p.clap_to_plain(value)))?;
        if !p.field.unit.is_empty() {
            write!(writer, " {}", p.field.unit)?;
        }
        Ok(())
    }

    fn text_to_value(&self, id: ClapId, text: &CStr) -> Option<f64> {
        let p = param(index_of(id.get())?);
        Some(p.to_clap(p.parse(text.to_str().ok()?)?))
    }

    fn flush(&self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.core.flush(input, output);
    }
}

impl PluginStateImpl for MainThread<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        let core = &self.shared.core;
        output.write_all(&core.other.save(&core.values))?;
        Ok(())
    }

    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let mut state = Vec::new();
        input.read_to_end(&mut state)?;
        if !self.shared.core.values.load(&state) {
            return Err(PluginError::Message("not a Tonal Alloy state"));
        }
        self.shared.core.other.set(Other::load(&state));
        self.tell_values();
        Ok(())
    }
}

impl<'a> MainThread<'a> {
    pub fn host(&self) -> &HostMainThreadHandle<'a> {
        &self.host
    }

    /// Sets many parameters at once, such as those of a preset.
    pub fn take_over(&self, changes: &[(usize, f64)]) {
        for &(index, value) in changes {
            self.shared.core.values.set(index, value);
        }
        self.tell_values();
    }

    /// The host reads the values again only when told to.
    fn tell_values(&self) {
        if let Some(params) = self.host.get_extension::<HostParams>() {
            params.rescan(&self.host, ParamRescanFlags::VALUES);
        }
    }

    fn read_track(&self) {
        let mut host = self.host;
        let mut buffer = TrackInfoBuffer::new();
        let name = host
            .get_extension::<HostTrackInfo>()
            .and_then(|e| e.get(&mut host, &mut buffer))
            .and_then(|info| Some(String::from_utf8_lossy(info.name()?).into_owned()));
        let track = &self.shared.core.track;
        *track.lock().unwrap_or_else(PoisonError::into_inner) = Track {
            // not part of CLAP
            number: 0,
            name: name.unwrap_or_default(),
        };
    }
}

impl PluginLatencyImpl for MainThread<'_> {
    fn get(&self) -> u32 {
        self.shared.core.latency.get().unwrap_or(self.told.get())
    }
}

impl PluginTrackInfoImpl for MainThread<'_> {
    fn changed(&self) {
        self.read_track();
    }
}

#[cfg(windows)]
mod gui {
    use super::*;
    use crate::engine::Timing;
    use crate::link::{Link, Target, open_editor};
    use crate::window::{self, ButtonWindow};
    use clack_extensions::gui::*;
    use std::rc::Rc;
    use tonal_alloy_protocol::Loudness;

    /// What the link's thread uses. It ends with [`MainThread`], which the host outlives.
    struct Remote {
        core: Arc<Core>,
        host: HostSharedHandle<'static>,
    }

    impl Target for Remote {
        fn blocks(&self) -> u64 {
            self.core.blocks.load(Relaxed)
        }

        fn value(&self, index: usize, _: bool) -> f64 {
            self.core.values.get(index)
        }

        fn track(&self) -> Track {
            let track = self.core.track.lock();
            track.unwrap_or_else(PoisonError::into_inner).clone()
        }

        fn solo(&self, what: Option<tonal_alloy_dsp::Audition>) {
            self.core.solo.set(what);
        }
        fn movement(&self, band: usize) -> f64 {
            self.core.movement.get(band)
        }
        fn measure(&self, is_on: bool) {
            self.core.level.measure(is_on);
        }
        fn loudness(&self) -> Loudness {
            self.core.level.get()
        }
        fn other(&self) -> Option<Other> {
            self.core.other.get()
        }
        fn set_other(&self, other: Option<Other>) {
            self.core.other.set(other);
        }

        fn edit(&self, edit: Edit) {
            self.core.edit(edit);
            // without this a host that is not processing would not ask
            if let Some(params) = self.host.get_extension::<HostParams>() {
                params.request_flush(&self.host);
            }
        }

        fn new_timing(&self) -> Option<Timing> {
            self.core.latency.wanted(&self.core.values)
        }

        fn restart(&self) {
            self.host.request_restart();
        }
    }

    impl MainThread<'_> {
        /// Starts the link if there is none, and returns the number of this instance.
        pub fn link_up(&self) -> Result<u64, String> {
            let mut link = self.link.borrow_mut();
            if let Some(link) = &*link {
                return Ok(link.instance());
            }
            // SAFETY: only the lifetime changes. The handle is used by the link's thread alone,
            // which ends when `self` is dropped, before the host's end.
            let host = unsafe {
                std::mem::transmute::<HostSharedHandle<'_>, HostSharedHandle<'static>>(
                    self.shared.host,
                )
            };
            let core = self.shared.core.clone();
            let new = Link::new(Arc::new(Remote { core, host })).map_err(|e| e.to_string())?;
            Ok(link.insert(new).instance())
        }

        fn open_editor(&self) -> Result<(), String> {
            self.read_track();
            open_editor(self.link_up()?)
        }
    }

    impl PluginGuiImpl for MainThread<'_> {
        fn is_api_supported(&self, c: GuiConfiguration) -> bool {
            c.api_type == GuiApiType::WIN32 && !c.is_floating
        }

        fn get_preferred_api(&self) -> Option<GuiConfiguration<'_>> {
            Some(GuiConfiguration {
                api_type: GuiApiType::WIN32,
                is_floating: false,
            })
        }

        fn create(&self, c: GuiConfiguration) -> Result<(), PluginError> {
            if self.is_api_supported(c) {
                Ok(())
            } else {
                Err(PluginError::Message("only embedded Win32 windows"))
            }
        }

        fn destroy(&self) {
            self.window.take();
        }

        fn set_scale(&self, _: f64) -> Result<(), PluginError> {
            // Win32 windows know their own scale
            Err(PluginError::Message("the scale comes from Windows"))
        }

        fn get_size(&self) -> Option<GuiSize> {
            let (width, height) = window::size();
            Some(GuiSize {
                width: width as u32,
                height: height as u32,
            })
        }

        fn set_size(&self, _: GuiSize) -> Result<(), PluginError> {
            Ok(())
        }

        fn set_parent(&self, parent: Window) -> Result<(), PluginError> {
            let parent = parent
                .as_win32_hwnd()
                .ok_or(PluginError::Message("not a Win32 window"))?;
            let this: *const Self = self;
            // SAFETY: the window belongs to `self` and is gone before it.
            let this = unsafe { &*this };
            let on_press = Rc::new(move |owner| {
                if let Err(problem) = this.open_editor() {
                    window::tell(owner, &problem);
                }
            });
            // SAFETY: the host gives us its window on the main thread, and calls `destroy`
            // before it removes it.
            let window = unsafe { ButtonWindow::new(parent, crate::BUTTON, on_press) };
            self.window
                .replace(Some(window.ok_or(PluginError::Message("no window"))?));
            Ok(())
        }

        fn set_transient(&self, _: Window) -> Result<(), PluginError> {
            Ok(())
        }

        fn show(&self) -> Result<(), PluginError> {
            if let Some(w) = &*self.window.borrow() {
                w.set_visible(true);
            }
            Ok(())
        }

        fn hide(&self) -> Result<(), PluginError> {
            if let Some(w) = &*self.window.borrow() {
                w.set_visible(false);
            }
            Ok(())
        }
    }
}

clack_export_entry!(crate::factory::Entries);
