// SPDX-License-Identifier: AGPL-3.0-only
//! The CLAP side.

use crate::engine::Engine;
use crate::params::{BYPASS, COUNT, Values, index_of, param};
use clack_extensions::audio_ports::*;
use clack_extensions::params::*;
use clack_extensions::state::{PluginState, PluginStateImpl};
use clack_plugin::events::event_types::{
    ParamGestureBeginEvent, ParamGestureEndEvent, ParamValueEvent,
};
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::prelude::*;
use clack_plugin::stream::{InputStream, OutputStream};
use std::ffi::CStr;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub struct Shell;

/// What every thread sees.
pub struct Shared<'a> {
    values: Values,
    /// Changes made in the plugin's own window that the host has not heard of.
    unreported: [AtomicBool; COUNT],
    #[cfg_attr(not(windows), allow(dead_code))]
    host: HostSharedHandle<'a>,
}

impl<'a> PluginShared<'a> for Shared<'a> {}

pub struct MainThread<'a> {
    host: HostMainThreadHandle<'a>,
    shared: &'a Shared<'a>,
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
            .register::<PluginParams>()
            .register::<PluginState>();
        #[cfg(windows)]
        builder.register::<clack_extensions::gui::PluginGui>();
    }
}

impl DefaultPluginFactory for Shell {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new("io.github.nick6489.tonal-alloy", crate::NAME)
            .with_vendor(crate::VENDOR)
            .with_url(crate::URL)
            .with_version(crate::VERSION)
            .with_features([AUDIO_EFFECT, EQUALIZER, STEREO])
    }

    fn new_shared(host: HostSharedHandle<'_>) -> Result<Shared<'_>, PluginError> {
        Ok(Shared {
            values: Values::default(),
            unreported: [const { AtomicBool::new(false) }; COUNT],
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
            #[cfg(windows)]
            window: None.into(),
        })
    }
}

impl Shared<'_> {
    /// The parameter and value an event sets, if it sets one of ours.
    fn change(event: &UnknownEvent) -> Option<(usize, f64)> {
        let Some(CoreEventSpace::ParamValue(event)) = event.as_core_event() else {
            return None;
        };
        let index = index_of(event.param_id()?.get())?;
        Some((index, param(index).clap_to_plain(event.value())))
    }

    /// Reports our own changes as complete gestures, which hosts record as automation.
    fn report(&self, out: &mut OutputEvents) {
        for (i, unreported) in self.unreported.iter().enumerate() {
            if unreported.swap(false, Relaxed) {
                let id = ClapId::new(param(i).id());
                let value = param(i).to_clap(self.values.get(i));
                // a full queue loses the report, not the value
                let _ = out.try_push(ParamGestureBeginEvent::new(0, id));
                let _ = out.try_push(ParamValueEvent::new(0, id, Pckn::match_all(), value));
                let _ = out.try_push(ParamGestureEndEvent::new(0, id));
            }
        }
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
        _: &MainThread<'a>,
        shared: &'a Shared<'a>,
        config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            shared,
            engine: Engine::new(config.sample_rate, &shared.values),
        })
    }

    fn process(
        &mut self,
        _: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        self.engine.follow(&self.shared.values);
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
        self.shared.report(events.output);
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
            let Some((i, value)) = Shared::change(event) else {
                continue;
            };
            let at = (event.header().time() as usize).clamp(done, len);
            process(
                &mut self.engine,
                &mut io.each_mut().map(|c| &mut c[done..at]),
            );
            done = at;
            self.shared.values.set(i, value);
            self.engine.apply(i, value);
        }
        process(&mut self.engine, &mut io.each_mut().map(|c| &mut c[done..]));
    }
}

impl PluginAudioProcessorParams for Processor<'_> {
    fn flush(&mut self, input: &InputEvents, output: &mut OutputEvents) {
        self.shared.flush(input, output);
    }
}

impl PluginAudioPortsImpl for MainThread<'_> {
    fn count(&self, _: bool) -> u32 {
        1
    }

    fn get(&self, index: u32, _: bool, writer: &mut AudioPortInfoWriter) {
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
        let mut flags = ParamInfoFlags::IS_AUTOMATABLE;
        if p.steps() > 0 {
            flags |= ParamInfoFlags::IS_STEPPED | ParamInfoFlags::IS_ENUM;
        }
        if index == BYPASS {
            flags |= ParamInfoFlags::IS_BYPASS;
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
        Some(param(i).to_clap(self.shared.values.get(i)))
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
        self.shared.flush(input, output);
    }
}

impl PluginStateImpl for MainThread<'_> {
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        output.write_all(&self.shared.values.save())?;
        Ok(())
    }

    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        let mut state = Vec::new();
        input.read_to_end(&mut state)?;
        if !self.shared.values.load(&state) {
            return Err(PluginError::Message("not a Tonal Alloy state"));
        }
        // the host reads the values again only when told to
        if let Some(params) = self.host.get_extension::<HostParams>() {
            params.rescan(&self.host, ParamRescanFlags::VALUES);
        }
        Ok(())
    }
}

#[cfg(windows)]
mod gui {
    use super::*;
    use crate::window::{self, ButtonWindow};
    use clack_extensions::gui::*;
    use std::rc::Rc;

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
            let shared = self.shared;
            let on_press = Rc::new(move |owner| {
                if window::ask(owner, crate::QUESTION) {
                    for (i, plain) in crate::EXAMPLE {
                        shared.values.set(i, plain);
                        shared.unreported[i].store(true, Relaxed);
                    }
                    if let Some(params) = shared.host.get_extension::<HostParams>() {
                        params.request_flush(&shared.host);
                    }
                }
            });
            // SAFETY: the host gives us its window on the main thread, and calls `destroy`
            // before it removes it.
            let window = unsafe { ButtonWindow::new(parent, "Edit in Tonal Alloy", on_press) };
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

clack_export_entry!(SinglePluginEntry<Shell>);
