// SPDX-License-Identifier: AGPL-3.0-only
//! The smallest host that can load a VST3 plugin, set it and run sound through it.
//!
//! Everything happens on one thread. The unsafe blocks rely on what VST3 promises: pointers are
//! valid for the call they are passed to, and an object lives until it is released.
#![allow(non_snake_case)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::error::Error;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The most samples in one block, and how many there are unless something else is asked for.
pub const BLOCK: usize = 512;

/// What a plugin asks about the program it is in.
struct Application;

impl Class for Application {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for Application {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let name = unsafe { &mut *name };
        name.fill(0);
        for (to, from) in name.iter_mut().zip("Null test".encode_utf16()) {
            *to = from as TChar;
        }
        kResultOk
    }

    unsafe fn createInstance(&self, _: *mut TUID, _: *mut TUID, _: *mut *mut c_void) -> tresult {
        kNotImplemented
    }
}

/// Takes what a plugin reports, which a host without a window has no use for.
struct Handler;

impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, _: ParamID, _: ParamValue) -> tresult {
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, _: int32) -> tresult {
        kResultOk
    }
}

/// A saved state in memory.
#[derive(Default)]
struct Memory {
    bytes: RefCell<Vec<u8>>,
    at: Cell<usize>,
}

impl Class for Memory {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for Memory {
    unsafe fn read(&self, to: *mut c_void, len: int32, done: *mut int32) -> tresult {
        let bytes = self.bytes.borrow();
        let rest = bytes.get(self.at.get()..).unwrap_or_default();
        let n = rest.len().min(len.max(0) as usize);
        unsafe {
            std::ptr::copy_nonoverlapping(rest.as_ptr(), to.cast(), n);
            if !done.is_null() {
                *done = n as int32;
            }
        }
        self.at.set(self.at.get() + n);
        kResultOk
    }

    unsafe fn write(&self, from: *mut c_void, len: int32, done: *mut int32) -> tresult {
        let n = len.max(0) as usize;
        let new = unsafe { std::slice::from_raw_parts(from.cast::<u8>(), n) };
        let (mut bytes, at) = (self.bytes.borrow_mut(), self.at.get());
        if bytes.len() < at + n {
            bytes.resize(at + n, 0);
        }
        bytes[at..at + n].copy_from_slice(new);
        self.at.set(at + n);
        if !done.is_null() {
            unsafe { *done = len };
        }
        kResultOk
    }

    unsafe fn seek(&self, offset: int64, mode: int32, result: *mut int64) -> tresult {
        let base = match mode {
            0 => 0,
            1 => self.at.get(),
            _ => self.bytes.borrow().len(),
        };
        let at = (base as int64 + offset).max(0);
        self.at.set(at as usize);
        if !result.is_null() {
            unsafe { *result = at };
        }
        kResultOk
    }

    unsafe fn tell(&self, at: *mut int64) -> tresult {
        unsafe { *at = self.at.get() as int64 };
        kResultOk
    }
}

/// One value of one parameter, at the start of a block.
struct Queue(ParamID, ParamValue);

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.0
    }
    unsafe fn getPointCount(&self) -> int32 {
        1
    }
    unsafe fn getPoint(&self, index: int32, at: *mut int32, value: *mut ParamValue) -> tresult {
        if index != 0 {
            return kResultFalse;
        }
        unsafe { (*at, *value) = (0, self.1) };
        kResultTrue
    }
    unsafe fn addPoint(&self, _: int32, _: ParamValue, _: *mut int32) -> tresult {
        kResultFalse
    }
}

#[derive(Default)]
struct Changes(Vec<ComPtr<IParamValueQueue>>);

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.0.len() as int32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let queue = usize::try_from(index).ok().and_then(|i| self.0.get(i));
        queue.map_or(null_mut(), ComPtr::as_ptr)
    }
    unsafe fn addParameterData(&self, _: *const ParamID, _: *mut int32) -> *mut IParamValueQueue {
        null_mut()
    }
}

/// A plugin file.
pub struct Module(ComPtr<IPluginFactory>, TUID);

/// The program inside a VST3 folder, or the file itself.
fn program(path: &Path) -> PathBuf {
    let inner = path.join("Contents/x86_64-win");
    match path.file_name() {
        Some(name) if path.is_dir() => inner.join(name),
        _ => path.into(),
    }
}

impl Module {
    pub fn open(path: &Path) -> Result<Self> {
        // never unloaded: some plugins leave threads or timers behind
        let library = Box::leak(Box::new(unsafe {
            libloading::Library::new(program(path))
        }?));
        unsafe {
            if let Ok(start) = library.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0")
                && !start()
            {
                return Err("InitDll failed".into());
            }
            let get = library
                .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")?;
            let factory = ComPtr::from_raw(get()).ok_or("no factory")?;
            for i in 0..factory.countClasses() {
                let mut info: PClassInfo = std::mem::zeroed();
                factory.getClassInfo(i, &mut info);
                let category = info.category.iter().map(|c| *c as u8 as char);
                let category: String = category.take_while(|c| *c != '\0').collect();
                if category == "Audio Module Class" {
                    return Ok(Self(factory, info.cid));
                }
            }
        }
        Err("no audio plugin in this file".into())
    }

    fn create<I: Interface>(&self, class: &TUID) -> Result<ComPtr<I>> {
        let mut object: *mut c_void = null_mut();
        let iid = I::IID;
        unsafe {
            self.0
                .createInstance(class.as_ptr().cast(), iid.as_ptr().cast(), &mut object);
            ComPtr::from_raw(object.cast()).ok_or_else(|| "no instance".into())
        }
    }

    /// Creates an instance. `channels` is 1 or 2.
    pub fn instance(&self, sample_rate: f64, channels: usize) -> Result<Plugin> {
        let component: ComPtr<IComponent> = self.create(&self.1)?;
        let application = ComWrapper::new(Application)
            .to_com_ptr::<IHostApplication>()
            .ok_or("no application")?;
        let handler = ComWrapper::new(Handler)
            .to_com_ptr::<IComponentHandler>()
            .ok_or("no handler")?;
        unsafe {
            component.initialize(application.as_ptr().cast());
            let controller = if let Some(same) = component.cast::<IEditController>() {
                same
            } else {
                let mut class: TUID = std::mem::zeroed();
                component.getControllerClassId(&mut class);
                let separate: ComPtr<IEditController> = self.create(&class)?;
                separate.initialize(application.as_ptr().cast());
                let ends = (
                    component.cast::<IConnectionPoint>(),
                    separate.cast::<IConnectionPoint>(),
                );
                if let (Some(a), Some(b)) = ends {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                }
                separate
            };
            controller.setComponentHandler(handler.as_ptr());
            let processor: ComPtr<IAudioProcessor> =
                component.cast().ok_or("not an audio processor")?;
            let is_double = processor
                .canProcessSampleSize(SymbolicSampleSizes_::kSample64 as int32)
                == kResultTrue;

            let audio = MediaTypes_::kAudio as MediaType;
            let (input, output) = (
                BusDirections_::kInput as BusDirection,
                BusDirections_::kOutput as BusDirection,
            );
            let buses = component.getBusCount(audio, input) as usize;
            let arrangement = if channels == 1 {
                SpeakerArr::kMono
            } else {
                SpeakerArr::kStereo
            };
            // a sidechain, where there is one, is connected and silent
            let mut arrangements = vec![arrangement; buses];
            let mut out = arrangement;
            if processor.setBusArrangements(arrangements.as_mut_ptr(), buses as int32, &mut out, 1)
                != kResultTrue
            {
                return Err(format!("{channels} channels refused").into());
            }
            for i in 0..buses {
                component.activateBus(audio, input, i as int32, 1);
            }
            component.activateBus(audio, output, 0, 1);

            let mut names = HashMap::new();
            for i in 0..controller.getParameterCount() {
                let mut info: ParameterInfo = std::mem::zeroed();
                controller.getParameterInfo(i, &mut info);
                // JUCE adds a second "Bypass" of its own at the end
                names.entry(text(&info.title)).or_insert(info.id);
            }
            Ok(Plugin {
                component,
                controller,
                processor,
                names,
                buses,
                channels,
                sample_rate,
                block: BLOCK,
                is_double,
                is_active: false,
                _keep: (application, handler),
            })
        }
    }
}

#[allow(clippy::unnecessary_cast)] // the type differs between platforms
fn text(units: &[TChar]) -> String {
    let units: Vec<u16> = units.iter().map(|u| *u as u16).collect();
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// An instance of a plugin. Runs in double precision if it can.
pub struct Plugin {
    component: ComPtr<IComponent>,
    controller: ComPtr<IEditController>,
    processor: ComPtr<IAudioProcessor>,
    names: HashMap<String, ParamID>,
    buses: usize,
    channels: usize,
    sample_rate: f64,
    /// Samples per block, at most [`BLOCK`].
    pub block: usize,
    /// Whether it processes 64 bits. Otherwise sound is converted on the way.
    pub is_double: bool,
    is_active: bool,
    _keep: (ComPtr<IHostApplication>, ComPtr<IComponentHandler>),
}

impl Plugin {
    fn sample_size(&self) -> int32 {
        if self.is_double {
            SymbolicSampleSizes_::kSample64 as int32
        } else {
            SymbolicSampleSizes_::kSample32 as int32
        }
    }

    /// Sets a parameter by name, as a user would type the value, for the interface and for the
    /// next block.
    pub fn choose(&self, name: &str, value: &str) -> Result<(u32, f64)> {
        let (id, normalized) = self.find(name, value)?;
        unsafe { self.controller.setParamNormalized(id, normalized) };
        Ok((id, normalized))
    }

    /// Every parameter with its value as the plugin writes it.
    pub fn describe(&self) -> Vec<(String, String)> {
        let mut all: Vec<_> = self
            .names
            .iter()
            .map(|(name, id)| unsafe {
                let mut string: String128 = std::mem::zeroed();
                let value = self.controller.getParamNormalized(*id);
                self.controller
                    .getParamStringByValue(*id, value, &mut string);
                (name.clone(), text(&string))
            })
            .collect();
        all.sort();
        all
    }

    pub fn start(&mut self) {
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as int32,
            symbolicSampleSize: self.sample_size(),
            maxSamplesPerBlock: BLOCK as int32,
            sampleRate: self.sample_rate,
        };
        unsafe {
            self.processor.setupProcessing(&mut setup);
            self.component.setActive(1);
            self.processor.setProcessing(1);
        }
        self.is_active = true;
        answer();
    }

    /// The identifier and normalized value for a parameter and its value as a user types it.
    pub fn find(&self, name: &str, value: &str) -> Result<(u32, f64)> {
        let id = *self
            .names
            .get(name)
            .ok_or_else(|| format!("no parameter {name}"))?;
        let mut wide: Vec<TChar> = value.encode_utf16().map(|u| u as TChar).collect();
        wide.push(0);
        let mut normalized = 0.0;
        let result = unsafe {
            self.controller
                .getParamValueByString(id, wide.as_mut_ptr(), &mut normalized)
        };
        if result == kResultTrue {
            Ok((id, normalized))
        } else {
            Err(format!("{name} cannot be {value}").into())
        }
    }

    /// The identifier and normalized value for a choice, counted from 0.
    pub fn choice(&self, name: &str, choice: usize, choices: usize) -> Result<(u32, f64)> {
        let id = self
            .names
            .get(name)
            .ok_or_else(|| format!("no parameter {name}"))?;
        Ok((*id, choice as f64 / (choices - 1) as f64))
    }

    /// Runs sound through the plugin, in place. The changes come with the first sample.
    pub fn process(&mut self, sound: &mut [Vec<f64>; 2], changes: &[(u32, f64)]) {
        self.process_with(sound, None, changes);
    }

    /// The same with sound for the sidechain, as long as the main one.
    pub fn process_with(
        &mut self,
        sound: &mut [Vec<f64>; 2],
        side: Option<&[Vec<f64>; 2]>,
        changes: &[(u32, f64)],
    ) {
        let len = sound[0].len();
        let mut changes = changes;
        for from in (0..len).step_by(self.block) {
            let to = (from + self.block).min(len);
            let mut main: Vec<Vec<f64>> = (0..self.channels)
                .map(|c| sound[c][from..to].to_vec())
                .collect();
            let mut beside: Vec<Vec<f64>> = (0..self.channels)
                .map(|c| side.map_or_else(|| vec![0.0; to - from], |s| s[c][from..to].to_vec()))
                .collect();
            let mut result = vec![vec![0.0; to - from]; self.channels];
            let mut to_main: Vec<*mut f64> = main.iter_mut().map(|c| c.as_mut_ptr()).collect();
            let mut to_beside: Vec<*mut f64> = beside.iter_mut().map(|c| c.as_mut_ptr()).collect();
            let mut to_result: Vec<*mut f64> = result.iter_mut().map(|c| c.as_mut_ptr()).collect();
            let single = |all: &[Vec<f64>]| -> Vec<Vec<f32>> {
                let one = |c: &Vec<f64>| c.iter().map(|x| *x as f32).collect();
                all.iter().map(one).collect()
            };
            // the same three buffers in single precision, for plugins that know no other
            let mut short = [single(&main), single(&beside), single(&result)];
            if !self.is_double {
                let pointers = [&mut to_main, &mut to_beside, &mut to_result];
                for (pointers, buffers) in pointers.into_iter().zip(&mut short) {
                    for (pointer, buffer) in pointers.iter_mut().zip(buffers) {
                        *pointer = buffer.as_mut_ptr().cast();
                    }
                }
            }
            let bus = |channels: &mut Vec<*mut f64>| AudioBusBuffers {
                numChannels: channels.len() as int32,
                silenceFlags: 0,
                __field0: AudioBusBuffers__type0 {
                    channelBuffers64: channels.as_mut_ptr(),
                },
            };
            let mut inputs = vec![bus(&mut to_main)];
            inputs.resize_with(self.buses, || bus(&mut to_beside));
            let mut output = bus(&mut to_result);
            let queues = changes
                .iter()
                .filter_map(|(id, value)| ComWrapper::new(Queue(*id, *value)).to_com_ptr());
            let queues = ComWrapper::new(Changes(queues.collect()));
            changes = &[];
            let queues = queues.to_com_ptr::<IParameterChanges>();
            let ignored = ComWrapper::new(Changes::default()).to_com_ptr::<IParameterChanges>();
            // SAFETY: a context is numbers only, and all of them may be zero
            let mut context: ProcessContext = unsafe { std::mem::zeroed() };
            context.sampleRate = self.sample_rate;
            context.projectTimeSamples = from as int64;
            let mut data = ProcessData {
                processMode: ProcessModes_::kRealtime as int32,
                symbolicSampleSize: self.sample_size(),
                numSamples: (to - from) as int32,
                numInputs: self.buses as int32,
                numOutputs: 1,
                inputs: inputs.as_mut_ptr(),
                outputs: &mut output,
                inputParameterChanges: queues.as_ref().map_or(null_mut(), ComPtr::as_ptr),
                outputParameterChanges: ignored.as_ref().map_or(null_mut(), ComPtr::as_ptr),
                inputEvents: null_mut(),
                outputEvents: null_mut(),
                processContext: &mut context,
            };
            unsafe { self.processor.process(&mut data) };
            if !self.is_double {
                for (result, short) in result.iter_mut().zip(&short[2]) {
                    let pairs = result.iter_mut().zip(short);
                    pairs.for_each(|(r, s)| *r = f64::from(*s));
                }
            }
            for (c, result) in result.iter().enumerate() {
                sound[c][from..to].copy_from_slice(result);
            }
        }
        answer();
    }

    pub fn latency(&self) -> u32 {
        unsafe { self.processor.getLatencySamples() }
    }

    pub fn save(&self) -> Vec<u8> {
        let memory = ComWrapper::new(Memory::default());
        if let Some(stream) = memory.to_com_ptr::<IBStream>() {
            unsafe { self.component.getState(stream.as_ptr()) };
        }
        memory.bytes.take()
    }

    pub fn load(&self, state: Vec<u8>) -> Result<()> {
        let memory = Memory {
            bytes: state.into(),
            at: Cell::default(),
        };
        let stream = ComWrapper::new(memory)
            .to_com_ptr::<IBStream>()
            .ok_or("no stream")?;
        if unsafe { self.component.setState(stream.as_ptr()) } == kResultOk {
            Ok(())
        } else {
            Err("state refused".into())
        }
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        unsafe {
            if self.is_active {
                self.processor.setProcessing(0);
                self.component.setActive(0);
            }
            self.controller.setComponentHandler(null_mut());
            let is_separate = self.component.cast::<IEditController>().is_none();
            if is_separate {
                let ends = (
                    self.component.cast::<IConnectionPoint>(),
                    self.controller.cast::<IConnectionPoint>(),
                );
                if let (Some(a), Some(b)) = ends {
                    a.disconnect(b.as_ptr());
                    b.disconnect(a.as_ptr());
                }
                self.controller.terminate();
            }
            self.component.terminate();
        }
        answer();
    }
}

/// Prepares this thread for what plugins expect of one with a user interface.
pub fn prepare() {
    #[cfg(windows)]
    // SAFETY: called once, at the start of the thread
    unsafe {
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32);
    }
}

/// Lets the plugins do what they have put off until the user interface has time.
pub fn answer() {
    #[cfg(windows)]
    // SAFETY: the message is filled in before it is used
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
