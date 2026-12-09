use std::{io::Write, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, SelectObject,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            CopyIcon, DI_MASK, DI_NORMAL, DestroyIcon, DrawIconEx, GCLP_HICON, GCLP_HICONSM,
            GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
            WM_GETICON,
        },
    },
};

const SIZE: i32 = 48;
const ROW_BYTES: usize = SIZE as usize * 4;
const PIXEL_BYTES: usize = SIZE as usize * ROW_BYTES;
const MASK_ROW_BYTES: usize = (SIZE as usize).div_ceil(32) * 4;
const MASK_BYTES: usize = SIZE as usize * MASK_ROW_BYTES;

pub fn cache(window: HWND, destination: &Path) -> Option<()> {
    let icon = copy_window_icon(window)?;
    let bytes = encode(icon);
    unsafe { DestroyIcon(icon) };
    let bytes = bytes?;
    let directory = destination.parent()?;
    std::fs::create_dir_all(directory).ok()?;
    let mut file = tempfile::NamedTempFile::new_in(directory).ok()?;
    file.write_all(&bytes).ok()?;
    file.persist(destination).ok()?;
    Some(())
}

fn copy_window_icon(window: HWND) -> Option<HICON> {
    unsafe {
        let dpi = GetDpiForWindow(window) as isize;
        // Prefer the icon the app actually assigned to this window, not the
        // first executable resource, which can be a legacy compatibility icon.
        for size in [ICON_BIG, ICON_SMALL2] {
            let mut result = 0;
            if SendMessageTimeoutW(
                window,
                WM_GETICON,
                size as usize,
                dpi,
                SMTO_ABORTIFHUNG,
                25,
                &mut result,
            ) != 0
                && result != 0
            {
                let owned = CopyIcon(result as HICON);
                if !owned.is_null() {
                    return Some(owned);
                }
            }
        }
        for index in [GCLP_HICON, GCLP_HICONSM] {
            let result = GetClassLongPtrW(window, index);
            if result != 0 {
                let owned = CopyIcon(result as HICON);
                if !owned.is_null() {
                    return Some(owned);
                }
            }
        }
    }
    None
}

fn encode(icon: HICON) -> Option<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let pixels = if bitmap.is_null() || bits.is_null() {
            None
        } else {
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() {
                None
            } else {
                let pixels = render_icon(dc, icon, bits.cast());
                SelectObject(dc, previous);
                pixels
            }
        };

        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        pixels.map(|pixels| ico(&pixels))
    }
}

unsafe fn render_icon(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    icon: HICON,
    bits: *mut u8,
) -> Option<Vec<u8>> {
    // The color and legacy mask are rendered on the same 32-bit DIB.
    unsafe {
        bits.write_bytes(0, PIXEL_BYTES);
        if DrawIconEx(dc, 0, 0, icon, SIZE, SIZE, 0, null_mut(), DI_NORMAL) == 0 {
            return None;
        }
        let mut pixels = std::slice::from_raw_parts(bits, PIXEL_BYTES).to_vec();
        if pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                let alpha = u16::from(pixel[3]);
                if (1..255).contains(&alpha) {
                    for color in &mut pixel[..3] {
                        *color = ((u16::from(*color) * 255 + alpha / 2) / alpha).min(255) as u8;
                    }
                }
            }
        } else {
            if DrawIconEx(dc, 0, 0, icon, SIZE, SIZE, 0, null_mut(), DI_MASK) == 0 {
                return None;
            }
            for (pixel, mask) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(
                std::slice::from_raw_parts(bits, PIXEL_BYTES)
                    .as_chunks::<4>()
                    .0
                    .iter(),
            ) {
                pixel[3] = if mask[0] == 0 { 255 } else { 0 };
            }
        }
        Some(pixels)
    }
}

fn ico(pixels: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0, 0, 1, 0, 1, 0, SIZE as u8, SIZE as u8, 0, 0, 1, 0, 32, 0];
    bytes.extend(((40 + PIXEL_BYTES + MASK_BYTES) as u32).to_le_bytes());
    bytes.extend(22u32.to_le_bytes());
    bytes.extend(40u32.to_le_bytes());
    bytes.extend(SIZE.to_le_bytes());
    bytes.extend((SIZE * 2).to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(32u16.to_le_bytes());
    bytes.resize(22 + 40, 0);
    bytes.extend(pixels);
    for row in pixels.as_chunks::<ROW_BYTES>().0 {
        let mut mask = [0; MASK_ROW_BYTES];
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                mask[x / 8] |= 1 << (7 - x % 8);
            }
        }
        bytes.extend(mask);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::HashSet, ptr::null};
    use windows_sys::Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SendMessageW,
            WM_SETICON, WS_POPUP,
        },
    };

    #[test]
    fn caches_a_window_icon_without_reducing_the_colors() {
        let local = tempfile::tempdir().unwrap();
        let file = local.path().join("app.ico");
        unsafe {
            let module = GetModuleHandleW(null());
            let icon = LoadImageW(
                module,
                std::ptr::without_provenance(1),
                IMAGE_ICON,
                SIZE,
                SIZE,
                LR_DEFAULTCOLOR,
            ) as HICON;
            assert!(!icon.is_null());
            let window = CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            assert!(!window.is_null());
            SendMessageW(window, WM_SETICON, ICON_BIG as usize, icon as isize);
            let result = cache(window, &file);
            DestroyWindow(window);
            DestroyIcon(icon);
            result.unwrap();
        }
        let bytes = std::fs::read(file).unwrap();
        assert_eq!(u16::from_le_bytes([bytes[12], bytes[13]]), 32);
        assert_eq!(bytes.len(), 22 + 40 + PIXEL_BYTES + MASK_BYTES);
        let colors: HashSet<_> = bytes[62..62 + PIXEL_BYTES]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] != 0)
            .map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        assert!(colors.len() > 16, "only {} colors", colors.len());
    }
}
