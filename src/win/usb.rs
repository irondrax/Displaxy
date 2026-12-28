//! Hintergrundbeleuchtung über USB (HID) für Displays ohne DDC/CI.
//!
//! Bisher ein Gerät: Elecrow 5″ „Display-C“ (DLH04950B). Der Befehl entspricht dem, was
//! Elecrows eigenes Programm „LCD-USB-BRIGHTNESS“ sendet. Lesen lässt sich der Wert nicht.

use crate::logic::MAX;
use crate::slot::Slot;
use std::sync::Arc;
use std::time::Duration;
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetHidGuid, HidD_GetPreparsedData, HidP_GetCaps, HIDP_CAPS,
    HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};

const DEVICE: &str = "vid_0484&pid_5750";
/// Herstellerkanal; die übrigen HID-Kanäle des Geräts gehören zum Touch.
const VENDOR_PAGE: u16 = 0xFF00;

/// Gehört der Gerätepfad zu einem unterstützten Display?
pub fn is_supported(path: &str) -> bool {
    path.to_ascii_lowercase().contains(DEVICE)
}

pub fn hid_guid() -> GUID {
    unsafe { HidD_GetHidGuid() }
}

/// Bericht mit `len` Bytes (≥ 7). Wertebereich wie im Hersteller-Programm: 5–100 % → 4–90.
fn report(percent: u32, len: usize) -> Vec<u8> {
    let raw = percent.clamp(5, MAX) * 90 / MAX;
    let mut r = vec![0x04, 0xAA, 0x01, 0x00, 0x00, 0x00, raw as u8];
    r.resize(len.max(r.len()), 0);
    r
}

struct File(HANDLE);

impl Drop for File {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(path: &str, access: u32) -> Option<File> {
    unsafe {
        CreateFileW(
            &HSTRING::from(path),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()
    .map(File)
}

/// Länge der Ausgabe-Berichte, falls dies der Herstellerkanal ist.
fn output_len(f: &File) -> Option<usize> {
    unsafe {
        let mut data = PHIDP_PREPARSED_DATA::default();
        if HidD_GetPreparsedData(f.0, &mut data) == 0 {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        let ok = HidP_GetCaps(data, &mut caps) == HIDP_STATUS_SUCCESS;
        HidD_FreePreparsedData(data);
        let len = caps.OutputReportByteLength as usize;
        (ok && caps.UsagePage == VENDOR_PAGE && len >= 7).then_some(len)
    }
}

/// Ein unterstütztes, angeschlossenes Display.
#[derive(Clone, Debug, PartialEq)]
pub struct UsbDisplay {
    path: String,
    len: usize,
}

/// Sucht unterstützte Displays (sendet nichts).
pub fn find() -> Vec<UsbDisplay> {
    let guid = hid_guid();
    let mut size = 0u32;
    let mut buf;
    unsafe {
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        if CM_Get_Device_Interface_List_SizeW(&mut size, &guid, PCWSTR::null(), flags) != CR_SUCCESS
        {
            return Vec::new();
        }
        buf = vec![0u16; size as usize];
        if CM_Get_Device_Interface_ListW(&guid, PCWSTR::null(), &mut buf, flags) != CR_SUCCESS {
            return Vec::new();
        }
    }
    buf.split(|&c| c == 0)
        .map(String::from_utf16_lossy)
        .filter(|p| is_supported(p))
        .filter_map(|path| {
            let len = output_len(&open(&path, 0)?)?;
            Some(UsbDisplay { path, len })
        })
        .collect()
}

/// Setzt die Helligkeit in einem eigenen Thread („letzter Wert gewinnt“).
pub struct UsbWorker {
    slot: Arc<Slot>,
}

impl UsbWorker {
    pub fn spawn(display: UsbDisplay) -> UsbWorker {
        let slot = Arc::new(Slot::default());
        let s = slot.clone();
        let _ = std::thread::Builder::new()
            .name("usb".into())
            .stack_size(128 * 1024)
            .spawn(move || loop {
                let job = s.wait();
                if let Some(b) = job.brightness {
                    // Je Befehl neu öffnen: übersteht Ab- und Anstecken.
                    if let Some(f) = open(&display.path, GENERIC_WRITE.0) {
                        let _ =
                            unsafe { WriteFile(f.0, Some(&report(b, display.len)), None, None) };
                    }
                }
                if job.quit {
                    break;
                }
                // Beim Ziehen das kleine Steuergerät nicht überfluten.
                std::thread::sleep(Duration::from_millis(20));
            });
        UsbWorker { slot }
    }

    pub fn set_brightness(&self, percent: u32) {
        self.slot.update(|p| p.brightness = Some(percent));
    }
}

impl Drop for UsbWorker {
    fn drop(&mut self) {
        self.slot.update(|p| p.quit = true);
    }
}

#[cfg(test)]
impl UsbDisplay {
    pub fn fake() -> UsbDisplay {
        UsbDisplay {
            path: r"\\?\displaxy-test-gibt-es-nicht".into(),
            len: 64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_matches_vendor_tool() {
        let r = report(100, 64);
        assert_eq!(r.len(), 64);
        assert_eq!(r[..7], [0x04, 0xAA, 0x01, 0, 0, 0, 90]);
        assert!(r[7..].iter().all(|&b| b == 0));
        assert_eq!(report(50, 64)[6], 45);
        // Nie ganz aus.
        assert_eq!(report(0, 64)[6], 4);
    }

    #[test]
    fn only_the_known_device_is_used() {
        assert!(is_supported(r"\\?\HID#VID_0484&PID_5750&Col02#8&1"));
        assert!(!is_supported(r"\\?\HID#VID_046D&PID_C52B&MI_00#8&1"));
        find(); // darf auch ohne Gerät nicht scheitern
    }
}
