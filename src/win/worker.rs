//! Hintergrund-Threads für langsame Hardware-Zugriffe.
//!
//! Jeder Monitor bekommt einen eigenen Thread; Aufträge laufen über [`Slot`]
//! („letzter Wert gewinnt“).

use super::monitors::{PhysHandle, VCP_BRIGHTNESS, VCP_CONTRAST};
use super::util::{Notify, WM_APP_DDC_READ};
use crate::logic::{percent_to_raw, raw_to_percent};
use crate::slot::Slot;
use std::sync::Arc;

/// Gelesene Werte eines externen Monitors (Prozent).
pub struct ReadResult {
    pub id: String,
    pub brightness: Option<u32>,
    pub contrast: Option<u32>,
}

/// Steuert einen externen Monitor über DDC/CI in einem eigenen Thread.
pub struct DdcWorker {
    slot: Arc<Slot>,
}

impl DdcWorker {
    pub fn spawn(
        id: String,
        handle: PhysHandle,
        brightness_max: u32,
        contrast_max: Option<u32>,
        notify: Notify,
    ) -> Self {
        let slot = Arc::new(Slot::default());
        let s = slot.clone();
        // Schlägt das Starten fehl, laufen Aufträge ins Leere – der Monitor bleibt dann ungesteuert.
        let _ = std::thread::Builder::new()
            .name("ddc".into())
            .stack_size(128 * 1024)
            .spawn(move || run_ddc(id, handle, brightness_max, contrast_max, notify, &s));
        DdcWorker { slot }
    }

    pub fn set_brightness(&self, percent: u32) {
        self.slot.update(|p| p.brightness = Some(percent));
    }

    pub fn set_contrast(&self, percent: u32) {
        self.slot.update(|p| p.contrast = Some(percent));
    }

    pub fn request_read(&self) {
        self.slot.update(|p| p.read = true);
    }
}

impl Drop for DdcWorker {
    fn drop(&mut self) {
        self.slot.update(|p| p.quit = true);
    }
}

fn run_ddc(
    id: String,
    handle: PhysHandle,
    mut bmax: u32,
    mut cmax: Option<u32>,
    notify: Notify,
    slot: &Slot,
) {
    loop {
        let job = slot.wait();
        if job.quit {
            break;
        }
        if let Some(b) = job.brightness {
            handle.set_vcp(VCP_BRIGHTNESS, percent_to_raw(b, bmax));
        }
        if let (Some(c), Some(max)) = (job.contrast, cmax) {
            handle.set_vcp(VCP_CONTRAST, percent_to_raw(c, max));
        }
        if job.read {
            let b = handle.get_vcp(VCP_BRIGHTNESS).map(|(cur, max)| {
                bmax = max;
                raw_to_percent(cur, max)
            });
            let c = if cmax.is_some() {
                handle.get_vcp(VCP_CONTRAST).map(|(cur, max)| {
                    cmax = Some(max);
                    raw_to_percent(cur, max)
                })
            } else {
                None
            };
            notify.post_box(
                WM_APP_DDC_READ,
                0,
                Box::new(ReadResult {
                    id: id.clone(),
                    brightness: b,
                    contrast: c,
                }),
            );
        }
    }
    // `handle` wird hier freigegeben (DestroyPhysicalMonitor).
    drop(handle);
}
