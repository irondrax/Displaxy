//! Erkennt das eingebaute Display (Backlight) und externe Monitore mit DDC/CI.

use super::backlight::{self, Backlight};
use super::ddc::{self, Bus, VCP_BRIGHTNESS, VCP_CONTRAST};
use super::drm::{self, Connector};
use super::edid::Edid;
use std::path::Path;

pub const PANEL_NAME: &str = "Eingebautes Display";

/// Ein externer Monitor, der auf DDC/CI antwortet.
pub struct FoundExt {
    pub id: String,
    pub name: String,
    pub port: String,
    pub bus_no: u32,
    pub bus: Bus,
    /// `(aktuell, maximum)` als Rohwerte.
    pub brightness: (u32, u32),
    pub contrast: Option<(u32, u32)>,
}

/// Warum ein angeschlossener Monitor nicht steuerbar ist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// `/dev/i2c-N` fehlt: Kernelmodul `i2c-dev` nicht geladen.
    NoDevice,
    /// Keine Rechte auf `/dev/i2c-N`.
    NoAccess,
    /// Kein I²C-Bus für den Anschluss gefunden.
    NoBus,
    /// Bus offen, aber der Monitor antwortet nicht auf DDC/CI.
    NoReply,
    /// Anderer Fehler beim Öffnen.
    Other,
}

impl Reason {
    fn from_open(e: &std::io::Error) -> Reason {
        match e.kind() {
            std::io::ErrorKind::NotFound => Reason::NoDevice,
            std::io::ErrorKind::PermissionDenied => Reason::NoAccess,
            _ => Reason::Other,
        }
    }

    /// Erklärung und Abhilfe für das Einstellungsfenster.
    pub fn help(self) -> &'static str {
        match self {
            Reason::NoDevice => {
                "Das Kernelmodul i2c-dev ist nicht geladen. Abhilfe: Rechner neu starten \
                 oder „sudo modprobe i2c-dev“ ausführen."
            }
            Reason::NoAccess => {
                "Kein Zugriff auf die I²C-Schnittstelle. Abhilfe: ab- und wieder anmelden \
                 oder den Rechner neu starten."
            }
            Reason::NoBus => "Für diesen Anschluss wurde kein I²C-Bus gefunden.",
            Reason::NoReply => {
                "Der Monitor antwortet nicht auf DDC/CI. Bitte DDC/CI im Menü des Monitors \
                 einschalten; manche Docks und Adapter leiten es nicht weiter."
            }
            Reason::Other => "Die I²C-Schnittstelle konnte nicht geöffnet werden.",
        }
    }
}

/// Ein angeschlossener, aber nicht steuerbarer Monitor.
#[derive(Clone, Debug)]
pub struct Problem {
    pub port: String,
    pub name: String,
    pub reason: Reason,
    /// Technische Einzelheit für `--diagnose`.
    pub detail: String,
}

type Failure = (Reason, String);

fn open_bus(bus_no: u32) -> Result<Bus, Failure> {
    let path = ddc::dev_path(bus_no);
    Bus::open(&path).map_err(|e| (Reason::from_open(&e), format!("{}: {e}", path.display())))
}

/// Ergebnis einer Erkennung.
#[derive(Default)]
pub struct Scan {
    /// Backlight-Geräte des Panels (bevorzugtes zuerst); leer = kein Panel.
    pub backlights: Vec<Backlight>,
    pub exts: Vec<FoundExt>,
    /// Angeschlossene Monitore, die (noch) nicht steuerbar sind.
    pub problems: Vec<Problem>,
}

impl Scan {
    /// Ein angeschlossener externer Monitor ist (noch) nicht steuerbar, z. B. kurz nach dem
    /// Aufwachen – eine spätere Suche kann ihn finden.
    pub fn silent(&self) -> bool {
        !self.problems.is_empty()
    }
}

/// Offener Bus mit gelesener Helligkeit und (falls vorhanden) Kontrast.
type Probe = (Bus, (u32, u32), Option<(u32, u32)>);

/// Öffnet einen Bus und liest Helligkeit (Pflicht) und Kontrast.
fn probe(bus_no: u32) -> Result<Probe, Failure> {
    let mut bus = open_bus(bus_no)?;
    let b = bus.get_vcp(VCP_BRIGHTNESS).ok_or_else(|| {
        let path = ddc::dev_path(bus_no);
        let detail = format!("{}: keine DDC/CI-Antwort auf Helligkeit", path.display());
        (Reason::NoReply, detail)
    })?;
    let c = bus.get_vcp(VCP_CONTRAST);
    Ok((bus, b, c))
}

fn conn_name(c: &Connector) -> String {
    c.edid
        .as_ref()
        .map_or_else(|| c.port.clone(), |e| e.display_name())
}

fn unique_id(base: String, port: &str, exts: &[FoundExt]) -> String {
    if exts.iter().any(|e| e.id == base) {
        format!("{base}@{port}")
    } else {
        base
    }
}

/// Erkennt alle steuerbaren Bildschirme. Dauert je externem Monitor etwa 0,1–0,3 s.
pub fn scan(sys: &Path) -> Scan {
    let mut s = Scan {
        backlights: backlight::find(sys),
        ..Scan::default()
    };
    let conns = drm::connectors(sys);
    let mut used_buses = Vec::new();
    let mut unmatched: Vec<&Connector> = Vec::new();

    for c in conns.iter().filter(|c| !c.internal) {
        let Some(bus_no) = c.bus else {
            unmatched.push(c);
            continue;
        };
        used_buses.push(bus_no);
        match probe(bus_no) {
            Ok((bus, b, ct)) => {
                let (id, name) = match &c.edid {
                    Some(e) => (e.id(), e.display_name()),
                    None => (format!("port-{}", c.port), c.port.clone()),
                };
                let id = unique_id(id, &c.port, &s.exts);
                s.exts.push(FoundExt {
                    id,
                    name,
                    port: c.port.clone(),
                    bus_no,
                    bus,
                    brightness: b,
                    contrast: ct,
                });
            }
            Err((reason, detail)) => s.problems.push(Problem {
                port: c.port.clone(),
                name: conn_name(c),
                reason,
                detail,
            }),
        }
    }

    let mut open_failure: Option<Failure> = None;
    // Treiber ohne Bus-Verknüpfung (z. B. NVIDIA): Busse der Grafikkarte per EDID zuordnen.
    if !unmatched.is_empty() || conns.is_empty() {
        for bus_no in drm::display_buses(sys) {
            if used_buses.contains(&bus_no) {
                continue;
            }
            let mut bus = match open_bus(bus_no) {
                Ok(b) => b,
                Err(e) => {
                    open_failure.get_or_insert(e);
                    continue;
                }
            };
            let Some(raw) = bus.read_edid() else { continue };
            let Some(edid) = Edid::parse(&raw) else {
                continue;
            };
            let conn = unmatched
                .iter()
                .find(|c| c.edid_raw.get(..128) == Some(&raw[..]))
                .copied();
            if conns
                .iter()
                .any(|c| c.internal && c.edid_raw.get(..128) == Some(&raw[..]))
            {
                continue; // Panel
            }
            let port = conn.map_or_else(|| format!("i2c-{bus_no}"), |c| c.port.clone());
            match probe(bus_no) {
                Ok((bus, b, ct)) => {
                    let id = unique_id(edid.id(), &port, &s.exts);
                    s.exts.push(FoundExt {
                        id,
                        name: edid.display_name(),
                        port,
                        bus_no,
                        bus,
                        brightness: b,
                        contrast: ct,
                    });
                }
                Err((reason, detail)) => s.problems.push(Problem {
                    port,
                    name: edid.display_name(),
                    reason,
                    detail,
                }),
            }
        }
    }
    for c in &unmatched {
        if s.exts.iter().any(|e| e.port == c.port) || s.problems.iter().any(|p| p.port == c.port) {
            continue;
        }
        // Ließ sich ein Bus gar nicht öffnen, ist das der eigentliche Grund.
        let (reason, detail) = open_failure
            .clone()
            .unwrap_or_else(|| (Reason::NoBus, "kein I²C-Bus für DDC/CI gefunden".into()));
        s.problems.push(Problem {
            port: c.port.clone(),
            name: conn_name(c),
            reason,
            detail,
        });
    }
    s.exts.sort_by(|a, b| a.port.cmp(&b.port));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::edid::tests::sample;
    use std::os::unix::fs::symlink;

    #[test]
    fn open_errors_map_to_reasons() {
        let r = |n| Reason::from_open(&std::io::Error::from_raw_os_error(n));
        assert_eq!(r(libc::ENOENT), Reason::NoDevice);
        assert_eq!(r(libc::EACCES), Reason::NoAccess);
        assert_eq!(r(libc::EPERM), Reason::NoAccess);
        assert_eq!(r(libc::EIO), Reason::Other);
    }

    /// Ein verbundener Monitor an DP-2; der Bus 9999 existiert nicht als Gerät.
    fn fake_sys(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let sys = crate::linux::tests::tmpdir(name);
        let pci = sys.join("devices/pci0/0000:00:02.0");
        let dp = pci.join("card1-DP-2");
        std::fs::create_dir_all(&dp).unwrap();
        std::fs::create_dir_all(pci.join("i2c-9999")).unwrap();
        std::fs::write(pci.join("class"), "0x030000\n").unwrap();
        std::fs::write(dp.join("status"), "connected\n").unwrap();
        std::fs::write(dp.join("edid"), sample("ASM", 1, 1, Some("ASM-156FC"))).unwrap();
        std::fs::create_dir_all(sys.join("class/drm")).unwrap();
        std::fs::create_dir_all(sys.join("bus/i2c/devices")).unwrap();
        symlink(&dp, sys.join("class/drm/card1-DP-2")).unwrap();
        (sys, pci)
    }

    #[test]
    fn missing_device_and_missing_bus_are_reported() {
        // Bus dem Anschluss zugeordnet, Gerät fehlt.
        let (sys, pci) = fake_sys("mon1");
        symlink(pci.join("i2c-9999"), pci.join("card1-DP-2/ddc")).unwrap();
        let s = scan(&sys);
        assert!(s.exts.is_empty() && s.silent());
        assert_eq!(s.problems.len(), 1);
        assert_eq!(s.problems[0].reason, Reason::NoDevice);
        assert_eq!(s.problems[0].name, "ASM-156FC");
        std::fs::remove_dir_all(&sys).ok();

        // Kein Bus zugeordnet und keiner vorhanden.
        let (sys, pci) = fake_sys("mon2");
        assert_eq!(scan(&sys).problems[0].reason, Reason::NoBus);
        // Rückfallsuche: Bus vorhanden, aber nicht zu öffnen → echter Grund statt „kein Bus“.
        symlink(pci.join("i2c-9999"), sys.join("bus/i2c/devices/i2c-9999")).unwrap();
        let s = scan(&sys);
        assert_eq!(s.problems.len(), 1);
        assert_eq!(s.problems[0].reason, Reason::NoDevice);
        std::fs::remove_dir_all(&sys).ok();
    }
}
