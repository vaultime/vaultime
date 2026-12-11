// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Controllers that `XInput` does not see. Steam Input turns them into an
//! Xbox controller only inside the game, so Vaultime reads their own
//! reports: gamepads, joysticks and wheels as they describe them through Raw
//! Input, and those of Valve, Sony and Nintendo in the layouts Steam
//! switches them to. Xbox controllers stay with `XInput`.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::mem::{offset_of, size_of};
use std::os::windows::fs::OpenOptionsExt;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use log::{info, warn};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_GetCaps, HidP_GetUsageValue,
    HidP_GetUsagesEx, HidP_GetValueCaps, HidP_Input, HidP_MaxUsageListLength, PHIDP_PREPARSED_DATA,
    USAGE_AND_PAGE,
};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HWND};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWHID, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_DEVICE_INFO, RID_DEVICE_INFO_HID,
    RID_INPUT, RIDEV_DEVNOTIFY, RIDEV_INPUTSINK, RIDI_DEVICEINFO, RIDI_DEVICENAME,
    RIDI_PREPARSEDDATA, RIM_TYPEHID, RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GIDC_ARRIVAL, GIDC_REMOVAL, GetMessageW, HWND_MESSAGE, MSG,
    SetTimer, WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_TIMER,
};

use super::hid::{self, AxisValue, Family, GENERIC_DESKTOP, Layout, Pad, Report};
use crate::constants::POLL_INTERVAL;

/// Joystick, gamepad and multi-axis controller.
const CONTROLLER_USAGES: [u16; 3] = [0x04, 0x05, 0x08];
/// Usage pages from here on are vendor-defined.
const VENDOR_PAGES: u16 = 0xFF00;
/// Windows marks the device paths of controllers that `XInput` reads.
const XINPUT_MARK: &str = "IG_";
const SCAN_TIMER: usize = 1;
const REPORTS: usize = offset_of!(RAWINPUT, data) + offset_of!(RAWHID, bRawData);

static INPUT: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicUsize = AtomicUsize::new(0);

/// Starts reading controllers on a thread of its own.
pub fn spawn() {
    let spawned = thread::Builder::new()
        .name("vaultime-hid-controllers".into())
        .spawn(|| {
            if let Err(error) = listen() {
                warn!("could not read HID controllers: {error}");
            }
        });
    if let Err(error) = spawned {
        warn!("could not start reading HID controllers: {error}");
    }
}

/// Whether a controller had input since the last call.
pub fn take_input() -> bool {
    INPUT.swap(false, Ordering::Relaxed)
}

/// Controllers that sent a state since they were connected.
pub fn connected_count() -> usize {
    CONNECTED.load(Ordering::Relaxed)
}

fn listen() -> io::Result<()> {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    // SAFETY: a message-only window of a system class, every pointer is a
    // valid string or null.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    for usage in CONTROLLER_USAGES {
        register(window, usage);
    }

    let mut reader = Reader {
        devices: HashMap::new(),
        buffer: Vec::new(),
    };
    reader.scan();
    let interval = u32::try_from(POLL_INTERVAL.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the timer posts WM_TIMER to the window of this thread.
    if unsafe { SetTimer(window, SCAN_TIMER, interval, None) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut message = MSG::default();
    // SAFETY: `message` is a valid MSG for GetMessageW to fill.
    while unsafe { GetMessageW(&raw mut message, ptr::null_mut(), 0, 0) } > 0 {
        match message.message {
            WM_INPUT => reader.read(message.lParam as HRAWINPUT),
            WM_INPUT_DEVICE_CHANGE => match message.wParam as u32 {
                GIDC_ARRIVAL => reader.add(message.lParam as HANDLE),
                GIDC_REMOVAL => reader.remove(message.lParam as HANDLE),
                _ => {}
            },
            WM_TIMER => reader.scan(),
            _ => {}
        }
        // SAFETY: a message GetMessageW returned. The window procedure frees
        // the raw input.
        unsafe { DispatchMessageW(&raw const message) };
    }
    Ok(())
}

/// Listens to a Generic Desktop usage, also while another window is in
/// front, and to its devices coming and going.
fn register(window: HWND, usage: u16) {
    let device = RAWINPUTDEVICE {
        usUsagePage: GENERIC_DESKTOP,
        usUsage: usage,
        dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
        hwndTarget: window,
    };
    // SAFETY: one valid RAWINPUTDEVICE with its size.
    let registered = unsafe {
        RegisterRawInputDevices(&raw const device, 1, size_of::<RAWINPUTDEVICE>() as u32)
    };
    if registered == 0 {
        warn!(
            "could not listen to HID usage {GENERIC_DESKTOP:04x}:{usage:04x}: {}",
            io::Error::last_os_error()
        );
    }
}

struct Reader {
    devices: HashMap<HANDLE, Device>,
    /// `u64` keeps it aligned for RAWINPUT.
    buffer: Vec<u64>,
}

impl Reader {
    /// Takes in new devices and forgets removed ones. Windows tells about the
    /// controllers it reports to Vaultime as they come and go, the scan finds
    /// Steam controllers, which are read apart.
    fn scan(&mut self) {
        let handles = hid_devices();
        let gone: Vec<HANDLE> = self
            .devices
            .keys()
            .filter(|handle| !handles.contains(handle))
            .copied()
            .collect();
        for handle in gone {
            self.remove(handle);
        }
        for handle in handles {
            self.add(handle);
        }
        self.count();
    }

    fn add(&mut self, handle: HANDLE) {
        if let Entry::Vacant(entry) = self.devices.entry(handle) {
            entry.insert(Device::open(handle));
            self.count();
        }
    }

    fn remove(&mut self, handle: HANDLE) {
        if let Some(device) = self.devices.remove(&handle) {
            if let Some(name) = device.name {
                info!("HID controller {name} disconnected");
            }
            self.count();
        }
    }

    fn read(&mut self, input: HRAWINPUT) {
        let Some(read) = self.fetch(input) else {
            return;
        };
        // SAFETY: GetRawInputData wrote `read` bytes, no more than the buffer
        // holds.
        let bytes = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), read) };
        // SAFETY: the bytes start with a RAWINPUTHEADER.
        let header = unsafe { bytes.as_ptr().cast::<RAWINPUTHEADER>().read_unaligned() };
        if header.dwType != RIM_TYPEHID {
            return;
        }
        let Some(device) = self.devices.get_mut(&header.hDevice) else {
            return;
        };
        if !device.is_read() {
            return;
        }
        let hid_at = offset_of!(RAWINPUT, data);
        let field = |at: usize| {
            u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap_or_default()) as usize
        };
        let size = field(hid_at + offset_of!(RAWHID, dwSizeHid));
        let count = field(hid_at + offset_of!(RAWHID, dwCount));
        if size == 0 {
            return;
        }
        let Some(reports) = bytes.get(REPORTS..REPORTS + size * count) else {
            return;
        };

        let unseen = !device.pad.reported();
        let mut input = false;
        for report in reports.chunks_exact(size) {
            input |= device.is_input(report);
        }
        let first_state = unseen && device.pad.reported();
        if input {
            INPUT.store(true, Ordering::Relaxed);
        }
        if first_state {
            self.count();
        }
    }

    /// Reads one input into the buffer, which grows when it has to. Returns
    /// how many bytes it holds.
    fn fetch(&mut self, input: HRAWINPUT) -> Option<usize> {
        let header_size = size_of::<RAWINPUTHEADER>() as u32;
        for _ in 0..2 {
            let mut size = (self.buffer.len() * size_of::<u64>()) as u32;
            // SAFETY: the buffer holds `size` bytes and is aligned for
            // RAWINPUT.
            let read = unsafe {
                GetRawInputData(
                    input,
                    RID_INPUT,
                    self.buffer.as_mut_ptr().cast(),
                    &raw mut size,
                    header_size,
                )
            };
            if read != u32::MAX {
                return (read as usize >= REPORTS).then_some(read as usize);
            }
            // SAFETY: a null buffer asks for the size.
            let asked = unsafe {
                GetRawInputData(
                    input,
                    RID_INPUT,
                    ptr::null_mut(),
                    &raw mut size,
                    header_size,
                )
            };
            if asked != 0 {
                return None;
            }
            self.buffer
                .resize((size as usize).div_ceil(size_of::<u64>()), 0);
        }
        None
    }

    fn count(&self) {
        let connected = self
            .devices
            .values()
            .filter(|device| device.reported())
            .count();
        CONNECTED.store(connected, Ordering::Relaxed);
    }
}

/// A HID device. Those that are no controller, or that `XInput` reads, are
/// kept as well, so they are looked at once.
struct Device {
    family: Option<Family>,
    described: Option<Described>,
    /// Vendor and product, for the log. Only controllers have one.
    name: Option<String>,
    pad: Pad,
    /// Whether the thread that reads a Steam controller apart saw a state.
    read_apart: Option<Arc<AtomicBool>>,
}

impl Device {
    fn open(handle: HANDLE) -> Self {
        let mut device = Self {
            family: None,
            described: None,
            name: None,
            pad: Pad::default(),
            read_apart: None,
        };
        let Some(info) = hid_info(handle) else {
            return device;
        };
        let (vendor, product) = (info.dwVendorId as u16, info.dwProductId as u16);
        let name = format!("{vendor:04x}:{product:04x}");
        let family = Family::of(vendor, product);
        let controller =
            info.usUsagePage == GENERIC_DESKTOP && CONTROLLER_USAGES.contains(&info.usUsage);

        if family == Some(Family::Steam) && info.usUsagePage >= VENDOR_PAGES {
            device.read_apart = read_apart(handle, &name);
        } else if controller && !is_xinput(handle) {
            // Steam controllers that also describe a gamepad are read as one.
            device.family = family.filter(|&family| family != Family::Steam);
            device.described = Described::open(handle);
        }
        if device.is_read() || device.read_apart.is_some() {
            info!("reading HID controller {name}");
            device.name = Some(name);
        }
        device
    }

    fn is_read(&self) -> bool {
        self.family.is_some() || self.described.is_some()
    }

    fn reported(&self) -> bool {
        self.pad.reported()
            || self
                .read_apart
                .as_ref()
                .is_some_and(|reported| reported.load(Ordering::Relaxed))
    }

    fn is_input(&mut self, report: &[u8]) -> bool {
        let parsed = self
            .family
            .and_then(|family| family.parse(report))
            .or_else(|| self.described.as_mut()?.parse(report));
        parsed.is_some_and(|parsed| self.pad.is_input(&parsed))
    }
}

/// Valve's controllers report on a usage page of Valve's own. Listening to
/// that page through Raw Input would bring in what keyboards and mice send on
/// it too, so each Steam controller is opened and read by itself, beside
/// Steam. Its thread ends when the controller goes. Returns whether it saw a
/// state.
fn read_apart(handle: HANDLE, name: &str) -> Option<Arc<AtomicBool>> {
    let raw_path = device_name(handle)?;
    let raw_path = raw_path.trim_end_matches('\0');
    // Some versions of Windows hand out the kernel's form of the path.
    let path = raw_path
        .strip_prefix(r"\??\")
        .map_or_else(|| raw_path.to_owned(), |rest| format!(r"\\?\{rest}"));
    let length = usize::from(caps(&preparsed(handle)?)?.InputReportByteLength);
    if length == 0 {
        return None;
    }
    let mut file = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) => {
            info!("cannot read Steam controller {name}: {error}");
            return None;
        }
    };
    let reported = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&reported);
    let name = name.to_owned();
    let spawned = thread::Builder::new()
        .name("vaultime-steam-controller".into())
        .spawn(move || {
            let mut pad = Pad::default();
            let mut buffer = vec![0_u8; length];
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => {
                        info!("stopped reading Steam controller {name}");
                        return;
                    }
                    Ok(read) => {
                        for report in buffer[..read].chunks_exact(length) {
                            if let Some(state) = Family::Steam.parse(report) {
                                seen.store(true, Ordering::Relaxed);
                                if pad.is_input(&state) {
                                    INPUT.store(true, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    Err(error) => {
                        info!("stopped reading Steam controller {name}: {error}");
                        return;
                    }
                }
            }
        });
    if let Err(error) = spawned {
        warn!("could not start reading a Steam controller: {error}");
        return None;
    }
    Some(reported)
}

/// A controller's own description of its reports, read with the HID parser
/// of Windows.
struct Described {
    /// Opaque to Vaultime, `u64` keeps it aligned.
    preparsed: Vec<u64>,
    values: Vec<ValueField>,
    pressed: Vec<USAGE_AND_PAGE>,
}

struct ValueField {
    page: u16,
    usage: u16,
    minimum: i64,
    maximum: i64,
    signed: bool,
    bits: u16,
}

impl Described {
    fn open(handle: HANDLE) -> Option<Self> {
        let preparsed = preparsed(handle)?;
        let caps = caps(&preparsed)?;
        let data = preparsed.as_ptr() as PHIDP_PREPARSED_DATA;
        let mut count = caps.NumberInputValueCaps;
        let mut value_caps = vec![HIDP_VALUE_CAPS::default(); count.into()];
        // SAFETY: the list holds `count` entries.
        let status =
            unsafe { HidP_GetValueCaps(HidP_Input, value_caps.as_mut_ptr(), &raw mut count, data) };
        if status != HIDP_STATUS_SUCCESS {
            value_caps.clear();
        }
        value_caps.truncate(count.into());
        let values = value_caps
            .iter()
            // Arrays of values are no stick. A range is one value per usage.
            .filter(|cap| cap.IsRange != 0 || cap.ReportCount == 1)
            .flat_map(ValueField::of)
            .collect();
        // SAFETY: plain query of the preparsed data, 0 asks for every page.
        let pressed = unsafe { HidP_MaxUsageListLength(HidP_Input, 0, data) };
        Some(Self {
            preparsed,
            values,
            pressed: vec![USAGE_AND_PAGE::default(); pressed as usize],
        })
    }

    fn parse(&mut self, report: &[u8]) -> Option<Report> {
        let id = *report.first()?;
        let length = u32::try_from(report.len()).ok()?;
        let data = self.preparsed.as_ptr() as PHIDP_PREPARSED_DATA;
        let mut count = self.pressed.len() as u32;
        // SAFETY: the list holds `count` entries and the report `length`
        // bytes.
        let status = unsafe {
            HidP_GetUsagesEx(
                HidP_Input,
                0,
                self.pressed.as_mut_ptr(),
                &raw mut count,
                data,
                report.as_ptr(),
                length,
            )
        };
        let pressed = if status == HIDP_STATUS_SUCCESS {
            &self.pressed[..(count as usize).min(self.pressed.len())]
        } else {
            &[]
        };
        let axes = self
            .values
            .iter()
            .filter_map(|field| {
                let mut raw = 0;
                // SAFETY: the report holds `length` bytes.
                let status = unsafe {
                    HidP_GetUsageValue(
                        HidP_Input,
                        field.page,
                        0,
                        field.usage,
                        &raw mut raw,
                        data,
                        report.as_ptr(),
                        length,
                    )
                };
                (status == HIDP_STATUS_SUCCESS).then(|| field.value(raw))
            })
            .collect();
        Some(Report {
            layout: Layout::Described(id),
            buttons: hid::fold_buttons(pressed.iter().map(|usage| (usage.UsagePage, usage.Usage))),
            axes,
        })
    }
}

impl ValueField {
    fn of(cap: &HIDP_VALUE_CAPS) -> Vec<Self> {
        let usages = if cap.IsRange != 0 {
            // SAFETY: `IsRange` says which half of the union is set.
            let range = unsafe { cap.Anonymous.Range };
            range.UsageMin..=range.UsageMax
        } else {
            // SAFETY: as above.
            let usage = unsafe { cap.Anonymous.NotRange }.Usage;
            usage..=usage
        };
        let (minimum, maximum, signed) =
            hid::logical_range(cap.LogicalMin, cap.LogicalMax, cap.BitSize);
        usages
            .filter(|&usage| hid::is_axis(cap.UsagePage, usage))
            .map(|usage| Self {
                page: cap.UsagePage,
                usage,
                minimum,
                maximum,
                signed,
                bits: cap.BitSize,
            })
            .collect()
    }

    fn value(&self, raw: u32) -> AxisValue {
        AxisValue {
            value: if self.signed {
                hid::sign_extend(raw, self.bits)
            } else {
                raw.into()
            },
            minimum: self.minimum,
            maximum: self.maximum,
        }
    }
}

/// The HID devices connected now, keyboards and mice left out.
fn hid_devices() -> Vec<HANDLE> {
    let entry = size_of::<RAWINPUTDEVICELIST>() as u32;
    loop {
        let mut count = 0;
        // SAFETY: a null list asks for the count.
        if unsafe { GetRawInputDeviceList(ptr::null_mut(), &raw mut count, entry) } == u32::MAX {
            return Vec::new();
        }
        if count == 0 {
            return Vec::new();
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        // SAFETY: the list holds `count` entries.
        let read = unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &raw mut count, entry) };
        if read != u32::MAX {
            list.truncate(read as usize);
            return list
                .into_iter()
                .filter(|device| device.dwType == RIM_TYPEHID)
                .map(|device| device.hDevice)
                .collect();
        }
        // A device came in between both calls.
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Vec::new();
        }
    }
}

fn hid_info(handle: HANDLE) -> Option<RID_DEVICE_INFO_HID> {
    let mut info = RID_DEVICE_INFO {
        cbSize: size_of::<RID_DEVICE_INFO>() as u32,
        ..RID_DEVICE_INFO::default()
    };
    let mut size = info.cbSize;
    // SAFETY: `info` is a RID_DEVICE_INFO with its size set.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            handle,
            RIDI_DEVICEINFO,
            (&raw mut info).cast(),
            &raw mut size,
        )
    };
    // SAFETY: the type says the HID half of the union is set.
    (read != u32::MAX && info.dwType == RIM_TYPEHID).then_some(unsafe { info.Anonymous.hid })
}

/// The device's path, which also opens it.
fn device_name(handle: HANDLE) -> Option<String> {
    let mut size = 0;
    // SAFETY: a null buffer asks for the length in characters.
    unsafe { GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, ptr::null_mut(), &raw mut size) };
    let mut name = vec![0_u16; size as usize];
    // SAFETY: the buffer holds `size` characters.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            handle,
            RIDI_DEVICENAME,
            name.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    if read == u32::MAX {
        return None;
    }
    name.truncate(read as usize);
    Some(String::from_utf16_lossy(&name))
}

fn is_xinput(handle: HANDLE) -> bool {
    device_name(handle).is_some_and(|name| name.to_ascii_uppercase().contains(XINPUT_MARK))
}

/// The device's description for the HID parser of Windows, opaque to
/// Vaultime. `u64` keeps it aligned.
fn preparsed(handle: HANDLE) -> Option<Vec<u64>> {
    let mut size = 0;
    // SAFETY: a null buffer asks for the size.
    unsafe { GetRawInputDeviceInfoW(handle, RIDI_PREPARSEDDATA, ptr::null_mut(), &raw mut size) };
    if size == 0 {
        return None;
    }
    let mut preparsed = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the buffer holds `size` bytes.
    let read = unsafe {
        GetRawInputDeviceInfoW(
            handle,
            RIDI_PREPARSEDDATA,
            preparsed.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    (read != u32::MAX).then_some(preparsed)
}

fn caps(preparsed: &[u64]) -> Option<HIDP_CAPS> {
    let mut caps = HIDP_CAPS::default();
    // SAFETY: preparsed data Windows wrote, and a HIDP_CAPS to fill.
    let status = unsafe { HidP_GetCaps(preparsed.as_ptr() as PHIDP_PREPARSED_DATA, &raw mut caps) };
    (status == HIDP_STATUS_SUCCESS).then_some(caps)
}
