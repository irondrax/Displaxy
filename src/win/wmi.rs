//! Interner Laptop-Bildschirm über WMI (`root\WMI`):
//! lesen (`WmiMonitorBrightness`), setzen (`WmiMonitorBrightnessMethods.WmiSetBrightness`)
//! und Änderungen über den Windows-Helligkeitsregler mitbekommen (`WmiMonitorBrightnessEvent`).

use super::util::{Notify, WM_APP_WMI_EVENT, WM_APP_WMI_READ};
use super::worker::Slot;
use std::sync::Arc;
use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

/// `wparam` von `WM_APP_WMI_READ`, wenn kein interner Bildschirm per WMI steuerbar ist.
pub const NO_VALUE: usize = usize::MAX;

struct ComGuard;

impl ComGuard {
    fn init() -> Option<ComGuard> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .is_ok()
            .then_some(ComGuard)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn connect() -> windows::core::Result<IWbemServices> {
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let empty = BSTR::new();
        let svc = locator.ConnectServer(
            &BSTR::from(r"ROOT\WMI"),
            &empty,
            &empty,
            &empty,
            0,
            &empty,
            None,
        )?;
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(svc)
    }
}

fn query(svc: &IWbemServices, wql: &str) -> windows::core::Result<IEnumWbemClassObject> {
    unsafe {
        svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
}

fn next(e: &IEnumWbemClassObject) -> Option<IWbemClassObject> {
    let mut objs = [None];
    let mut n = 0u32;
    let hr = unsafe { e.Next(WBEM_INFINITE, &mut objs, &mut n) };
    if hr.is_err() || n == 0 {
        return None;
    }
    objs[0].take()
}

fn get_u32(obj: &IWbemClassObject, name: PCWSTR) -> Option<u32> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut v, None, None) }.ok()?;
    u32::try_from(&v).ok()
}

fn get_bstr(obj: &IWbemClassObject, name: PCWSTR) -> Option<BSTR> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut v, None, None) }.ok()?;
    BSTR::try_from(&v).ok()
}

/// Aktuelle Helligkeit des internen Bildschirms (0..=100).
fn read_brightness(svc: &IWbemServices) -> Option<u32> {
    let e = query(
        svc,
        "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE",
    )
    .ok()?;
    let obj = next(&e)?;
    get_u32(&obj, w!("CurrentBrightness")).map(|v| v.min(100))
}

/// Zwischengespeicherte Daten für `WmiSetBrightness`.
struct Setter {
    path: BSTR,
    in_sig: IWbemClassObject,
}

impl Setter {
    fn new(svc: &IWbemServices) -> Option<Setter> {
        let e = query(
            svc,
            "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active=TRUE",
        )
        .ok()?;
        let inst = next(&e)?;
        let path = get_bstr(&inst, w!("__PATH"))?;
        let mut class: Option<IWbemClassObject> = None;
        unsafe {
            svc.GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class),
                None,
            )
        }
        .ok()?;
        let mut in_sig: Option<IWbemClassObject> = None;
        unsafe { class?.GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, std::ptr::null_mut()) }
            .ok()?;
        Some(Setter {
            path,
            in_sig: in_sig?,
        })
    }

    fn set(&self, svc: &IWbemServices, percent: u32) -> bool {
        unsafe {
            let Ok(params) = self.in_sig.SpawnInstance(0) else {
                return false;
            };
            // Timeout (uint32, Sekunden) wird von WMI als VT_I4 erwartet, Brightness (uint8) als VT_UI1.
            if params
                .Put(w!("Timeout"), 0, &VARIANT::from(1i32), 0)
                .is_err()
                || params
                    .Put(
                        w!("Brightness"),
                        0,
                        &VARIANT::from(percent.min(100) as u8),
                        0,
                    )
                    .is_err()
            {
                return false;
            }
            svc.ExecMethod(
                &self.path,
                &BSTR::from("WmiSetBrightness"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &params,
                None,
                None,
            )
            .is_ok()
        }
    }
}

/// Steuert den internen Bildschirm in einem eigenen Thread („letzter Wert gewinnt“).
pub struct WmiWorker {
    slot: Arc<Slot>,
}

impl WmiWorker {
    pub fn spawn(notify: Notify) -> WmiWorker {
        let slot = Arc::new(Slot::default());
        let s = slot.clone();
        let _ = std::thread::Builder::new()
            .name("wmi".into())
            .stack_size(256 * 1024)
            .spawn(move || run_worker(notify, &s));
        WmiWorker { slot }
    }

    pub fn set_brightness(&self, percent: u32) {
        self.slot.update(|p| p.brightness = Some(percent));
    }

    pub fn request_read(&self) {
        self.slot.update(|p| p.read = true);
    }
}

impl Drop for WmiWorker {
    fn drop(&mut self) {
        self.slot.update(|p| p.quit = true);
    }
}

fn run_worker(notify: Notify, slot: &Slot) {
    let Some(_com) = ComGuard::init() else { return };
    let mut svc: Option<IWbemServices> = None;
    let mut setter: Option<Setter> = None;
    loop {
        let job = slot.wait();
        if job.quit {
            break;
        }
        if svc.is_none() {
            svc = connect().ok();
        }
        let Some(s) = svc.as_ref() else {
            if job.read {
                notify.post(WM_APP_WMI_READ, NO_VALUE, 0);
            }
            continue;
        };
        if let Some(b) = job.brightness {
            if setter.is_none() {
                setter = Setter::new(s);
            }
            let ok = setter.as_ref().is_some_and(|st| st.set(s, b));
            if !ok {
                // Beim nächsten Mal neu aufbauen (z. B. nach Standby oder Treiberwechsel).
                setter = None;
            }
        }
        if job.read {
            let v = read_brightness(s);
            notify.post(WM_APP_WMI_READ, v.map_or(NO_VALUE, |v| v as usize), 0);
        }
    }
}

/// Startet einen Thread, der auf Helligkeitsänderungen des internen Bildschirms wartet
/// (Windows-Regler, Fn-Tasten, Energiesparpläne …). Blockiert ohne CPU-Last.
pub fn spawn_event_listener(notify: Notify) {
    let _ = std::thread::Builder::new()
        .name("wmi-events".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let Some(_com) = ComGuard::init() else { return };
            // Bei Fehlern (z. B. WMI-Dienst neu gestartet) nach einer Pause erneut verbinden.
            for _ in 0..20 {
                if let Ok(svc) = connect() {
                    let events = unsafe {
                        svc.ExecNotificationQuery(
                            &BSTR::from("WQL"),
                            &BSTR::from("SELECT * FROM WmiMonitorBrightnessEvent"),
                            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                            None,
                        )
                    };
                    if let Ok(events) = events {
                        while let Some(ev) = next(&events) {
                            if let Some(b) = get_u32(&ev, w!("Brightness")) {
                                notify.post(WM_APP_WMI_EVENT, b.min(100) as usize, 0);
                            }
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
        });
}
