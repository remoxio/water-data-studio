//! Windows: the message font from the system metrics and the accent colour
//! from the desktop window manager's settings.

use std::ffi::c_void;
use std::mem::size_of;

use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW,
};

use crate::{DesktopStyle, Font, Palettes, Rgb, typical};

pub(crate) fn detect() -> DesktopStyle {
    DesktopStyle {
        font: message_font(),
        mono_font: None,
        accent: accent_color(),
        pixels_per_point: 96.0 / 72.0,
        palettes: Palettes::Typical {
            light: typical::WINDOWS_LIGHT,
            dark: typical::WINDOWS_DARK,
        },
    }
}

/// The font Windows uses for message boxes and most UI text (Segoe UI 9 pt
/// by default).
fn message_font() -> Option<Font> {
    // SAFETY: NONCLIENTMETRICSW is plain data; zero is a valid start and
    // the call fills it in, given its size.
    let mut metrics: NONCLIENTMETRICSW = unsafe { std::mem::zeroed() };
    metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            &mut metrics as *mut _ as *mut c_void,
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    let font = metrics.lfMessageFont;
    let len = font
        .lfFaceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(font.lfFaceName.len());
    let family = String::from_utf16_lossy(&font.lfFaceName[..len]);
    // A negative height is the character height in pixels at the system DPI.
    let dpi = unsafe { GetDpiForSystem() }.max(1) as f32;
    let points = font.lfHeight.unsigned_abs() as f32 * 72.0 / dpi;
    (!family.is_empty() && points > 0.0).then_some(Font { family, points })
}

/// The accent colour, stored by the window manager as 0xAABBGGRR.
fn accent_color() -> Option<Rgb> {
    let key: Vec<u16> = "Software\\Microsoft\\Windows\\DWM\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "AccentColor\0".encode_utf16().collect();
    let mut data: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: both strings are NUL-terminated; `data` holds a DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    (status == 0).then(|| {
        let [r, g, b, _] = data.to_le_bytes();
        Rgb(r, g, b)
    })
}
