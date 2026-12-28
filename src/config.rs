//! Einstellungen als JSON: Windows `%APPDATA%\Displaxy\config.json`,
//! Linux `$XDG_CONFIG_HOME/displaxy/config.json` (Standard `~/.config/displaxy/config.json`).

use crate::logic::{Range, MAX};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MonitorSettings {
    /// Eigener Name (leer/None = vom System gemeldeter Name).
    pub name: Option<String>,
    pub range_min: u32,
    pub range_max: u32,
    /// Teil der Koppel-Gruppe.
    pub linked: bool,
    /// Zuletzt eingestellter Wert der Software-Abdunklung (nur Windows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_brightness: Option<u32>,
    /// Zuletzt per USB eingestellter Wert (nicht auslesbar, nur Windows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_brightness: Option<u32>,
    /// „Extra dunkel“: untere Reglerhälfte zusätzlich per Software abdunkeln (nur Windows).
    /// `None` = Standard (nur bei USB-gesteuerten Displays an).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_dark: Option<bool>,
    /// Hat schon einmal auf DDC/CI geantwortet → nie per Software abdunkeln (nur Windows).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ddc_seen: bool,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        MonitorSettings {
            name: None,
            range_min: 0,
            range_max: MAX,
            linked: false,
            soft_brightness: None,
            usb_brightness: None,
            extra_dark: None,
            ddc_seen: false,
        }
    }
}

impl MonitorSettings {
    pub fn range(&self) -> Range {
        Range::new(self.range_min, self.range_max)
    }

    pub fn set_range(&mut self, r: Range) {
        self.range_min = r.min;
        self.range_max = r.max;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Kontrastregler im Flyout anzeigen.
    pub show_contrast: bool,
    /// Zuletzt bekannter Gruppenwert der Koppel-Gruppe (0..=100).
    pub group_value: f64,
    /// Einstellungen je Monitor, Schlüssel = Geräte-Pfad des Monitors.
    pub monitors: BTreeMap<String, MonitorSettings>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            show_contrast: false,
            group_value: 50.0,
            monitors: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Standardpfad der Konfigurationsdatei.
    #[cfg(windows)]
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(base).join("Displaxy").join("config.json"))
    }

    /// Standardpfad der Konfigurationsdatei.
    #[cfg(not(windows))]
    pub fn default_path() -> Option<PathBuf> {
        Some(
            crate::config::xdg_config_home()?
                .join("displaxy")
                .join("config.json"),
        )
    }

    /// Lädt die Konfiguration; bei fehlender oder kaputter Datei die Standardwerte.
    pub fn load(path: &Path) -> Config {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Config>(&bytes).ok())
            .map(Config::sanitized)
            .unwrap_or_default()
    }

    /// Speichert atomar (erst temporäre Datei, dann umbenennen).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    /// Einstellungen eines Monitors (Standardwerte, falls unbekannt).
    pub fn monitor(&self, id: &str) -> MonitorSettings {
        self.monitors.get(id).cloned().unwrap_or_default()
    }

    /// Veränderbarer Zugriff, legt Einträge bei Bedarf an.
    pub fn monitor_mut(&mut self, id: &str) -> &mut MonitorSettings {
        self.monitors.entry(id.to_owned()).or_default()
    }

    fn sanitized(mut self) -> Config {
        if !self.group_value.is_finite() {
            self.group_value = 50.0;
        }
        self.group_value = self.group_value.clamp(0.0, MAX as f64);
        for m in self.monitors.values_mut() {
            let r = m.range();
            m.set_range(r);
            m.soft_brightness = m.soft_brightness.map(|b| b.min(MAX));
            m.usb_brightness = m.usb_brightness.map(|b| b.min(MAX));
            if m.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                m.name = None;
            }
        }
        self
    }
}

/// `$XDG_CONFIG_HOME` bzw. `~/.config`.
#[cfg(not(windows))]
pub fn xdg_config_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(p) if !p.is_empty() && Path::new(&p).is_absolute() => Some(PathBuf::from(p)),
        _ => Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_sanitize() {
        let dir = std::env::temp_dir().join(format!("displaxy-test-{}", std::process::id()));
        let path = dir.join("config.json");

        let mut c = Config {
            show_contrast: true,
            group_value: 33.0,
            ..Config::default()
        };
        {
            let m = c.monitor_mut(r"\\?\DISPLAY#ABC#1");
            m.name = Some("Links".into());
            m.linked = true;
            m.soft_brightness = Some(40);
            m.ddc_seen = true;
            m.extra_dark = Some(true);
            m.set_range(Range::new(10, 70));
        }
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path), c);

        // Ungültige Werte werden repariert, fehlende Felder ergänzt.
        std::fs::write(
            &path,
            r#"{"group_value": 500, "monitors": {"x": {"range_min": 90, "range_max": 10, "name": "  "}}}"#,
        )
        .unwrap();
        let c = Config::load(&path);
        assert_eq!(c.group_value, 100.0);
        assert!(!c.show_contrast);
        let m = c.monitor("x");
        assert_eq!(m.range(), Range::new(10, 90));
        assert_eq!(m.name, None);
        assert!(!m.linked && !m.ddc_seen);
        assert_eq!(m.soft_brightness, None);

        // Kaputte Datei → Standardwerte.
        std::fs::write(&path, b"{kaputt").unwrap();
        assert_eq!(Config::load(&path), Config::default());

        std::fs::remove_dir_all(&dir).ok();
    }
}
