//! Linux-Version: Dienst `displaxyd` und Einstellungsfenster `displaxy-settings`.

pub mod backlight;
pub mod daemon;
pub mod ddc;
pub mod desktop;
pub mod diag;
pub mod drm;
pub mod edid;
#[cfg(feature = "gui")]
pub mod gui;
pub mod ipc;
pub mod monitors;
pub mod uevent;
pub mod worker;

use std::path::PathBuf;

/// Wurzel des sysfs.
pub fn sys_root() -> PathBuf {
    PathBuf::from("/sys")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    /// Leeres, eindeutiges Testverzeichnis.
    pub fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("displaxy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
