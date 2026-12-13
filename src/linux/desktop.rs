//! Anbindung an den Desktop: Autostart (XDG) und KDE-PowerDevil.

use std::path::{Path, PathBuf};

/// Name der Autostart-Datei des Dienstes.
pub const AUTOSTART_FILE: &str = "displaxyd.desktop";
/// Drop-in, das PowerDevil (KDE) die eigene DDC/CI-Steuerung externer Monitore abgewöhnt.
const KDE_DROPIN: &str = "systemd/user/plasma-powerdevil.service.d/displaxy.conf";

/// System-Autostart-Ordner aus `$XDG_CONFIG_DIRS` (Standard `/etc/xdg`).
fn system_autostart_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_default();
    let mut v: Vec<PathBuf> = dirs
        .split(':')
        .filter(|d| Path::new(d).is_absolute())
        .map(|d| Path::new(d).join("autostart"))
        .collect();
    if v.is_empty() {
        v.push(PathBuf::from("/etc/xdg/autostart"));
    }
    v
}

fn system_entry_exists() -> bool {
    system_autostart_dirs()
        .iter()
        .any(|d| d.join(AUTOSTART_FILE).exists())
}

fn user_entry(cfg_home: &Path) -> PathBuf {
    cfg_home.join("autostart").join(AUTOSTART_FILE)
}

fn entry_disabled(text: &str) -> bool {
    text.lines().map(str::trim).any(|l| {
        l.eq_ignore_ascii_case("Hidden=true")
            || l.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

/// Startet der Dienst beim Anmelden?
pub fn autostart_enabled(cfg_home: &Path) -> bool {
    autostart_enabled_with(cfg_home, system_entry_exists())
}

fn autostart_enabled_with(cfg_home: &Path, system: bool) -> bool {
    match std::fs::read_to_string(user_entry(cfg_home)) {
        Ok(text) => !entry_disabled(&text),
        Err(_) => system,
    }
}

fn entry(exec: &Path, hidden: bool) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Displaxy (Hintergrunddienst)\n\
         Comment=Externe Monitore folgen dem Helligkeitsregler des Systems\n\
         Exec=\"{}\"\nIcon=io.github.irondrax.Displaxy\nNoDisplay=true\n\
         X-GNOME-Autostart-enabled={}\nHidden={}\n",
        exec.display(),
        !hidden,
        hidden
    )
}

/// Schaltet den Autostart. Ist ein System-Eintrag vorhanden (Paket), wird er per
/// Benutzer-Eintrag mit `Hidden=true` abgeschaltet bzw. dieser wieder entfernt.
pub fn set_autostart(cfg_home: &Path, on: bool, exec: &Path) -> std::io::Result<()> {
    set_autostart_with(cfg_home, on, exec, system_entry_exists())
}

fn set_autostart_with(cfg_home: &Path, on: bool, exec: &Path, system: bool) -> std::io::Result<()> {
    let path = user_entry(cfg_home);
    if on && system {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => return Ok(()),
        }
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, entry(exec, !on))
}

/// Läuft eine KDE-Plasma-Sitzung?
pub fn is_kde() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("KDE")))
}

/// Hat Displaxy die DDC/CI-Steuerung von PowerDevil abgeschaltet?
pub fn kde_ddc_disabled(cfg_home: &Path) -> bool {
    cfg_home.join(KDE_DROPIN).exists()
}

/// Schaltet die DDC/CI-Steuerung von PowerDevil ab (`POWERDEVIL_NO_DDCUTIL=1`) oder wieder
/// an und startet PowerDevil neu, damit es sofort wirkt.
pub fn set_kde_ddc_disabled(cfg_home: &Path, disabled: bool) -> std::io::Result<()> {
    let path = cfg_home.join(KDE_DROPIN);
    if disabled {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(
            &path,
            "# Angelegt von Displaxy: externe Monitore steuert Displaxy.\n\
             [Service]\nEnvironment=POWERDEVIL_NO_DDCUTIL=1\n",
        )?;
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if let Some(d) = path.parent() {
            let _ = std::fs::remove_dir(d); // nur wenn leer
        }
    }
    let run = |args: &[&str]| {
        std::process::Command::new("systemctl")
            .arg("--user")
            .args(args)
            .status()
    };
    let _ = run(&["daemon-reload"]);
    let _ = run(&["try-restart", "plasma-powerdevil.service"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_toggles() {
        let home = crate::linux::tests::tmpdir("auto");
        let exe = Path::new("/usr/bin/displaxyd");

        // Mit System-Eintrag (Paket): standardmäßig an, aus = Hidden-Override.
        assert!(autostart_enabled_with(&home, true));
        set_autostart_with(&home, false, exe, true).unwrap();
        assert!(!autostart_enabled_with(&home, true));
        set_autostart_with(&home, true, exe, true).unwrap();
        assert!(!user_entry(&home).exists());
        assert!(autostart_enabled_with(&home, true));

        // Ohne System-Eintrag: eigener Eintrag.
        assert!(!autostart_enabled_with(&home, false));
        set_autostart_with(&home, true, exe, false).unwrap();
        assert!(autostart_enabled_with(&home, false));
        let text = std::fs::read_to_string(user_entry(&home)).unwrap();
        assert!(text.contains("Exec=\"/usr/bin/displaxyd\""));
        set_autostart_with(&home, false, exe, false).unwrap();
        assert!(!autostart_enabled_with(&home, false));

        std::fs::remove_dir_all(&home).ok();
    }
}
