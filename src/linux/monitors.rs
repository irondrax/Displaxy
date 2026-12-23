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

/// Ergebnis einer Erkennung.
#[derive(Default)]
pub struct Scan {
    /// Backlight-Geräte des Panels (bevorzugtes zuerst); leer = kein Panel.
    pub backlights: Vec<Backlight>,
    pub exts: Vec<FoundExt>,
    /// Hinweise für `--diagnose` (warum ein Monitor fehlt).
    pub notes: Vec<String>,
}

impl Scan {
    /// Ein angeschlossener externer Monitor ist (noch) nicht steuerbar, z. B. kurz nach dem
    /// Aufwachen – eine spätere Suche kann ihn finden.
    pub fn silent(&self) -> bool {
        !self.notes.is_empty()
    }
}

/// Offener Bus mit gelesener Helligkeit und (falls vorhanden) Kontrast.
type Probe = (Bus, (u32, u32), Option<(u32, u32)>);

/// Öffnet einen Bus und liest Helligkeit (Pflicht) und Kontrast.
fn probe(bus_no: u32) -> Result<Probe, String> {
    let path = ddc::dev_path(bus_no);
    let mut bus = Bus::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let b = bus
        .get_vcp(VCP_BRIGHTNESS)
        .ok_or_else(|| format!("{}: keine DDC/CI-Antwort auf Helligkeit", path.display()))?;
    let c = bus.get_vcp(VCP_CONTRAST);
    Ok((bus, b, c))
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
            Err(e) => s.notes.push(format!("{}: {e}", c.port)),
        }
    }

    // Treiber ohne Bus-Verknüpfung (z. B. NVIDIA): Busse der Grafikkarte per EDID zuordnen.
    if !unmatched.is_empty() || conns.is_empty() {
        for bus_no in drm::display_buses(sys) {
            if used_buses.contains(&bus_no) {
                continue;
            }
            let Ok(mut bus) = Bus::open(&ddc::dev_path(bus_no)) else {
                continue;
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
                Err(e) => s.notes.push(format!("{port}: {e}")),
            }
        }
    }
    for c in &unmatched {
        if !s.exts.iter().any(|e| e.port == c.port) {
            s.notes
                .push(format!("{}: kein I²C-Bus für DDC/CI gefunden", c.port));
        }
    }
    s.exts.sort_by(|a, b| a.port.cmp(&b.port));
    s
}
