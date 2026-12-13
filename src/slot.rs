//! Auftragsplatz für Hardware-Threads.
//!
//! Aufträge werden nicht eingereiht, sondern überschrieben („letzter Wert gewinnt“): Beim
//! schnellen Ziehen eines Reglers wird so nur der jeweils neueste Wert an den Monitor geschickt,
//! statt die langsame DDC/CI-Leitung zu stauen.

use std::sync::{Condvar, Mutex};

/// Offene Aufträge eines Workers.
#[derive(Default)]
pub struct Pending {
    pub brightness: Option<u32>,
    pub contrast: Option<u32>,
    pub read: bool,
    pub quit: bool,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.brightness.is_none() && self.contrast.is_none() && !self.read && !self.quit
    }
}

/// Gemeinsamer Auftragsplatz zwischen Steuer-Thread und Worker.
#[derive(Default)]
pub struct Slot {
    state: Mutex<Pending>,
    cv: Condvar,
}

impl Slot {
    pub fn update(&self, f: impl FnOnce(&mut Pending)) {
        let mut p = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut p);
        self.cv.notify_one();
    }

    /// Wartet blockierend (ohne CPU-Last) auf Aufträge und übernimmt sie.
    pub fn wait(&self) -> Pending {
        let mut p = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while p.is_empty() {
            p = self.cv.wait(p).unwrap_or_else(|e| e.into_inner());
        }
        let quit = p.quit;
        let taken = std::mem::take(&mut *p);
        p.quit = quit;
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_value_wins() {
        let s = Slot::default();
        s.update(|p| p.brightness = Some(10));
        s.update(|p| p.brightness = Some(42));
        s.update(|p| p.read = true);
        let p = s.wait();
        assert_eq!(p.brightness, Some(42));
        assert!(p.read && !p.quit);
        s.update(|p| p.quit = true);
        assert!(s.wait().quit);
        // quit bleibt bestehen.
        assert!(s.wait().quit);
    }
}
