//! DDC-Thread je externem Monitor und Rückmeldungen an die Ereignisschleife.

use super::ddc::{Bus, VCP_BRIGHTNESS, VCP_CONTRAST};
use super::monitors::Scan;
use crate::logic::{percent_to_raw, raw_to_percent};
use crate::slot::Slot;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};

/// Nachricht eines Hintergrund-Threads an die Ereignisschleife.
pub enum Msg {
    Scanned(Scan),
    Read {
        id: String,
        brightness: Option<u32>,
        contrast: Option<u32>,
    },
}

/// Warteschlange mit eventfd, damit `poll()` beim Eintreffen aufwacht.
pub struct Queue {
    items: Mutex<Vec<Msg>>,
    efd: OwnedFd,
}

impl Queue {
    pub fn new() -> std::io::Result<Arc<Queue>> {
        // SAFETY: eventfd ohne Vorbedingungen; Deskriptor wird in OwnedFd übernommen.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Arc::new(Queue {
            items: Mutex::new(Vec::new()),
            // SAFETY: fd ist gültig und gehört nur uns.
            efd: unsafe { OwnedFd::from_raw_fd(fd) },
        }))
    }

    pub fn fd(&self) -> RawFd {
        self.efd.as_raw_fd()
    }

    pub fn push(&self, m: Msg) {
        self.items.lock().unwrap_or_else(|e| e.into_inner()).push(m);
        let one: u64 = 1;
        // SAFETY: schreibt 8 Bytes aus einer gültigen Variable.
        unsafe { libc::write(self.fd(), (&one as *const u64).cast(), 8) };
    }

    pub fn take(&self) -> Vec<Msg> {
        let mut v: u64 = 0;
        // SAFETY: liest 8 Bytes in eine gültige Variable (setzt den Zähler zurück).
        unsafe { libc::read(self.fd(), (&mut v as *mut u64).cast(), 8) };
        std::mem::take(&mut *self.items.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

pub struct DdcWorker {
    slot: Arc<Slot>,
}

impl DdcWorker {
    pub fn spawn(
        id: String,
        bus: Bus,
        brightness_max: u32,
        contrast_max: Option<u32>,
        q: Arc<Queue>,
    ) -> DdcWorker {
        let slot = Arc::new(Slot::default());
        let s = slot.clone();
        let _ = std::thread::Builder::new()
            .name("ddc".into())
            .stack_size(128 * 1024)
            .spawn(move || run(id, bus, brightness_max, contrast_max, &q, &s));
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

fn run(id: String, mut bus: Bus, mut bmax: u32, mut cmax: Option<u32>, q: &Queue, slot: &Slot) {
    loop {
        let job = slot.wait();
        if job.quit {
            break;
        }
        if let Some(b) = job.brightness {
            bus.set_vcp(VCP_BRIGHTNESS, percent_to_raw(b, bmax));
        }
        if let (Some(c), Some(max)) = (job.contrast, cmax) {
            bus.set_vcp(VCP_CONTRAST, percent_to_raw(c, max));
        }
        if job.read {
            let brightness = bus.get_vcp(VCP_BRIGHTNESS).map(|(cur, max)| {
                bmax = max;
                raw_to_percent(cur, max)
            });
            let contrast = cmax.and_then(|_| {
                bus.get_vcp(VCP_CONTRAST).map(|(cur, max)| {
                    cmax = Some(max);
                    raw_to_percent(cur, max)
                })
            });
            q.push(Msg::Read {
                id: id.clone(),
                brightness,
                contrast,
            });
        }
    }
}
