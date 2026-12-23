//! `displaxyd --diagnose`: Bericht über Backlight, Anschlüsse, I²C und DDC/CI.

use super::{backlight, desktop, drm, ipc, monitors};
use std::fmt::Write;
use std::path::Path;

/// Vorhandene Geräte `/dev/i2c-N`.
fn i2c_nodes() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("i2c-"))
        .collect();
    v.sort();
    v
}

/// Besitzer und Rechte, z. B. `uid 0, gid 0, 0660`.
fn owner(p: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).map_or("fehlt".into(), |m| {
        format!(
            "uid {}, gid {}, {:04o}",
            m.uid(),
            m.gid(),
            m.mode() & 0o7777
        )
    })
}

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
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let os = os.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="));
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let _ = writeln!(
        r,
        "System: {}, Kernel {}",
        os.unwrap_or("-").trim_matches('"'),
        kernel.trim()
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

    let i2c_dev = Path::new("/sys/module/i2c_dev").exists() || !i2c_nodes().is_empty();
    let _ = writeln!(
        r,
        "\nKernelmodul i2c-dev: {}",
        if i2c_dev {
            "geladen"
        } else {
            "NICHT geladen (sudo modprobe i2c-dev)"
        }
    );
    for f in [
        "/usr/lib/udev/rules.d/60-displaxy-i2c.rules",
        "/usr/lib/modules-load.d/displaxy.conf",
    ] {
        let state = if Path::new(f).exists() {
            "vorhanden"
        } else {
            "FEHLT"
        };
        let _ = writeln!(r, "{f}: {state}");
    }
    let _ = writeln!(r, "Alle I²C-Geräte: {}", i2c_nodes().join(", "));
    let buses = drm::display_buses(sys);
    let _ = writeln!(r, "I²C-Busse der Grafikkarte: {buses:?}");
    for b in &buses {
        let p = super::ddc::dev_path(*b);
        let access = match std::fs::OpenOptions::new().read(true).write(true).open(&p) {
            Ok(_) => "les-/schreibbar".to_owned(),
            Err(e) => format!("kein Zugriff ({e})"),
        };
        let name = std::fs::read_to_string(sys.join(format!("bus/i2c/devices/i2c-{b}/name")));
        let _ = writeln!(
            r,
            "  {} [{}] {}: {access}",
            p.display(),
            name.unwrap_or_default().trim(),
            owner(&p)
        );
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
    for p in &scan.problems {
        let _ = writeln!(r, "  Problem bei {} ({}): {}", p.name, p.port, p.detail);
        let _ = writeln!(r, "    {}", p.reason.help());
    }
    r
}
