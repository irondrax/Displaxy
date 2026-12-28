//! Monitor-Erkennung: Anzeigepfade (Namen, stabile IDs, intern/extern) + DDC/CI-Handles.

use super::util::from_wide;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitor, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, QueryDisplayConfig, SetVCPFeature,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, PHYSICAL_MONITOR,
    QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};

/// VCP-Code für Helligkeit.
pub const VCP_BRIGHTNESS: u8 = 0x10;
/// VCP-Code für Kontrast.
pub const VCP_CONTRAST: u8 = 0x12;

/// Handle eines physischen Monitors (DDC/CI). Wird beim Drop freigegeben.
pub struct PhysHandle(pub(super) isize);

// SAFETY: Physische Monitor-Handles dürfen aus jedem Thread benutzt werden;
// wir benutzen jedes Handle nur aus genau einem Thread gleichzeitig.
unsafe impl Send for PhysHandle {}

impl PhysHandle {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }

    /// Liest einen VCP-Wert: (aktuell, maximal).
    pub fn get_vcp(&self, code: u8) -> Option<(u32, u32)> {
        let (mut cur, mut max) = (0u32, 0u32);
        // DDC/CI ist gelegentlich unzuverlässig → ein zweiter Versuch.
        for _ in 0..2 {
            let ok = unsafe {
                GetVCPFeatureAndVCPFeatureReply(self.handle(), code, None, &mut cur, Some(&mut max))
            };
            if ok != 0 && max > 0 {
                return Some((cur.min(max), max));
            }
        }
        None
    }

    /// Setzt einen VCP-Wert (Rohwert).
    pub fn set_vcp(&self, code: u8, raw: u32) -> bool {
        unsafe { SetVCPFeature(self.handle(), code, raw) != 0 }
    }
}

impl Drop for PhysHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitor(self.handle());
        }
    }
}

/// Ein extern per DDC/CI steuerbarer Monitor.
pub struct Ddc {
    pub handle: PhysHandle,
    /// (aktuell, maximal) als Rohwerte.
    pub brightness: (u32, u32),
    pub contrast: Option<(u32, u32)>,
}

/// Ergebnis der Erkennung für einen Bildschirm.
pub struct Found {
    /// Stabile ID (Geräte-Pfad des Monitors).
    pub id: String,
    pub name: String,
    pub internal: bool,
    /// Fläche auf dem Desktop.
    pub area: RECT,
    /// Dupliziert: Dieselbe Fläche erscheint auch auf anderen Bildschirmen.
    pub shared: bool,
    /// Nur bei externen Monitoren mit DDC/CI; sonst bleibt die Software-Abdunklung.
    pub ddc: Option<Ddc>,
}

struct Target {
    name: String,
    path: String,
    internal: bool,
}

/// Anzeigepfade: GDI-Gerätename (`\\.\DISPLAY1`) → angeschlossene Monitore.
fn display_targets() -> HashMap<String, Vec<Target>> {
    let mut map: HashMap<String, Vec<Target>> = HashMap::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return map;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut np,
            paths.as_mut_ptr(),
            &mut nm,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return map;
        }
        paths.truncate(np as usize);

        for p in &paths {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                continue;
            }
            let tech = tgt.outputTechnology;
            let internal = tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED;
            map.entry(from_wide(&src.viewGdiDeviceName))
                .or_default()
                .push(Target {
                    name: from_wide(&tgt.monitorFriendlyDeviceName),
                    path: from_wide(&tgt.monitorDevicePath),
                    internal,
                });
        }
    }
    map
}

unsafe extern "system" fn enum_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rc: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let list = &mut *(data.0 as *mut Vec<HMONITOR>);
    list.push(hmon);
    true.into()
}

/// Erkennt alle Bildschirme. Langsam (DDC/CI-Abfragen) → nur im Hintergrund-Thread aufrufen.
/// Der zweite Wert ist `true`, wenn ein angeschlossener externer Bildschirm (noch) nicht auf
/// DDC/CI antwortet, z. B. kurz nach dem Aufwachen.
pub fn enumerate() -> (Vec<Found>, bool) {
    let mut targets = display_targets();
    let mut hmons: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut hmons as *mut _ as isize),
        );
    }

    let mut found = Vec::new();
    let mut have_internal = false;
    let mut silent = false;
    for hmon in hmons {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !unsafe { GetMonitorInfoW(hmon, &mut info.monitorInfo) }.as_bool() {
            continue;
        }
        let device = from_wide(&info.szDevice);
        let area = info.monitorInfo.rcMonitor;

        let mut physical: Vec<PHYSICAL_MONITOR> = Vec::new();
        let mut count = 0u32;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.is_ok() && count > 0
        {
            physical = vec![PHYSICAL_MONITOR::default(); count as usize];
            if unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut physical) }.is_err() {
                physical.clear();
            }
        }
        // Jedes physische Handle wird genau einmal in ein PhysHandle verpackt (→ freigegeben).
        let mut handles: Vec<Option<(PhysHandle, String)>> = physical
            .iter()
            .map(|p| {
                // PHYSICAL_MONITOR ist gepackt → Felder kopieren statt referenzieren.
                let (h, desc) = (p.hPhysicalMonitor, p.szPhysicalMonitorDescription);
                Some((PhysHandle(h.0 as isize), from_wide(&desc)))
            })
            .collect();

        let tgts = targets.remove(&device).unwrap_or_default();
        let n = tgts.len().max(handles.len());
        silent |= n == 0;
        for k in 0..n {
            let tgt = tgts.get(k);
            let phys = handles.get_mut(k).and_then(Option::take);
            let internal = tgt.is_some_and(|t| t.internal);
            let id = match tgt {
                Some(t) if !t.path.is_empty() => t.path.clone(),
                _ => format!("{device}#{k}"),
            };
            let desc = phys.as_ref().map(|(_, d)| d.clone()).unwrap_or_default();
            let name = tgt
                .map(|t| t.name.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| Some(desc.trim().to_owned()).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| {
                    if internal {
                        "Integrierter Bildschirm".into()
                    } else {
                        "Monitor".into()
                    }
                });

            if internal {
                // Interne Bildschirme werden über WMI gesteuert, nicht über DDC/CI.
                drop(phys);
                if !have_internal {
                    have_internal = true;
                    found.push(Found {
                        id,
                        name,
                        internal: true,
                        area,
                        shared: n > 1,
                        ddc: None,
                    });
                }
                continue;
            }
            let ddc = phys.and_then(|(handle, _)| {
                let brightness = handle.get_vcp(VCP_BRIGHTNESS)?;
                let contrast = handle.get_vcp(VCP_CONTRAST);
                Some(Ddc {
                    handle,
                    brightness,
                    contrast,
                })
            });
            if ddc.is_none() {
                silent = true;
                // Dupliziert: Abdunkeln träfe auch die anderen Bildschirme.
                if n > 1 {
                    continue;
                }
            }
            found.push(Found {
                id,
                name,
                internal: false,
                area,
                shared: n > 1,
                ddc,
            });
        }
    }
    // Nach Anordnung sortieren: von links nach rechts, dann von oben nach unten.
    found.sort_by_key(|f| (f.area.left, f.area.top));
    (found, silent)
}
