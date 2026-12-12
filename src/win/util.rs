//! Kleine Win32-Hilfen: UTF-16-Strings, Nachrichten zwischen Threads, Registry, EcoQoS.

use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Memory::{
    SetProcessWorkingSetSizeEx, SETPROCESSWORKINGSETSIZEEX_FLAGS,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

// Eigene Fenster-Nachrichten.
pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_ENUM_DONE: u32 = WM_APP + 2;
pub const WM_APP_DDC_READ: u32 = WM_APP + 3;
pub const WM_APP_WMI_READ: u32 = WM_APP + 4;
pub const WM_APP_WMI_EVENT: u32 = WM_APP + 5;
pub const WM_APP_SHOW: u32 = WM_APP + 6;
pub const WM_APP_CLOSE: u32 = WM_APP + 7;
pub const WM_APP_EDIT_DONE: u32 = WM_APP + 8;
pub const WM_APP_RELAYOUT: u32 = WM_APP + 9;

/// Nullterminierter UTF-16-String.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16-Puffer (bis zur ersten 0) → String.
pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Fenster-Handle, das zwischen Threads verschickt werden darf (nur zum Posten von Nachrichten).
#[derive(Clone, Copy, Debug)]
pub struct Notify(isize);

// SAFETY: Ein HWND ist nur ein Bezeichner; PostMessageW ist aus jedem Thread erlaubt.
unsafe impl Send for Notify {}
unsafe impl Sync for Notify {}

impl Notify {
    pub fn new(hwnd: HWND) -> Self {
        Notify(hwnd.0 as isize)
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    pub fn post(&self, msg: u32, wparam: usize, lparam: isize) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), msg, WPARAM(wparam), LPARAM(lparam));
        }
    }

    /// Schickt einen Box-Wert an das Fenster; der Empfänger holt ihn mit [`take_box`] ab.
    pub fn post_box<T>(&self, msg: u32, wparam: usize, value: Box<T>) {
        let ptr = Box::into_raw(value);
        let ok =
            unsafe { PostMessageW(Some(self.hwnd()), msg, WPARAM(wparam), LPARAM(ptr as isize)) };
        if ok.is_err() {
            // Nicht zugestellt → wieder freigeben.
            drop(unsafe { Box::from_raw(ptr) });
        }
    }
}

/// Holt einen mit [`Notify::post_box`] verschickten Wert ab.
///
/// # Safety
/// `lparam` muss aus `post_box::<T>` stammen und darf nur einmal abgeholt werden.
pub unsafe fn take_box<T>(lparam: LPARAM) -> Box<T> {
    Box::from_raw(lparam.0 as *mut T)
}

/// DWORD aus der Registry lesen.
pub fn reg_dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let (sk, v) = (wide(subkey), wide(value));
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sk.as_ptr()),
            PCWSTR(v.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(data)
}

/// Binärwert aus der Registry lesen.
pub fn reg_binary(
    root: HKEY,
    subkey: &str,
    value: &str,
    flags: REG_ROUTINE_FLAGS,
) -> Option<Vec<u8>> {
    let (sk, v) = (wide(subkey), wide(value));
    let mut buf = vec![0u8; 256];
    let mut size = buf.len() as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(sk.as_ptr()),
            PCWSTR(v.as_ptr()),
            flags | RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if r.is_ok() {
        buf.truncate(size as usize);
        Some(buf)
    } else {
        None
    }
}

/// `true`, wenn Taskleiste/Systemflächen im hellen Modus sind.
pub fn system_uses_light_theme() -> bool {
    reg_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
    )
    .unwrap_or(0)
        != 0
}

/// Effizienzmodus (EcoQoS) an/aus. Im Leerlauf an, während das Flyout offen ist aus.
pub fn set_efficiency_mode(on: bool) {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &state as *const _ as *const c_void,
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// Gibt nicht benötigten Arbeitsspeicher an das System zurück.
pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

/// Skaliert einen Wert von 96 DPI auf `dpi`.
pub fn scale(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// LOWORD/HIWORD-Helfer (vorzeichenbehaftet, wie GET_X_LPARAM/GET_Y_LPARAM).
pub fn loword_i(v: isize) -> i32 {
    (v as u32 & 0xFFFF) as u16 as i16 as i32
}

pub fn hiword_i(v: isize) -> i32 {
    ((v as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}
