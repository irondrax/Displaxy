//! Autostart über `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use super::util::{from_wide, wide};
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "Displaxy";

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

fn current_value() -> Option<String> {
    let (key, name) = (wide(RUN_KEY), wide(VALUE));
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok().then(|| from_wide(&buf))
}

/// Ist Autostart eingetragen?
pub fn is_enabled() -> bool {
    current_value().is_some()
}

/// Wurde die .exe verschoben, wird der Eintrag auf den neuen Pfad aktualisiert.
pub fn refresh_path() {
    if let (Some(cur), Some(cmd)) = (current_value(), command()) {
        if !cur.eq_ignore_ascii_case(&cmd) {
            set(true);
        }
    }
}

/// Autostart ein-/ausschalten.
pub fn set(enabled: bool) -> bool {
    let (key, name) = (wide(RUN_KEY), wide(VALUE));
    unsafe {
        if !enabled {
            let r = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            );
            return r.is_ok();
        }
        let Some(cmd) = command() else { return false };
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_err()
        {
            return false;
        }
        let data: Vec<u8> = wide(&cmd).iter().flat_map(|c| c.to_le_bytes()).collect();
        let ok = RegSetValueExW(hkey, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&data)).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}
