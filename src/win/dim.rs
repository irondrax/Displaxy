//! Software-Abdunklung (Monitore ohne DDC/CI und „Extra dunkel“): ein schwarzes, durchsichtiges Fenster über der
//! Monitorfläche. Maus und Touch gehen hindurch; bei 100 % existiert kein Fenster.

use super::hinstance;
use crate::logic::{dim_alpha, MAX};
use std::sync::Once;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("DisplaxyDim");

struct Overlay {
    hwnd: HWND,
    hook: HWINEVENTHOOK,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            if !self.hook.is_invalid() {
                let _ = UnhookWinEvent(self.hook);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Abdunklung eines Monitors. Nur im Haupt-Thread verwenden.
pub struct Dim {
    area: RECT,
    alpha: u8,
    overlay: Option<Overlay>,
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Anderes Fenster aktiviert: Die Taskleiste u. ä. schiebt sich sonst über die Abdunklung.
extern "system" fn on_foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    unsafe {
        let mut windows = Vec::new();
        let mut prev = None;
        while let Ok(h) = FindWindowExW(None, prev, CLASS, PCWSTR::null()) {
            windows.push(h);
            prev = Some(h);
        }
        for h in windows {
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

impl Overlay {
    fn new(area: RECT, alpha: u8) -> Option<Overlay> {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: hinstance(),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                CLASS,
                PCWSTR::null(),
                WS_POPUP,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                None,
                None,
                Some(hinstance()),
                None,
            )
            .ok()?;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
            // Bildschirmfotos und Freigaben bleiben hell (ab Windows 10 2004).
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            Some(Overlay { hwnd, hook })
        }
    }
}

impl Dim {
    pub fn new(area: RECT) -> Dim {
        Dim {
            area,
            alpha: 0,
            overlay: None,
        }
    }

    /// Neue Monitorfläche (Auflösung/Anordnung geändert).
    pub fn set_area(&mut self, area: RECT) {
        if self.area == area {
            return;
        }
        self.area = area;
        if let Some(o) = &self.overlay {
            unsafe {
                let _ = SetWindowPos(
                    o.hwnd,
                    Some(HWND_TOPMOST),
                    area.left,
                    area.top,
                    area.right - area.left,
                    area.bottom - area.top,
                    SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn set_brightness(&mut self, percent: u32) {
        if percent >= MAX {
            self.overlay = None;
            return;
        }
        let alpha = dim_alpha(percent);
        match &self.overlay {
            Some(_) if self.alpha == alpha => {}
            Some(o) => unsafe {
                let _ = SetLayeredWindowAttributes(o.hwnd, COLORREF(0), alpha, LWA_ALPHA);
            },
            None => self.overlay = Overlay::new(self.area, alpha),
        }
        self.alpha = alpha;
    }

    #[cfg(test)]
    pub fn window(&self) -> Option<HWND> {
        self.overlay.as_ref().map(|o| o.hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_exists_only_when_dimmed() {
        let area = |w| RECT {
            left: 10,
            top: 20,
            right: 10 + w,
            bottom: 220,
        };
        let mut d = Dim::new(area(300));
        d.set_brightness(100);
        assert!(d.window().is_none());

        d.set_brightness(40);
        let h = d.window().expect("Fenster");
        unsafe {
            let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32);
            for s in [
                WS_EX_LAYERED,
                WS_EX_TRANSPARENT,
                WS_EX_NOACTIVATE,
                WS_EX_TOPMOST,
            ] {
                assert!(ex.contains(s), "{s:?} fehlt");
            }
            let mut alpha = 0u8;
            GetLayeredWindowAttributes(h, None, Some(&mut alpha), None).unwrap();
            assert_eq!(alpha, dim_alpha(40));
            let mut r = RECT::default();
            d.set_area(area(500));
            GetWindowRect(h, &mut r).unwrap();
            assert_eq!(r, area(500));
        }
        d.set_brightness(20);
        assert_eq!(d.window(), Some(h)); // gleiches Fenster → kein Flackern
        d.set_brightness(100);
        assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
    }
}
