//! `displaxyd --diagnose`: Bericht über Backlight, Anschlüsse, I²C und DDC/CI.

use super::{backlight, desktop, drm, ipc, monitors};
use std::fmt::Write;
use std::path::Path;

pub fn report(sys: &Path) -> String {
    let mut r = String::new();
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
    let _ = writeln!(r, "Displaxy {} – Diagnose", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(
        r,
        "Desktop: {} ({})",
        env("XDG_CURRENT_DESKTOP"),
        env("XDG_SESSION_TYPE")
    );
    let running = super::daemon::is_running(&ipc::socket_path());
    let _ = writeln!(r, "Dienst läuft: {}", if running { "ja" } else { "nein" });
    if desktop::is_kde() {
        let cfg = crate::config::xdg_config_home().unwrap_or_default();
        let _ = writeln!(
            r,
            "KDE-eigene DDC-Steuerung: {}",
            if desktop::kde_ddc_disabled(&cfg) {
                "abgeschaltet"
            } else {
                "aktiv"
            }
        );
    }

    let _ = writeln!(r, "\nBacklight (eingebautes Display):");
    let bls = backlight::find(sys);
    if bls.is_empty() {
        let _ = writeln!(r, "  – keines gefunden");
    }
    for b in &bls {
        let _ = writeln!(
            r,
            "  {} ({:?}): {}/{} = {} %",
            b.name,
            b.kind,
            b.raw().map_or("?".into(), |v| v.to_string()),
            b.max,
            b.percent().map_or("?".into(), |v| v.to_string())
        );
    }

    let _ = writeln!(r, "\nAnschlüsse:");
    for c in drm::connectors(sys) {
        let _ = writeln!(
            r,
            "  {}{}: {} [{}], I²C: {}",
            c.port,
            if c.internal { " (intern)" } else { "" },
            c.edid
                .as_ref()
                .map_or("ohne EDID".into(), |e| e.display_name()),
            c.edid.as_ref().map_or("-".into(), |e| e.id()),
            c.bus.map_or("-".into(), |b| format!("/dev/i2c-{b}"))
        );
    }

    let i2c_dev = Path::new("/sys/module/i2c_dev").exists() || Path::new("/dev/i2c-0").exists();
    let _ = writeln!(
        r,
        "\nKernelmodul i2c-dev: {}",
        if i2c_dev {
            "geladen"
        } else {
            "NICHT geladen (sudo modprobe i2c-dev)"
        }
    );
    let buses = drm::display_buses(sys);
    let _ = writeln!(r, "I²C-Busse der Grafikkarte: {buses:?}");
    for b in &buses {
        let p = super::ddc::dev_path(*b);
        let access = match std::fs::OpenOptions::new().read(true).write(true).open(&p) {
            Ok(_) => "les-/schreibbar".to_owned(),
            Err(e) => format!("kein Zugriff ({e})"),
        };
        let _ = writeln!(r, "  {}: {access}", p.display());
    }

    let _ = writeln!(r, "\nDDC/CI-Monitore:");
    if running {
        let _ = writeln!(
            r,
            "  (Hinweis: Dienst läuft parallel – Antworten können gestört sein)"
        );
    }
    let scan = monitors::scan(sys);
    if scan.exts.is_empty() {
        let _ = writeln!(r, "  – keine");
    }
    for e in &scan.exts {
        let _ = writeln!(
            r,
            "  {} an {} (/dev/i2c-{}): Helligkeit {}/{}, Kontrast {}",
            e.name,
            e.port,
            e.bus_no,
            e.brightness.0,
            e.brightness.1,
            e.contrast.map_or("-".into(), |(c, m)| format!("{c}/{m}"))
        );
    }
    for n in &scan.notes {
        let _ = writeln!(r, "  Problem: {n}");
    }
    r
}
