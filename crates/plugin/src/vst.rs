// SPDX-License-Identifier: AGPL-3.0-only
//! The VST3 side. One object is both the processor and the controller, so that they share the
//! state without sending each other messages.
//!
//! Every function here is called by the host through a C interface. Its pointers are valid for
//! the call, its user interface calls come from one thread, and it does not activate or set up
//! the plugin while it processes. That is the contract of VST3, and what the unsafe blocks in
//! this file rely on.
#![allow(non_snake_case, clippy::undocumented_unsafe_blocks)]

use crate::engine::{Engine, Exchange, Latency, Level, Movement, Solo, Spare, Timing};
use crate::params::{BYPASS, COUNT, Other, Param, Values, index_of, param};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::ffi::{c_char, c_void};
use std::rc::Rc;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use tonal_alloy_dsp::BAND_COUNT;
#[cfg(windows)]
use tonal_alloy_protocol::Edit;
use tonal_alloy_protocol::Track;
use vst3::Steinberg::Vst::ChannelContext::{
    IInfoListener, IInfoListenerTrait, kChannelIndexKey, kChannelNameKey,
};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, uid};

const CLASS_ID: TUID = {
    let [a, b, c, d] = crate::VST3_CLASS;
    uid(a, b, c, d)
};

/// What every thread sees.
#[derive(Default)]
struct Shared {
    /// The values the processor has.
    values: Values,
    /// The values as the host shows them. Playing back automation, a host tells the interface
    /// later than the processor, so these must not lead back into the audio.
    shown: Values,
    /// Between activation and deactivation the processor gets its values from the host.
    is_active: AtomicBool,
    blocks: AtomicU64,
    track: Mutex<Track>,
    solo: Solo,
    movement: Movement,
    level: Level,
    other: Spare,
    latency: Latency,
    /// The lookahead and the phase for the audio thread. REAPER 7.86 asks for a new latency, but
    /// does not restart the plugin for it as other hosts do, so both have to change while the sound
    /// goes on.
    lookahead: AtomicU32,
    phase: Exchange,
    /// Whether the latency is to be changed.
    #[cfg(windows)]
    wants_restart: AtomicBool,
    /// What the editor did, for the thread of the user interface to pass on.
    #[cfg(windows)]
    edits: Mutex<Vec<Edit>>,
    #[cfg(windows)]
    waker: Mutex<Option<crate::window::Waker>>,
}

/// What belongs to the thread of the user interface.
struct Interface {
    /// First, because it uses the others from its own thread until it ends.
    #[cfg(windows)]
    link: RefCell<Option<crate::link::Link>>,
    #[cfg(windows)]
    messenger: RefCell<Option<crate::window::Messenger<'static>>>,
    #[cfg(windows)]
    shared: Arc<Shared>,
    handler: RefCell<Option<ComPtr<IComponentHandler>>>,
}

struct Component {
    shared: Arc<Shared>,
    interface: Rc<Interface>,
    engine: UnsafeCell<Option<Engine>>,
    sample_rate: Cell<f64>,
    channels: Cell<i32>,
    /// Of the sidechain; 0 if the host does not want one.
    side_channels: Cell<i32>,
    max_frames: Cell<i32>,
}

impl Class for Component {
    type Interfaces = (
        IComponent,
        IAudioProcessor,
        IProcessContextRequirements,
        IEditController,
        IUnitInfo,
        IInfoListener,
    );
}

impl Component {
    fn new() -> Self {
        let shared = Arc::new(Shared::default());
        Self {
            shared: shared.clone(),
            interface: Rc::new(Interface {
                #[cfg(windows)]
                link: None.into(),
                #[cfg(windows)]
                messenger: None.into(),
                #[cfg(windows)]
                shared,
                handler: None.into(),
            }),
            engine: UnsafeCell::new(None),
            sample_rate: Cell::new(48_000.0),
            channels: Cell::new(2),
            side_channels: Cell::new(2),
            max_frames: Cell::new(MIN_FRAMES),
        }
    }
}

/// Room for a sidechain even in hosts that announce short blocks and send longer ones.
const MIN_FRAMES: i32 = 8192;

fn arrangement(channels: i32) -> SpeakerArrangement {
    match channels {
        0 => SpeakerArr::kEmpty,
        1 => SpeakerArr::kMono,
        _ => SpeakerArr::kStereo,
    }
}

fn channels_of(arrangement: SpeakerArrangement) -> Option<i32> {
    (0..=2).find(|n| self::arrangement(*n) == arrangement)
}

impl IPluginBaseTrait for Component {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        #[cfg(windows)]
        self.interface.start();
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        #[cfg(windows)]
        self.interface.stop();
        self.interface.handler.take();
        kResultOk
    }
}

impl IComponentTrait for Component {
    unsafe fn getControllerClassId(&self, _: *mut TUID) -> tresult {
        // no separate controller: the host asks this object
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kNotImplemented
    }

    unsafe fn getBusCount(&self, media: MediaType, direction: BusDirection) -> int32 {
        if media != MediaTypes_::kAudio as MediaType {
            return 0;
        }
        // the second input is the sidechain
        if direction == BusDirections_::kInput as BusDirection {
            2
        } else {
            1
        }
    }

    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: int32,
        info: *mut BusInfo,
    ) -> tresult {
        let count = unsafe { self.getBusCount(media, direction) };
        if !(0..count).contains(&index) || info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.mediaType = media;
        info.direction = direction;
        let is_input = direction == BusDirections_::kInput as BusDirection;
        if index == 1 {
            info.channelCount = self.side_channels.get();
            info.busType = BusTypes_::kAux as BusType;
            info.flags = 0;
            copy_wide("Sidechain", &mut info.name);
            return kResultOk;
        }
        info.channelCount = self.channels.get();
        info.busType = BusTypes_::kMain as BusType;
        info.flags = BusInfo_::BusFlags_::kDefaultActive as uint32;
        copy_wide(if is_input { "Input" } else { "Output" }, &mut info.name);
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        media: MediaType,
        direction: BusDirection,
        index: int32,
        _: TBool,
    ) -> tresult {
        if (0..unsafe { self.getBusCount(media, direction) }).contains(&index) {
            kResultOk
        } else {
            kInvalidArgument
        }
    }

    unsafe fn setActive(&self, active: TBool) -> tresult {
        let engine = (active != 0).then(|| {
            let frames = self.max_frames.get() as usize;
            Engine::new(self.sample_rate.get(), frames, &self.shared.values)
        });
        let running = engine.as_ref().map(|e| (self.sample_rate.get(), e));
        self.shared.latency.set(running);
        let timing = Timing::of(&self.shared.values, self.sample_rate.get());
        self.shared.lookahead.store(timing.lookahead, Relaxed);
        self.shared.phase.clear();
        self.shared.is_active.store(active != 0, Relaxed);
        #[cfg(windows)]
        if active != 0 {
            // without a link everything but the editor works
            let _ = self.interface.link_up();
        }
        unsafe { *self.engine.get() = engine };
        kResultOk
    }

    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        let Some(state) = (unsafe { read_all(stream) }) else {
            return kInvalidArgument;
        };
        if !self.shared.values.load(&state) {
            return kResultFalse;
        }
        self.shared.shown.load(&state);
        self.shared.other.set(Other::load(&state));
        kResultOk
    }

    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        unsafe { write_all(stream, &self.shared.other.save(&self.shared.values)) }
    }
}

impl IAudioProcessorTrait for Component {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        input_count: int32,
        outputs: *mut SpeakerArrangement,
        output_count: int32,
    ) -> tresult {
        if !(1..=2).contains(&input_count) || output_count != 1 {
            return kResultFalse;
        }
        let (input, output) = unsafe { (*inputs, *outputs) };
        let side = if input_count == 2 {
            channels_of(unsafe { *inputs.add(1) })
        } else {
            Some(0)
        };
        match (channels_of(input), side) {
            (Some(channels @ 1..), Some(side)) if input == output => {
                self.channels.set(channels);
                self.side_channels.set(side);
                kResultTrue
            }
            _ => kResultFalse,
        }
    }

    unsafe fn getBusArrangement(
        &self,
        direction: BusDirection,
        index: int32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        let audio = MediaTypes_::kAudio as MediaType;
        let count = unsafe { self.getBusCount(audio, direction) };
        if !(0..count).contains(&index) || arrangement.is_null() {
            return kInvalidArgument;
        }
        let channels = if index == 1 {
            &self.side_channels
        } else {
            &self.channels
        };
        unsafe { *arrangement = self::arrangement(channels.get()) };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as int32
            || size == SymbolicSampleSizes_::kSample64 as int32
        {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        let shared = &self.shared;
        // before the start, what it will be
        let next = || Timing::of(&shared.values, self.sample_rate.get()).latency();
        shared.latency.get().unwrap_or_else(next)
    }

    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        let rate = unsafe { (*setup).sampleRate };
        if !(rate.is_finite() && rate > 0.0) {
            return kInvalidArgument;
        }
        self.sample_rate.set(rate);
        let frames = unsafe { (*setup).maxSamplesPerBlock };
        self.max_frames.set(frames.max(MIN_FRAMES));
        kResultOk
    }

    unsafe fn setProcessing(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let data = unsafe { &mut *data };
        let changes = unsafe { ComRef::from_raw(data.inputParameterChanges) };
        let Some(engine) = (unsafe { &mut *self.engine.get() }) else {
            return kNotInitialized;
        };
        self.shared.blocks.fetch_add(1, Relaxed);
        engine.follow(&self.shared.values);
        engine.solo(self.shared.solo.get());
        self.shared.level.instruct(engine);
        engine.set_lookahead(self.shared.lookahead.load(Relaxed));
        engine.exchange_phase(&self.shared.phase);
        unsafe {
            if data.symbolicSampleSize == SymbolicSampleSizes_::kSample64 as int32 {
                listen(engine, data, |bus| bus.__field0.channelBuffers64);
                let io = outputs(data, |bus| bus.__field0.channelBuffers64);
                self.run(engine, changes, io, data.numSamples, Engine::process);
            } else {
                listen(engine, data, |bus| bus.__field0.channelBuffers32);
                let io = outputs(data, |bus| bus.__field0.channelBuffers32);
                self.run(engine, changes, io, data.numSamples, Engine::process_single);
            }
        }
        self.shared.movement.report(engine);
        self.shared.level.report(engine);
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        // filters ring; a second covers all but the sharpest of the lowest
        self.sample_rate.get() as uint32
    }
}

/// Gives the engine the sidechain, if the host sends one.
unsafe fn listen<S: Copy + Into<f64>>(
    engine: &mut Engine,
    data: &ProcessData,
    buffers: fn(&AudioBusBuffers) -> *mut *mut S,
) {
    let len = data.numSamples.max(0) as usize;
    let mut sound: [&[S]; 2] = [&[], &[]];
    let mut count = 0;
    if data.numInputs >= 2 && !data.inputs.is_null() {
        unsafe {
            let bus = &*data.inputs.add(1);
            let from = buffers(bus);
            let channels = bus.numChannels.clamp(0, 2) as usize;
            if !from.is_null() && (0..channels).all(|c| !(*from.add(c)).is_null()) {
                for (c, sound) in sound[..channels].iter_mut().enumerate() {
                    *sound = slice::from_raw_parts(*from.add(c), len);
                }
                count = channels;
            }
        }
    }
    engine.side.fill(sound[..count].iter().copied(), len);
}

/// The output channels, already holding the input; empty if the host only sends parameters.
unsafe fn outputs<'a, S: Copy>(
    data: &ProcessData,
    buffers: fn(&AudioBusBuffers) -> *mut *mut S,
) -> ([&'a mut [S]; 2], usize) {
    let mut out: [&mut [S]; 2] = [&mut [], &mut []];
    if data.numInputs < 1 || data.numOutputs < 1 || data.numSamples < 1 {
        return (out, 0);
    }
    unsafe {
        let (input, output) = (&*data.inputs, &mut *data.outputs);
        output.silenceFlags = 0;
        let count = input.numChannels.min(output.numChannels).clamp(0, 2) as usize;
        let (from, to) = (buffers(input), buffers(output));
        if from.is_null() || to.is_null() {
            return (out, 0);
        }
        let len = data.numSamples as usize;
        for (c, out) in out[..count].iter_mut().enumerate() {
            let (from, to) = (*from.add(c), *to.add(c));
            if from.is_null() || to.is_null() {
                return ([&mut [], &mut []], 0);
            }
            // the two may be the same buffer
            std::ptr::copy(from, to, len);
            *out = slice::from_raw_parts_mut(to, len);
        }
        (out, count)
    }
}

impl Component {
    /// Processes up to each parameter change, then applies it.
    unsafe fn run<S>(
        &self,
        engine: &mut Engine,
        changes: Option<ComRef<IParameterChanges>>,
        (mut io, count): ([&mut [S]; 2], usize),
        samples: int32,
        process: fn(&mut Engine, &mut [&mut [S]]),
    ) {
        let samples = samples.max(0);
        let mut piece = |engine: &mut Engine, from: int32, to: int32| {
            if count > 0 {
                let mut io = io.each_mut();
                let mut pieces = io
                    .each_mut()
                    .map(|c| c.get_mut(from as usize..to as usize).unwrap_or_default());
                process(engine, &mut pieces[..count]);
            }
        };
        let mut done = 0;
        if let Some(changes) = changes {
            // the next point of each queue; a host sends at most one queue per parameter
            let mut next_point = [0; COUNT];
            let queues = unsafe { changes.getParameterCount() }.clamp(0, COUNT as int32);
            // the parameter, sample offset and normalized value of a queue's next point
            let peek = |queue: usize, point: int32| unsafe {
                let queue = ComRef::from_raw(changes.getParameterData(queue as int32))?;
                let (mut at, mut value) = (0, 0.0);
                if point >= queue.getPointCount()
                    || queue.getPoint(point, &mut at, &mut value) != kResultTrue
                {
                    return None;
                }
                Some((queue.getParameterId(), at.max(0), value))
            };
            loop {
                let next = (0..queues as usize)
                    .filter_map(|q| peek(q, next_point[q]))
                    .map(|(_, at, _)| at)
                    .min();
                let Some(next) = next else { break };
                let at = next.clamp(done, samples);
                piece(engine, done, at);
                done = at;
                for q in 0..queues as usize {
                    while let Some((id, at, normalized)) = peek(q, next_point[q])
                        && at <= next
                    {
                        next_point[q] += 1;
                        if let Some(i) = index_of(id) {
                            let plain = param(i).to_plain(normalized);
                            self.shared.values.set(i, plain);
                            engine.apply(i, plain);
                        }
                    }
                }
            }
        }
        piece(engine, done, samples);
    }
}

impl IProcessContextRequirementsTrait for Component {
    unsafe fn getProcessContextRequirements(&self) -> uint32 {
        0
    }
}

impl IEditControllerTrait for Component {
    unsafe fn setComponentState(&self, _: *mut IBStream) -> tresult {
        // the same object already has it
        kResultOk
    }

    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        COUNT as int32
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        if !(0..COUNT as int32).contains(&index) {
            return kInvalidArgument;
        }
        let p = param(index as usize);
        let info = unsafe { &mut *info };
        info.id = p.id();
        copy_wide(&p.name(), &mut info.title);
        copy_wide(&p.name(), &mut info.shortTitle);
        copy_wide(p.field.unit, &mut info.units);
        info.stepCount = p.steps() as int32;
        info.defaultNormalizedValue = p.to_normalized(p.field.default);
        info.unitId = p.band.map_or(kRootUnitId, |b| b as int32 + 1);
        info.flags = 0;
        if p.is_automatable() {
            info.flags |= ParameterInfo_::ParameterFlags_::kCanAutomate as int32;
        }
        if p.steps() > 1 {
            info.flags |= ParameterInfo_::ParameterFlags_::kIsList as int32;
        }
        if p.index == BYPASS {
            info.flags |= ParameterInfo_::ParameterFlags_::kIsBypass as int32;
        }
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        id: ParamID,
        normalized: ParamValue,
        string: *mut String128,
    ) -> tresult {
        let Some(p) = by_id(id) else {
            return kInvalidArgument;
        };
        copy_wide(&p.format(p.to_plain(normalized)), unsafe { &mut *string });
        kResultOk
    }

    unsafe fn getParamValueByString(
        &self,
        id: ParamID,
        string: *mut TChar,
        normalized: *mut ParamValue,
    ) -> tresult {
        let Some(p) = by_id(id) else {
            return kInvalidArgument;
        };
        // the interface gives no length, but its strings have at most 128 units
        let mut units = [0 as TChar; 128];
        for (i, unit) in units.iter_mut().enumerate() {
            *unit = unsafe { *string.add(i) };
            if *unit == 0 {
                break;
            }
        }
        let text = read_wide(&units);
        let Some(plain) = p.parse(&text) else {
            return kResultFalse;
        };
        unsafe { *normalized = p.to_normalized(plain) };
        kResultOk
    }

    unsafe fn normalizedParamToPlain(&self, id: ParamID, normalized: ParamValue) -> ParamValue {
        by_id(id).map_or(0.0, |p| p.to_plain(normalized))
    }

    unsafe fn plainParamToNormalized(&self, id: ParamID, plain: ParamValue) -> ParamValue {
        by_id(id).map_or(0.0, |p| p.to_normalized(plain))
    }

    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        index_of(id).map_or(0.0, |i| param(i).to_normalized(self.shared.shown.get(i)))
    }

    unsafe fn setParamNormalized(&self, id: ParamID, normalized: ParamValue) -> tresult {
        let Some(i) = index_of(id) else {
            return kInvalidArgument;
        };
        self.shared.show(i, param(i).to_plain(normalized));
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        let handler = unsafe { ComRef::from_raw(handler) }.map(|h| h.to_com_ptr());
        self.interface.handler.replace(handler);
        kResultOk
    }

    unsafe fn createView(&self, name: FIDString) -> *mut IPlugView {
        #[cfg(windows)]
        if !name.is_null() && unsafe { std::ffi::CStr::from_ptr(name) } == c"editor" {
            let view = view::View::new(self.interface.clone());
            if let Some(view) = ComWrapper::new(view).to_com_ptr::<IPlugView>() {
                return view.into_raw();
            }
        }
        let _ = name;
        std::ptr::null_mut()
    }
}

impl Shared {
    /// Takes over a value on the side of the user interface.
    fn show(&self, index: usize, plain: f64) {
        self.shown.set(index, plain);
        // an inactive processor would not hear of it, and the state is saved from its values. What
        // is not automated has no other source, and not every host passes it to the processor
        if !self.is_active.load(Relaxed) || !param(index).is_automatable() {
            self.values.set(index, plain);
        }
    }
}

impl IInfoListenerTrait for Component {
    unsafe fn setChannelContextInfos(&self, list: *mut IAttributeList) -> tresult {
        let Some(list) = (unsafe { ComRef::from_raw(list) }) else {
            return kInvalidArgument;
        };
        let track = self.shared.track.lock();
        let mut track = track.unwrap_or_else(PoisonError::into_inner);
        // a host may send only what has changed
        let mut name = [0 as TChar; 128];
        let size = size_of_val(&name) as uint32;
        if unsafe { list.getString(kChannelNameKey, name.as_mut_ptr(), size) } == kResultTrue {
            track.name = read_wide(&name);
        }
        let mut number = 0;
        if unsafe { list.getInt(kChannelIndexKey, &mut number) } == kResultTrue {
            track.number = number.try_into().unwrap_or(0);
        }
        kResultOk
    }
}

fn by_id(id: ParamID) -> Option<Param> {
    index_of(id).map(param)
}

/// One unit per band, which hosts may show as groups, below the root unit.
impl IUnitInfoTrait for Component {
    unsafe fn getUnitCount(&self) -> int32 {
        BAND_COUNT as int32 + 1
    }

    unsafe fn getUnitInfo(&self, index: int32, info: *mut UnitInfo) -> tresult {
        if !(0..=BAND_COUNT as int32).contains(&index) || info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.id = index;
        info.programListId = kNoProgramListId;
        if index == kRootUnitId {
            info.parentUnitId = kNoParentUnitId;
            copy_wide("Equalizer", &mut info.name);
        } else {
            info.parentUnitId = kRootUnitId;
            copy_wide(&format!("Band {index}"), &mut info.name);
        }
        kResultOk
    }

    unsafe fn getProgramListCount(&self) -> int32 {
        0
    }

    unsafe fn getProgramListInfo(&self, _: int32, _: *mut ProgramListInfo) -> tresult {
        kResultFalse
    }

    unsafe fn getProgramName(&self, _: ProgramListID, _: int32, _: *mut String128) -> tresult {
        kResultFalse
    }

    unsafe fn getProgramInfo(
        &self,
        _: ProgramListID,
        _: int32,
        _: vst3::Steinberg::Vst::CString,
        _: *mut String128,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: int32) -> tresult {
        kResultFalse
    }

    unsafe fn getProgramPitchName(
        &self,
        _: ProgramListID,
        _: int32,
        _: int16,
        _: *mut String128,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn getSelectedUnit(&self) -> UnitID {
        kRootUnitId
    }

    unsafe fn selectUnit(&self, _: UnitID) -> tresult {
        kResultOk
    }

    unsafe fn getUnitByBus(
        &self,
        _: MediaType,
        _: BusDirection,
        _: int32,
        _: int32,
        _: *mut UnitID,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn setUnitProgramData(&self, _: int32, _: int32, _: *mut IBStream) -> tresult {
        kResultFalse
    }
}

#[cfg(windows)]
mod view {
    use super::*;
    use crate::link::{Link, Target, open_editor};
    use crate::window::{self, ButtonWindow, Messenger};
    use std::ffi::CStr;

    pub struct View {
        interface: Rc<Interface>,
        window: RefCell<Option<ButtonWindow<'static>>>,
    }

    impl View {
        pub fn new(interface: Rc<Interface>) -> Self {
            Self {
                interface,
                window: None.into(),
            }
        }
    }

    impl Class for View {
        type Interfaces = (IPlugView,);
    }

    impl Target for Shared {
        fn blocks(&self) -> u64 {
            self.blocks.load(Relaxed)
        }

        fn value(&self, index: usize, is_running: bool) -> f64 {
            // only the processor hears automation for certain, and only while it runs
            let from = if is_running {
                &self.values
            } else {
                &self.shown
            };
            from.get(index)
        }

        fn track(&self) -> Track {
            let track = self.track.lock();
            track.unwrap_or_else(PoisonError::into_inner).clone()
        }

        fn solo(&self, what: Option<tonal_alloy_dsp::Audition>) {
            self.solo.set(what);
        }
        fn movement(&self, band: usize) -> f64 {
            self.movement.get(band)
        }
        fn measure(&self, is_on: bool) {
            self.level.measure(is_on);
        }
        fn loudness(&self) -> tonal_alloy_protocol::Loudness {
            self.level.get()
        }
        fn other(&self) -> Option<Other> {
            self.other.get()
        }
        fn set_other(&self, other: Option<Other>) {
            self.other.set(other);
        }

        fn edit(&self, edit: Edit) {
            let edits = self.edits.lock();
            edits.unwrap_or_else(PoisonError::into_inner).push(edit);
            self.wake();
        }

        fn new_timing(&self) -> Option<Timing> {
            // this comes round all the time, which the audio thread's leftovers need, too
            self.phase.collect();
            self.latency.wanted(&self.values)
        }

        fn restart(&self) {
            self.wants_restart.store(true, Relaxed);
            self.wake();
        }
    }

    impl Shared {
        /// Lets the thread of the user interface look at what there is to do.
        fn wake(&self) {
            let waker = self.waker.lock();
            if let Some(waker) = *waker.unwrap_or_else(PoisonError::into_inner) {
                waker.wake();
            }
        }
    }

    impl Interface {
        pub fn start(self: &Rc<Self>) {
            let this = Rc::downgrade(self);
            let messenger = Messenger::new(move || {
                if let Some(this) = this.upgrade() {
                    this.pass_on_edits();
                    this.pass_on_restart();
                }
            });
            *self
                .shared
                .waker
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = messenger.as_ref().map(Messenger::waker);
            self.messenger.replace(messenger);
        }

        pub fn stop(&self) {
            self.link.take();
            self.messenger.take();
        }

        /// Hosts accept edits from the thread of the user interface only.
        fn pass_on_edits(&self) {
            let edits = {
                let edits = self.shared.edits.lock();
                std::mem::take(&mut *edits.unwrap_or_else(PoisonError::into_inner))
            };
            let handler = self.handler.borrow().clone();
            for edit in edits {
                let (Edit::Begin { id } | Edit::Set { id, .. } | Edit::End { id }) = edit;
                let Some(i) = index_of(id) else { continue };
                if let Edit::Set { value, .. } = edit {
                    self.shared.show(i, value);
                }
                let Some(handler) = &handler else { continue };
                unsafe {
                    match edit {
                        Edit::Begin { .. } => handler.beginEdit(id),
                        Edit::Set { value, .. } => {
                            handler.performEdit(id, param(i).to_normalized(value))
                        }
                        Edit::End { .. } => handler.endEdit(id),
                    };
                }
            }
        }

        /// Changes the latency, and lets the host ask for it.
        fn pass_on_restart(&self) {
            let shared = &self.shared;
            let handler = self.handler.borrow().clone();
            if shared.wants_restart.swap(false, Relaxed)
                && let Some(handler) = handler
                && let Some((rate, before, after)) = shared.latency.change(&shared.values)
            {
                shared.lookahead.store(after.lookahead, Relaxed);
                if before.half != after.half {
                    shared.phase.offer(after.linear_phase(rate));
                }
                unsafe { handler.restartComponent(RestartFlags_::kLatencyChanged as int32) };
            }
        }

        /// Starts the link if there is none, and returns the number of this instance.
        pub fn link_up(&self) -> Result<u64, String> {
            let mut link = self.link.borrow_mut();
            if let Some(link) = &*link {
                return Ok(link.instance());
            }
            let new = Link::new(self.shared.clone()).map_err(|e| e.to_string())?;
            Ok(link.insert(new).instance())
        }

        fn open_editor(&self) -> Result<(), String> {
            open_editor(self.link_up()?)
        }
    }

    impl IPlugViewTrait for View {
        unsafe fn isPlatformTypeSupported(&self, kind: FIDString) -> tresult {
            let ours = unsafe { CStr::from_ptr(kPlatformTypeHWND) };
            if !kind.is_null() && unsafe { CStr::from_ptr(kind) } == ours {
                kResultTrue
            } else {
                kResultFalse
            }
        }

        unsafe fn attached(&self, parent: *mut c_void, kind: FIDString) -> tresult {
            if unsafe { self.isPlatformTypeSupported(kind) } != kResultTrue || parent.is_null() {
                return kInvalidArgument;
            }
            let interface = self.interface.clone();
            let on_press = Rc::new(move |owner| {
                if let Err(problem) = interface.open_editor() {
                    window::tell(owner, &problem);
                }
            });
            let window = unsafe { ButtonWindow::new(parent, crate::BUTTON, on_press) };
            let created = window.is_some();
            self.window.replace(window);
            if created { kResultOk } else { kResultFalse }
        }

        unsafe fn removed(&self) -> tresult {
            self.window.take();
            kResultOk
        }

        unsafe fn onWheel(&self, _: f32) -> tresult {
            kResultFalse
        }

        // keys reach the button as ordinary window messages
        unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
            kResultFalse
        }

        unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
            kResultFalse
        }

        unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
            if size.is_null() {
                return kInvalidArgument;
            }
            let (right, bottom) = window::size();
            unsafe {
                *size = ViewRect {
                    left: 0,
                    top: 0,
                    right,
                    bottom,
                }
            };
            kResultOk
        }

        unsafe fn onSize(&self, _: *mut ViewRect) -> tresult {
            kResultOk
        }

        unsafe fn onFocus(&self, _: TBool) -> tresult {
            kResultOk
        }

        unsafe fn setFrame(&self, _: *mut IPlugFrame) -> tresult {
            kResultOk
        }

        unsafe fn canResize(&self) -> tresult {
            kResultFalse
        }

        unsafe fn checkSizeConstraint(&self, size: *mut ViewRect) -> tresult {
            unsafe { self.getSize(size) }
        }
    }
}

/// The largest state we accept. Ours are a few dozen bytes.
const MAX_STATE: usize = 1 << 20;

unsafe fn read_all(stream: *mut IBStream) -> Option<Vec<u8>> {
    let stream = unsafe { ComRef::from_raw(stream) }?;
    let mut all = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let mut got = 0;
        let size = buffer.len() as int32;
        let result = unsafe { stream.read(buffer.as_mut_ptr().cast(), size, &mut got) };
        // at the end some hosts report success with nothing read, and others a failure
        if result != kResultOk || got <= 0 {
            return Some(all);
        }
        all.extend_from_slice(&buffer[..(got as usize).min(buffer.len())]);
        if all.len() > MAX_STATE {
            return None;
        }
    }
}

unsafe fn write_all(stream: *mut IBStream, bytes: &[u8]) -> tresult {
    let Some(stream) = (unsafe { ComRef::from_raw(stream) }) else {
        return kInvalidArgument;
    };
    let mut written = 0;
    let len = bytes.len() as int32;
    let result = unsafe { stream.write(bytes.as_ptr().cast_mut().cast(), len, &mut written) };
    if result == kResultOk && written == len {
        kResultOk
    } else {
        kResultFalse
    }
}

/// The text up to the first zero.
#[allow(clippy::unnecessary_cast)] // the type differs between platforms
fn read_wide(units: &[TChar]) -> String {
    let units = units.iter().map(|u| *u as u16).take_while(|u| *u != 0);
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn copy_wide(text: &str, to: &mut [TChar]) {
    let last = to.len() - 1;
    let units = text.encode_utf16().chain(std::iter::repeat(0));
    for (to, unit) in to[..last].iter_mut().zip(units) {
        *to = unit as TChar;
    }
    to[last] = 0;
}

fn copy_narrow(text: &str, to: &mut [c_char]) {
    let last = to.len() - 1;
    let bytes = text.bytes().chain(std::iter::repeat(0));
    for (to, byte) in to[..last].iter_mut().zip(bytes) {
        *to = byte as c_char;
    }
    to[last] = 0;
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}

const CATEGORY: &str = "Audio Module Class";

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let info = unsafe { &mut *info };
        copy_narrow(crate::VENDOR, &mut info.vendor);
        copy_narrow(crate::URL, &mut info.url);
        copy_narrow("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        1
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.cid = CLASS_ID;
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_narrow(CATEGORY, &mut info.category);
        copy_narrow(crate::NAME, &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        class: FIDString,
        interface: FIDString,
        object: *mut *mut c_void,
    ) -> tresult {
        unsafe {
            *object = std::ptr::null_mut();
            if *class.cast::<TUID>() != CLASS_ID {
                return kInvalidArgument;
            }
            let Some(component) = ComWrapper::new(Component::new()).to_com_ptr::<FUnknown>() else {
                return kInternalError;
            };
            let raw = component.as_ptr();
            ((*(*raw).vtbl).queryInterface)(raw, interface.cast(), object)
        }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.cid = CLASS_ID;
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_narrow(CATEGORY, &mut info.category);
        copy_narrow(crate::NAME, &mut info.name);
        info.classFlags = 0;
        copy_narrow("Fx|EQ", &mut info.subCategories);
        copy_narrow(crate::VENDOR, &mut info.vendor);
        copy_narrow(crate::VERSION, &mut info.version);
        copy_narrow("VST 3.7", &mut info.sdkVersion);
        kResultOk
    }
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .map_or(std::ptr::null_mut(), ComPtr::into_raw)
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn InitDll() -> bool {
    true
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn ExitDll() -> bool {
    true
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
extern "system" fn bundleEntry(_: *mut c_void) -> bool {
    true
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
extern "system" fn bundleExit() -> bool {
    true
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
extern "system" fn ModuleEntry(_: *mut c_void) -> bool {
    true
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
extern "system" fn ModuleExit() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 64-bit block goes through without ever becoming 32-bit.
    #[test]
    fn sixty_four_bits_survive() {
        unsafe {
            let component = ComWrapper::new(Component::new());
            let processor = component.to_com_ptr::<IAudioProcessor>().unwrap();
            assert_eq!(
                processor.canProcessSampleSize(SymbolicSampleSizes_::kSample64 as int32),
                kResultTrue
            );
            component.setActive(1);
            // less than a 32-bit sample can tell from 0.5
            let input = vec![0.5 + 1e-12; 4096];
            let mut output = vec![0.0f64; 4096];
            let mut from = [input.as_ptr().cast_mut(); 1];
            let mut to = [output.as_mut_ptr(); 1];
            let bus = |channels: *mut *mut f64| AudioBusBuffers {
                numChannels: 1,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 {
                    channelBuffers64: channels,
                },
            };
            let (mut i, mut o) = (bus(from.as_mut_ptr()), bus(to.as_mut_ptr()));
            let mut data: ProcessData = std::mem::zeroed();
            data.symbolicSampleSize = SymbolicSampleSizes_::kSample64 as int32;
            data.numSamples = 4096;
            data.numInputs = 1;
            data.numOutputs = 1;
            data.inputs = &mut i;
            data.outputs = &mut o;
            assert_eq!(processor.process(&mut data), kResultOk);
            assert!((output[4095] - input[0]).abs() < 1e-15);
        }
    }

    /// The host finds the controller on the same object.
    #[test]
    fn the_component_is_its_own_controller() {
        let component = ComWrapper::new(Component::new());
        let processor = component.to_com_ptr::<IComponent>().unwrap();
        let controller = processor.cast::<IEditController>().unwrap();
        unsafe {
            assert_eq!(controller.getParameterCount(), COUNT as int32);
            assert_eq!(controller.getParamNormalized(1), 0.5);
        }
    }
}
