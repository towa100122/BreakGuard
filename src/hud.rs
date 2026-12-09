use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET,
        DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC,
        DeleteObject, DrawTextW, FW_NORMAL, GetMonitorInfoW, HFONT, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST,
            RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
            ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

const CLASS: *const u16 = windows_sys::w!("BreakGuard.TransparentCountdown");

pub struct Countdown {
    window: HWND,
    bounds: RECT,
    seconds: Option<u64>,
}

impl Countdown {
    pub fn new(passive: bool) -> Option<Self> {
        unsafe {
            let instance = GetModuleHandleW(null());
            RegisterClassW(&WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(countdown_proc),
                ..Default::default()
            });

            let mut cursor = POINT::default();
            GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let bounds = info.rcMonitor;
            let style = WS_EX_LAYERED
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | if passive { WS_EX_TRANSPARENT } else { 0 };
            let window = CreateWindowExW(
                style,
                CLASS,
                null(),
                WS_POPUP,
                bounds.left,
                bounds.top,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            (!window.is_null()).then_some(Self {
                window,
                bounds,
                seconds: None,
            })
        }
    }

    pub fn update(&mut self, seconds: u64) -> bool {
        if self.seconds == Some(seconds) {
            return true;
        }

        let dpi = unsafe { GetDpiForWindow(self.window) }.max(96) as i32;
        let scale = |value: i32| (value * dpi + 48) / 96;
        let width = scale(420).min(self.bounds.right - self.bounds.left);
        let height = scale(104).min(self.bounds.bottom - self.bounds.top);
        let position = POINT {
            x: self.bounds.left + (self.bounds.right - self.bounds.left - width) / 2,
            y: self.bounds.top + (self.bounds.bottom - self.bounds.top - height) / 2,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = null_mut();
        let drawn = unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return false;
            }
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut data, null_mut(), 0);
            let mut drawn = false;
            if !bitmap.is_null() && !data.is_null() {
                let old = SelectObject(dc, bitmap);
                if !old.is_null() {
                    let pixels = std::slice::from_raw_parts_mut(
                        data.cast::<u8>(),
                        (width * height * 4) as usize,
                    );
                    pixels.fill(0);
                    SetBkMode(dc, TRANSPARENT as i32);
                    SetTextColor(dc, 0x00ff_ffff);
                    let first = font(scale(27));
                    let second = font(scale(21));
                    if !first.is_null() && !second.is_null() {
                        let old_font = SelectObject(dc, first);
                        let mut upper = RECT {
                            left: 0,
                            top: 0,
                            right: width,
                            bottom: height / 2,
                        };
                        let mut lower = RECT {
                            left: 0,
                            top: height / 2,
                            right: width,
                            bottom: height,
                        };
                        let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX;
                        let heading_drawn = DrawTextW(
                            dc,
                            windows_sys::w!("まもなく休憩時間です"),
                            -1,
                            &mut upper,
                            flags,
                        ) != 0;
                        SelectObject(dc, second);
                        let label: Vec<u16> = format!("あと{seconds}秒で始まります")
                            .encode_utf16()
                            .collect();
                        let seconds_drawn =
                            DrawTextW(dc, label.as_ptr(), label.len() as i32, &mut lower, flags)
                                != 0;
                        SelectObject(dc, old_font);

                        paint_alpha(pixels, width as usize, scale(2) as usize);
                        let size = SIZE {
                            cx: width,
                            cy: height,
                        };
                        let origin = POINT::default();
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        drawn = heading_drawn
                            && seconds_drawn
                            && UpdateLayeredWindow(
                                self.window,
                                null_mut(),
                                &position,
                                &size,
                                dc,
                                &origin,
                                0,
                                &blend,
                                ULW_ALPHA,
                            ) != 0;
                    }
                    if !first.is_null() {
                        DeleteObject(first);
                    }
                    if !second.is_null() {
                        DeleteObject(second);
                    }
                    SelectObject(dc, old);
                }
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            drawn
        };

        if drawn {
            if self.seconds.is_none() {
                let shown = unsafe {
                    SetWindowPos(
                        self.window,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ) != 0
                };
                if !shown {
                    return false;
                }
            }
            self.seconds = Some(seconds);
        }
        drawn
    }
}

impl Drop for Countdown {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.window) };
    }
}

unsafe extern "system" fn countdown_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_LBUTTONUP {
        crate::open_countdown_actions();
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn font(pixels: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -pixels,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            0,
            ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32,
            windows_sys::w!("Segoe UI Variable"),
        )
    }
}

fn paint_alpha(pixels: &mut [u8], width: usize, shadow_offset: usize) {
    // DrawTextW's monochrome coverage is in the color bytes, not the alpha byte.
    // Both the lettering and its shadow are premultiplied, with zero alpha elsewhere.
    let coverage: Vec<_> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect();
    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let foreground = u16::from(coverage[index]) * 184 / 255;
        let shadow = if index / width >= shadow_offset && index % width >= shadow_offset {
            u16::from(coverage[index - shadow_offset * width - shadow_offset]) * 152 / 255
        } else {
            0
        };
        let alpha = foreground + shadow * (255 - foreground) / 255;
        *pixel = [
            foreground as u8,
            foreground as u8,
            foreground as u8,
            alpha as u8,
        ];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_glyphs_are_translucent_and_blank_pixels_are_transparent() {
        let mut pixels = [0; 5 * 5 * 4];
        pixels[(5 + 1) * 4] = 255;
        paint_alpha(&mut pixels, 5, 1);
        let pixels = pixels.as_chunks::<4>().0;
        assert_eq!(pixels[0], [0; 4]);
        assert_eq!(pixels[6], [184, 184, 184, 184]);
        assert_eq!(pixels[12], [0, 0, 0, 152]);
        assert_eq!(pixels[24], [0; 4]);
    }

    #[test]
    #[ignore = "uses an interactive Windows desktop"]
    fn windows_composes_the_centered_countdown() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};
        crate::windows::enable_per_monitor_dpi();
        let mut countdown = Countdown::new(true).unwrap();
        assert!(countdown.update(13));
        assert!(countdown.update(12));
        let mut rect = RECT::default();
        assert_ne!(unsafe { IsWindowVisible(countdown.window) }, 0);
        assert_ne!(unsafe { GetWindowRect(countdown.window, &mut rect) }, 0);
        assert!(
            (rect.left + rect.right - countdown.bounds.left - countdown.bounds.right).abs() <= 1
        );
        assert!(
            (rect.top + rect.bottom - countdown.bounds.top - countdown.bounds.bottom).abs() <= 1
        );
    }
}
