//! Verbindung zwischen Dienst und Einstellungsfenster: Unix-Socket mit JSON-Zeilen.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

/// Kennung des eingebauten Displays in Konfiguration und Protokoll.
pub const PANEL_ID: &str = "internal";

/// Auftrag vom Einstellungsfenster an den Dienst.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Zustand jetzt und nach jeder Änderung senden.
    Subscribe,
    SetBrightness {
        id: String,
        value: u32,
    },
    SetContrast {
        id: String,
        value: u32,
    },
    SetLinked {
        id: String,
        linked: bool,
    },
    SetRange {
        id: String,
        min: u32,
        max: u32,
    },
    /// `None` = ursprünglichen Namen verwenden.
    Rename {
        id: String,
        name: Option<String>,
    },
    SetShowContrast {
        show: bool,
    },
    Rescan,
    Quit,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MonitorState {
    pub id: String,
    /// Angezeigter Name (eigener oder ursprünglicher).
    pub name: String,
    pub default_name: String,
    pub custom_name: bool,
    pub internal: bool,
    /// Anschluss, z. B. `DP-2`.
    pub port: String,
    pub linked: bool,
    pub min: u32,
    pub max: u32,
    pub brightness: Option<u32>,
    pub contrast: Option<u32>,
    /// Nur Panel: Backlight-Gerät und Maximum (für logind `SetBrightness`).
    pub backlight: Option<String>,
    pub backlight_max: Option<u32>,
}

/// Angeschlossener, aber nicht steuerbarer Monitor.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ProblemState {
    pub port: String,
    pub name: String,
    /// Grund und Abhilfe in Klartext.
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct State {
    pub demo: bool,
    /// Monitore werden gerade (neu) erkannt.
    pub scanning: bool,
    pub show_contrast: bool,
    pub monitors: Vec<MonitorState>,
    /// Fehlt bei Diensten vor 0.1.4.
    #[serde(default)]
    pub problems: Vec<ProblemState>,
}

/// Pfad des Sockets: `$XDG_RUNTIME_DIR/displaxy.sock`.
pub fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("displaxy.sock"),
        // SAFETY: getuid hat keine Vorbedingungen.
        _ => PathBuf::from(format!("/tmp/displaxy-{}.sock", unsafe { libc::getuid() })),
    }
}

/// Schreibt eine Nachricht als eine JSON-Zeile.
pub fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    line.push(b'\n');
    w.write_all(&line)
}

/// Zerlegt einen Bytestrom in Zeilen.
#[derive(Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
}

impl LineBuffer {
    /// Höchstlänge einer Zeile; längere Eingaben werden verworfen.
    const LIMIT: usize = 1 << 20;

    pub fn feed(&mut self, data: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(data);
        let mut lines = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            if let Ok(s) = std::str::from_utf8(&line[..line.len() - 1]) {
                if !s.trim().is_empty() {
                    lines.push(s.to_owned());
                }
            }
        }
        if self.buf.len() > Self::LIMIT {
            self.buf.clear();
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let r = Request::SetRange {
            id: "ASM-156F-1".into(),
            min: 10,
            max: 60,
        };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(
            s,
            r#"{"cmd":"set_range","id":"ASM-156F-1","min":10,"max":60}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), r);
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"subscribe"}"#).unwrap(),
            Request::Subscribe
        );
    }

    #[test]
    fn state_from_older_daemon_is_readable() {
        let old = r#"{"demo":false,"scanning":false,"show_contrast":true,"monitors":[]}"#;
        let s: State = serde_json::from_str(old).unwrap();
        assert!(s.show_contrast && s.problems.is_empty());
    }

    #[test]
    fn splits_lines() {
        let mut b = LineBuffer::default();
        assert!(b.feed(b"{\"a\"").is_empty());
        assert_eq!(b.feed(b":1}\n\n{}\n{"), vec!["{\"a\":1}", "{}"]);
        assert_eq!(b.feed(b"}\n"), vec!["{}"]);
    }
}
