//! Hintergrundbeleuchtung des eingebauten Displays (`/sys/class/backlight`).
//!
//! GNOME und KDE stellen das Panel über diese Geräte ein (direkt oder über logind). Jede
//! Änderung löst im Kernel ein uevent und ein `sysfs_notify` auf `actual_brightness` aus –
//! darauf wartet der Dienst, ohne abzufragen.

use std::path::{Path, PathBuf};

/// Art des Gerätes; die Reihenfolge entspricht dem Vorrang von GNOME/logind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Firmware,
    Platform,
    Raw,
}

#[derive(Clone, Debug)]
pub struct Backlight {
    /// Gerätename, z. B. `intel_backlight` (für logind `SetBrightness`).
    pub name: String,
    pub dir: PathBuf,
    pub kind: Kind,
    pub max: u32,
}

fn read_u32(p: &Path) -> Option<u32> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// Alle nutzbaren Backlight-Geräte, bevorzugtes zuerst.
pub fn find(sys: &Path) -> Vec<Backlight> {
    let Ok(rd) = std::fs::read_dir(sys.join("class/backlight")) else {
        return Vec::new();
    };
    let mut v: Vec<Backlight> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // Externe Monitore über das ddcci-Kernelmodul steuert Displaxy selbst.
            if name.starts_with("ddcci") {
                return None;
            }
            let dir = e.path();
            let kind = match std::fs::read_to_string(dir.join("type")).ok()?.trim() {
                "firmware" => Kind::Firmware,
                "platform" => Kind::Platform,
                "raw" => Kind::Raw,
                _ => return None,
            };
            let max = read_u32(&dir.join("max_brightness")).filter(|&m| m > 0)?;
            Some(Backlight {
                name,
                dir,
                kind,
                max,
            })
        })
        .collect();
    v.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    v
}

impl Backlight {
    /// Eingestellter Rohwert (`brightness` = Sollwert des Desktops).
    pub fn raw(&self) -> Option<u32> {
        read_u32(&self.dir.join("brightness")).map(|v| v.min(self.max))
    }

    /// Eingestellter Wert in Prozent.
    pub fn percent(&self) -> Option<u32> {
        self.raw()
            .map(|r| crate::logic::raw_to_percent(r, self.max))
    }

    /// Datei, auf die `poll(POLLPRI)` bei Änderungen reagiert.
    pub fn notify_file(&self) -> PathBuf {
        self.dir.join("actual_brightness")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn fake(sys: &Path, name: &str, kind: &str, max: u32, value: u32) {
        let d = sys.join("class/backlight").join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("type"), format!("{kind}\n")).unwrap();
        std::fs::write(d.join("max_brightness"), format!("{max}\n")).unwrap();
        std::fs::write(d.join("brightness"), format!("{value}\n")).unwrap();
        std::fs::write(d.join("actual_brightness"), format!("{value}\n")).unwrap();
    }

    #[test]
    fn prefers_firmware_and_reads_percent() {
        let sys = crate::linux::tests::tmpdir("bl");
        fake(&sys, "intel_backlight", "raw", 96000, 48000);
        fake(&sys, "acpi_video0", "firmware", 15, 3);
        fake(&sys, "ddcci5", "raw", 100, 10);
        let v = find(&sys);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "acpi_video0");
        assert_eq!(v[1].name, "intel_backlight");
        assert_eq!(v[1].percent(), Some(50));
        assert_eq!(v[0].percent(), Some(20));
        std::fs::remove_dir_all(&sys).ok();
    }
}
