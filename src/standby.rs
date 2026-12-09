use std::{
    cell::{Cell, RefCell},
    io,
    mem::size_of,
    ptr::{null, null_mut},
    time::Instant,
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

use crate::{
    StatusIcon,
    timer::{Status, Timer},
    ui::Screen,
    usage::UsageLog,
    windows::{self, ControlEvents},
};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const TIMER_ID: usize = 1;
const OPEN: usize = 1;
const START: usize = 2;
const PAUSE: usize = 3;
const SETTINGS: usize = 4;
const EXIT: usize = 5;
const WINDOW_CLASS: *const u16 = windows_sys::w!("BreakGuard.Standby");

#[derive(Clone, Copy)]
pub enum Wake {
    Screen(Screen),
    Break,
    Exit,
}

struct Standby<'a> {
    timer: RefCell<&'a mut Timer>,
    usage: RefCell<&'a mut UsageLog>,
    last_status: Cell<StatusIcon>,
    events: &'a ControlEvents,
    wake: Cell<Option<Wake>>,
    tray: Cell<NOTIFYICONDATAW>,
    registered: Cell<bool>,
    taskbar_created: u32,
}

impl Standby<'_> {
    fn add_icon(&self) {
        let mut icon = self.tray.get();
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &icon) } != 0;
        if added {
            icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            unsafe { Shell_NotifyIconW(NIM_SETVERSION, &icon) };
        }
        self.registered.set(added);
    }

    fn finish(&self, wake: Wake) {
        if self.wake.get().is_none() {
            self.wake.set(Some(wake));
            unsafe {
                EndMenu();
                PostQuitMessage(0);
            }
        }
    }

    fn tick(&self) {
        if self.wake.get().is_some() {
            return;
        }
        if self.events.quit.signaled() {
            self.finish(Wake::Exit);
            return;
        }
        if self.events.show.signaled() {
            self.finish(Wake::Screen(Screen::Timer));
            return;
        }
        let now = Instant::now();
        let mut timer = self.timer.borrow_mut();
        let idle = windows::idle_time();
        self.usage.borrow_mut().tick(now, timer.records_usage(idle));
        if self.events.unlock_requested() {
            timer.reset(now);
        } else {
            timer.tick(now, idle);
        }
        let snapshot = timer.snapshot(now);
        let status = StatusIcon::select(&snapshot);
        if status != self.last_status.get() {
            let mut icon = self.tray.get();
            icon.hIcon = unsafe {
                LoadIconW(
                    GetModuleHandleW(null()),
                    std::ptr::without_provenance(status.resource()),
                )
            };
            icon.szTip.fill(0);
            let tip = wide(status.tooltip());
            icon.szTip[..tip.len()].copy_from_slice(&tip);
            self.tray.set(icon);
            self.last_status.set(status);
            if self.registered.get() && unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) } == 0 {
                self.registered.set(false);
            }
        }
        if matches!(snapshot.status, Status::Warning | Status::Break) {
            self.finish(Wake::Break);
        }
        if !self.registered.get() {
            self.add_icon();
        }
    }

    fn menu(&self, hwnd: HWND, anchor: WPARAM) {
        let status = self.timer.borrow().snapshot(Instant::now()).status;
        let can_pause = matches!(status, Status::Work | Status::Paused);
        let pause = if status == Status::Paused {
            "計測を再開"
        } else {
            "一時停止"
        };
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let item = |id, text: &str, flags| {
                AppendMenuW(menu, MF_STRING | flags, id, wide(text).as_ptr());
            };
            item(OPEN, "BreakGuardを開く", 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            item(START, "今すぐ休憩", 0);
            item(PAUSE, pause, if can_pause { 0 } else { MF_GRAYED });
            item(SETTINGS, "設定", 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            item(EXIT, "終了", 0);

            let mut point = POINT {
                x: anchor as i16 as i32,
                y: (anchor >> 16) as i16 as i32,
            };
            if point.x == -1 && point.y == -1 {
                GetCursorPos(&mut point);
            }
            SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);

            if self.wake.get().is_some() {
                return;
            }
            match command as usize {
                OPEN => self.finish(Wake::Screen(Screen::Timer)),
                SETTINGS => self.finish(Wake::Screen(Screen::Settings)),
                START => {
                    self.timer.borrow_mut().start_break(Instant::now());
                    self.finish(Wake::Break);
                }
                PAUSE => {
                    if self.timer.borrow_mut().toggle_pause(Instant::now()) {
                        self.usage
                            .borrow_mut()
                            .record_action(crate::usage::Action::Pause);
                    }
                }
                EXIT => self.finish(Wake::Exit),
                _ => {}
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lp as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    let state = unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Standby<'_>).as_ref() };
    if let Some(state) = state {
        match message {
            WM_TIMER if wp == TIMER_ID => state.tick(),
            WM_CLOSE => state.finish(Wake::Exit),
            WM_ENDSESSION if wp != 0 => state.finish(Wake::Exit),
            TRAY_MESSAGE => match lp as u16 as u32 {
                NIN_SELECT | NIN_KEYSELECT => state.finish(Wake::Screen(Screen::Timer)),
                WM_CONTEXTMENU => state.menu(hwnd, wp),
                _ => {}
            },
            message if message == state.taskbar_created && message != 0 => state.add_icon(),
            _ => return unsafe { DefWindowProcW(hwnd, message, wp, lp) },
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, message, wp, lp) }
}

pub fn run(timer: &mut Timer, usage: &mut UsageLog, events: &ControlEvents) -> io::Result<Wake> {
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let state = Standby {
        timer: RefCell::new(timer),
        usage: RefCell::new(usage),
        last_status: Cell::new(StatusIcon::Normal),
        events,
        wake: Cell::new(None),
        tray: Cell::new(NOTIFYICONDATAW::default()),
        registered: Cell::new(false),
        taskbar_created: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
    };
    // The hidden window borrows state until it is destroyed, on this same UI thread.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            WINDOW_CLASS,
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            (&raw const state).cast(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY_MESSAGE,
        hIcon: unsafe { LoadIconW(instance, std::ptr::without_provenance(1)) },
        ..Default::default()
    };
    let tip = wide("BreakGuard");
    icon.szTip[..tip.len()].copy_from_slice(&tip);
    state.tray.set(icon);
    state.add_icon();

    let result = if unsafe { SetTimer(hwnd, TIMER_ID, 250, None) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        let mut message = MSG::default();
        loop {
            match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
                -1 => break Err(io::Error::last_os_error()),
                0 => break Ok(state.wake.get().unwrap_or(Wake::Exit)),
                _ => unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                },
            }
        }
    };

    unsafe {
        KillTimer(hwnd, TIMER_ID);
        if state.registered.get() {
            Shell_NotifyIconW(NIM_DELETE, &icon);
        }
        DestroyWindow(hwnd);
        UnregisterClassW(WINDOW_CLASS, instance);
    }
    result
}
