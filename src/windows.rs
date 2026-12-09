use crate::timer::write_json;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, LRESULT, WAIT_OBJECT_0,
        WPARAM,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetTickCount,
        Threading::{
            CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent,
            WaitForSingleObject,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        Magnification::{
            MAGCOLOREFFECT, MagInitialize, MagSetFullscreenColorEffect, MagUninitialize,
        },
        WindowsAndMessaging::{
            CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
        },
    },
};

const MUTEX_NAME: &str = "Local\\BreakGuard.Singleton";
const EVENT_NAME: &str = "Local\\BreakGuard.Rust.Unlock";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn claim_singleton() -> io::Result<Option<Handle>> {
    let raw = unsafe { CreateMutexW(null(), 0, wide(MUTEX_NAME).as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = Handle(raw);
    Ok((!exists).then_some(handle))
}

fn send_event(name: &str) -> bool {
    let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wide(name).as_ptr()) };
    if raw.is_null() {
        return false;
    }
    let event = Handle(raw);
    unsafe { SetEvent(event.0) != 0 }
}

const SHOW_EVENT_NAME: &str = r"Local\BreakGuard.Rust.Show";
const QUIT_EVENT_NAME: &str = r"Local\BreakGuard.Rust.Quit";

pub fn send_unlock() -> bool {
    send_event(EVENT_NAME)
        || fs::OpenOptions::new()
            .write(true)
            .open(r"\\.\pipe\BreakGuard-Control")
            .and_then(|mut pipe| pipe.write_all(b"unlock"))
            .is_ok()
}

pub fn send_show() -> bool {
    send_event(SHOW_EVENT_NAME)
}

pub fn send_quit() -> bool {
    send_event(QUIT_EVENT_NAME)
}

pub struct SessionEvent(Handle);

impl SessionEvent {
    fn new(name: &str) -> io::Result<Self> {
        let raw = unsafe { CreateEventW(null(), 0, 0, wide(name).as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Handle(raw)))
    }

    pub fn signaled(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.0, 0) == WAIT_OBJECT_0 }
    }
}

pub struct ControlEvents {
    unlock: SessionEvent,
    pub show: SessionEvent,
    pub quit: SessionEvent,
}

impl ControlEvents {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            unlock: SessionEvent::new(EVENT_NAME)?,
            show: SessionEvent::new(SHOW_EVENT_NAME)?,
            quit: SessionEvent::new(QUIT_EVENT_NAME)?,
        })
    }

    pub fn unlock_requested(&self) -> bool {
        SHORTCUT.swap(false, Relaxed) | self.unlock.signaled()
    }
}
pub fn idle_time() -> Duration {
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut input) } == 0 {
        return Duration::ZERO;
    }
    Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(input.dwTime).into())
}

static SHORTCUT: AtomicBool = AtomicBool::new(false);
static MODIFIERS: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(null_mut(), code, message, data) };
    }
    let key = unsafe { (*(data as *const KBDLLHOOKSTRUCT)).vkCode };
    let down = message == WM_KEYDOWN as usize || message == WM_SYSKEYDOWN as usize;
    let mask = match key {
        0xA2 => 1,
        0xA3 => 2,
        0xA4 => 4,
        0xA5 => 8,
        0xA0 => 16,
        0xA1 => 32,
        _ => 0,
    };
    if down {
        MODIFIERS.fetch_or(mask, Relaxed);
    } else {
        MODIFIERS.fetch_and(!mask, Relaxed);
    }
    let pressed = MODIFIERS.load(Relaxed);
    if down && key == 0x7B && pressed & 3 != 0 && pressed & 12 != 0 && pressed & 48 != 0 {
        SHORTCUT.store(true, Relaxed);
    }
    1
}

pub struct KeyboardLock(HHOOK);

impl KeyboardLock {
    // Install on the GUI thread so Windows can deliver the hook callbacks.
    pub fn install() -> Option<Self> {
        MODIFIERS.store(0, Relaxed);
        let hook = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), GetModuleHandleW(null()), 0)
        };
        (!hook.is_null()).then(|| Self(hook))
    }
}

impl Drop for KeyboardLock {
    fn drop(&mut self) {
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

const IDENTITY: [f32; 25] = [
    1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0.,
    1.,
];
const GRAYSCALE: [f32; 25] = [
    0.2126, 0.2126, 0.2126, 0., 0., 0.7152, 0.7152, 0.7152, 0., 0., 0.0722, 0.0722, 0.0722, 0., 0.,
    0., 0., 0., 1., 0., 0., 0., 0., 0., 1.,
];

pub fn set_grayscale(enabled: bool) -> bool {
    let color = MAGCOLOREFFECT {
        transform: if enabled { GRAYSCALE } else { IDENTITY },
    };
    (unsafe { MagSetFullscreenColorEffect(&color) }) != 0
}

pub fn initialize_filter() {
    if unsafe { MagInitialize() } != 0 {
        set_grayscale(false);
    }
}

pub fn close_filter() {
    set_grayscale(false);
    unsafe { MagUninitialize() };
}

#[derive(Deserialize)]
#[serde(rename = "WmiMonitorBrightness")]
struct MonitorBrightness {
    #[serde(rename = "CurrentBrightness")]
    current: u8,
}

#[derive(Deserialize)]
#[serde(rename = "WmiMonitorBrightnessMethods")]
struct BrightnessMethod {
    #[serde(rename = "__Path")]
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct BrightnessParams {
    timeout: u32,
    brightness: u8,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
struct SavedBrightness {
    original_brightness: u8,
}

fn change_brightness(connection: &wmi::WMIConnection, brightness: u8) -> bool {
    let monitors = connection.raw_query::<BrightnessMethod>(
        "SELECT __Path FROM WmiMonitorBrightnessMethods WHERE Active = TRUE",
    );
    let Ok(monitors) = monitors else { return false };
    if monitors.len() != 1 {
        return false;
    }
    connection
        .exec_instance_method::<BrightnessMethod, ()>(
            &monitors[0].path,
            "WmiSetBrightness",
            BrightnessParams {
                timeout: 0,
                brightness,
            },
        )
        .is_ok()
}

pub fn restore_brightness(directory: &Path) -> bool {
    let file = directory.join("state.json");
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(error) => return error.kind() == io::ErrorKind::NotFound,
    };
    let Ok(saved) = serde_json::from_slice::<SavedBrightness>(&bytes) else {
        return false;
    };
    let Ok(connection) = wmi::WMIConnection::with_namespace_path("ROOT\\WMI") else {
        return false;
    };
    change_brightness(&connection, saved.original_brightness.min(100))
        && fs::remove_file(file).is_ok()
}

fn dim(directory: &Path) -> bool {
    if !restore_brightness(directory) {
        return false;
    }
    let Ok(connection) = wmi::WMIConnection::with_namespace_path("ROOT\\WMI") else {
        return false;
    };
    let Ok(monitors) = connection.raw_query::<MonitorBrightness>(
        "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE",
    ) else {
        return false;
    };
    let [monitor] = monitors.as_slice() else {
        return false;
    };
    write_json(
        directory.join("state.json"),
        &SavedBrightness {
            original_brightness: monitor.current,
        },
    )
    .is_ok()
        && change_brightness(&connection, monitor.current.min(25))
}

pub enum Brightness {
    Dim,
    Restore,
    Exit,
}

pub fn brightness_worker(
    directory: PathBuf,
    warning: Arc<AtomicBool>,
) -> (mpsc::Sender<Brightness>, thread::JoinHandle<()>) {
    let (send, receive) = mpsc::channel();
    let worker = thread::spawn(move || {
        warning.store(!restore_brightness(&directory), Relaxed);
        for action in receive {
            let ok = match action {
                Brightness::Dim => dim(&directory),
                Brightness::Restore => restore_brightness(&directory),
                Brightness::Exit => {
                    restore_brightness(&directory);
                    break;
                }
            };
            warning.store(!ok, Relaxed);
        }
    });
    (send, worker)
}

use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    SetProcessDpiAwarenessContext, SetThreadDpiAwarenessContext,
};

pub fn enable_per_monitor_dpi() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

struct PhysicalCoordinates(DPI_AWARENESS_CONTEXT);

impl PhysicalCoordinates {
    fn enter() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PhysicalCoordinates {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub fn local_datetime() -> (String, String) {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    let day =
        ["Sun.", "Mon.", "Tue.", "Wed.", "Thu.", "Fri.", "Sat."][usize::from(time.wDayOfWeek)];
    (
        format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond),
        format!("{:04}/{}/{} {day}", time.wYear, time.wMonth, time.wDay),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MonitorBounds {
    pub left: i32,
    pub top: i32,
    right: i32,
    bottom: i32,
}

pub fn monitors() -> Vec<MonitorBounds> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
    };

    unsafe extern "system" fn collect(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> i32 {
        // EnumDisplayMonitors calls this synchronously with the stack-owned vector.
        let rect = unsafe { &*rect };
        let list = unsafe { &mut *(data as *mut Vec<MonitorBounds>) };
        if rect.right > rect.left && rect.bottom > rect.top {
            list.push(MonitorBounds {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            });
        }
        1
    }

    let _dpi = PhysicalCoordinates::enter();
    let mut list = Vec::new();
    if unsafe { EnumDisplayMonitors(null_mut(), null(), Some(collect), (&raw mut list) as LPARAM) }
        == 0
    {
        list.clear();
    }
    list
}

pub fn place_overlay(window: windows_sys::Win32::Foundation::HWND, bounds: MonitorBounds) -> bool {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, HWND_TOPMOST,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
            SetWindowLongPtrW, SetWindowPos, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_POPUP,
            WS_VISIBLE,
        },
    };

    if window.is_null() {
        return false;
    }
    let _dpi = PhysicalCoordinates::enter();
    unsafe {
        let extended = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(
            window,
            GWL_EXSTYLE,
            (extended & !(WS_EX_APPWINDOW as isize)) | WS_EX_TOOLWINDOW as isize,
        );
        SetWindowLongPtrW(window, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);

        // Moving across monitors can trigger WinUI's DPI resize. Let that happen
        // first, then apply the target monitor's physical size.
        if SetWindowPos(
            window,
            null_mut(),
            bounds.left,
            bounds.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
        ) == 0
        {
            return false;
        }

        let width = bounds.right - bounds.left;
        let height = bounds.bottom - bounds.top;
        if SetWindowPos(
            window,
            HWND_TOPMOST,
            bounds.left,
            bounds.top,
            width,
            height,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) == 0
        {
            return false;
        }

        // Verify the client area, since the outer rectangle can include a frame.
        let mut client = RECT::default();
        let mut origin = POINT::default();
        GetClientRect(window, &mut client) != 0
            && ClientToScreen(window, &mut origin) != 0
            && origin.x == bounds.left
            && origin.y == bounds.top
            && client.right - client.left == width
            && client.bottom - client.top == height
    }
}

pub fn foreground_app() -> Option<(String, windows_sys::Win32::Foundation::HWND)> {
    use windows_sys::Win32::{
        System::{
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop,
                UOI_NAME,
            },
            Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return None;
        }
        let mut name = [0u16; 128];
        let mut needed = 0;
        let ok = GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            std::mem::size_of_val(&name) as u32,
            &mut needed,
        );
        CloseDesktop(desktop);
        if ok == 0
            || !String::from_utf16_lossy(
                &name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())],
            )
            .eq_ignore_ascii_case("Default")
        {
            return None;
        }
        let window = GetForegroundWindow();
        if window.is_null() {
            return None;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(window, &mut pid) == 0 {
            return None;
        }
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        if process.0.is_null() {
            return Some(("取得できないアプリ".into(), window));
        }
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        if QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut size) == 0 {
            return Some(("取得できないアプリ".into(), window));
        }
        let path = &path[..size as usize];
        let file = path.rsplit(|character| *character == b'\\' as u16).next()?;
        Some((String::from_utf16_lossy(file), window))
    }
}

pub fn center_notice(window: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
                HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
                WS_POPUP, WS_VISIBLE,
            },
        },
    };

    let _dpi = PhysicalCoordinates::enter();
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(
            window,
            GWL_EXSTYLE,
            ((style & !WS_EX_APPWINDOW) | WS_EX_TOOLWINDOW) as isize,
        );
        SetWindowLongPtrW(window, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as isize);

        let bounds = info.rcMonitor;
        let mut rect = RECT::default();
        if SetWindowPos(
            window,
            null_mut(),
            bounds.left,
            bounds.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        ) == 0
            || GetWindowRect(window, &mut rect) == 0
        {
            return false;
        }
        let width = (rect.right - rect.left).min(bounds.right - bounds.left);
        let height = (rect.bottom - rect.top).min(bounds.bottom - bounds.top);
        let gap = GetDpiForWindow(window).max(96) as i32 * 110 / 96;
        let center_y = bounds.top + (bounds.bottom - bounds.top - height) / 2;
        // Keep the action controls below the transparent countdown lettering.
        SetWindowPos(
            window,
            HWND_TOPMOST,
            bounds.left + (bounds.right - bounds.left - width) / 2,
            (center_y + gap).min(bounds.bottom - height),
            width,
            height,
            SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        ) != 0
    }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};

    #[test]
    #[ignore = "uses the monitors attached to an interactive Windows session"]
    fn overlay_client_area_matches_each_physical_monitor() {
        let displays = monitors();
        assert!(!displays.is_empty());
        let _dpi = PhysicalCoordinates::enter();

        for display in &displays {
            let window = unsafe {
                CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    200,
                    150,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                )
            };
            assert!(!window.is_null());
            let covers_monitor = place_overlay(window, *display);
            unsafe { DestroyWindow(window) };
            assert!(
                covers_monitor,
                "client area did not match monitor at ({},{})",
                display.left, display.top
            );
            println!(
                "Matched monitor at ({},{}) with size {}×{} physical pixels",
                display.left,
                display.top,
                display.right - display.left,
                display.bottom - display.top
            );
        }
    }
}
