//! Tray-Icon: zur Laufzeit gezeichnete Sonne (hell/dunkel passend zur Taskleiste).

use super::util::WM_APP_TRAY;
use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO, SM_CXSMICON,
};

const ICON_ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Tray {
        let mut t = Tray {
            hwnd,
            icon: HICON::default(),
        };
        t.add();
        t
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        let tip: Vec<u16> = "Displaxy – Bildschirmhelligkeit".encode_utf16().collect();
        let n = tip.len().min(d.szTip.len() - 1);
        d.szTip[..n].copy_from_slice(&tip[..n]);
        d
    }

    /// Icon (neu) anlegen, z. B. auch nach einem Explorer-Neustart.
    pub fn add(&mut self) {
        self.replace_icon();
        let mut d = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    /// Nach Theme- oder DPI-Wechsel neu zeichnen.
    pub fn refresh(&mut self) {
        self.replace_icon();
        let d = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn rect(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconGetRect(&id) }.ok()
    }

    fn replace_icon(&mut self) {
        let old = self.icon;
        self.icon = create_sun_icon();
        if !old.is_invalid() {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let d = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// Abdeckung (0..1) eines Punktes durch die Sonnen-Form, Koordinaten relativ zur Mitte, Einheit = Icongröße.
fn sun_coverage(x: f32, y: f32) -> bool {
    let d = (x * x + y * y).sqrt();
    if d <= 0.20 {
        return true;
    }
    // Acht Strahlen als Kapseln von r=0.30 bis r=0.45.
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let (dx, dy) = (a.cos(), a.sin());
        let t = (x * dx + y * dy).clamp(0.31, 0.44);
        let (px, py) = (dx * t - x, dy * t - y);
        if (px * px + py * py).sqrt() <= 0.055 {
            return true;
        }
    }
    false
}

fn create_sun_icon() -> HICON {
    unsafe {
        let dpi = GetDpiForSystem();
        let n = GetSystemMetricsForDpi(SM_CXSMICON, dpi).clamp(16, 256);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: n,
                biHeight: -n, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HICON::default();
        };
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (n * n) as usize);
        // Gelb wie das App-Symbol, unabhängig vom Taskleisten-Design.
        const YELLOW: (u32, u32, u32) = (0xFF, 0xB9, 0x00);
        const SS: i32 = 4; // 4×4 Supersampling für weiche Kanten
        for y in 0..n {
            for x in 0..n {
                let mut hits = 0;
                for sy in 0..SS {
                    for sx in 0..SS {
                        let fx = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32 - 0.5;
                        let fy = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32 - 0.5;
                        if sun_coverage(fx, fy) {
                            hits += 1;
                        }
                    }
                }
                let a = (hits * 255 / (SS * SS)) as u32;
                // Vormultipliziertes Alpha für weiche Kanten.
                let ch = |c: u32| c * a / 255;
                px[(y * n + x) as usize] =
                    (a << 24) | (ch(YELLOW.0) << 16) | (ch(YELLOW.1) << 8) | ch(YELLOW.2);
            }
        }
        let mask = CreateBitmap(n, n, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
