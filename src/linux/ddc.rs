//! DDC/CI über `/dev/i2c-N` (Kernelmodul `i2c-dev`), ohne externe Bibliotheken.
//!
//! Protokoll (VESA DDC/CI): Der Monitor lauscht auf I²C-Adresse 0x37 (8-Bit 0x6E/0x6F),
//! der Rechner tritt als 0x51 auf. Prüfsumme = XOR über Zieladresse und alle Bytes;
//! Antworten werden mit der virtuellen Adresse 0x50 geprüft.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const VCP_BRIGHTNESS: u8 = 0x10;
pub const VCP_CONTRAST: u8 = 0x12;

const DDC_ADDR: u16 = 0x37;
const EDID_ADDR: u16 = 0x50;
const I2C_SLAVE: libc::c_ulong = 0x0703;
const I2C_SLAVE_FORCE: libc::c_ulong = 0x0706;

/// Mindestabstand zwischen zwei Befehlen an denselben Monitor.
const GAP: Duration = Duration::from_millis(50);
/// Wartezeit zwischen Anfrage und Antwort.
const REPLY_DELAY: Duration = Duration::from_millis(40);
const RETRIES: usize = 3;

/// Nachricht „Set VCP Feature“ (ohne I²C-Adressbyte).
pub fn encode_set(vcp: u8, value: u16) -> [u8; 7] {
    let [hi, lo] = value.to_be_bytes();
    let mut m = [0x51, 0x84, 0x03, vcp, hi, lo, 0];
    m[6] = checksum(0x6E, &m[..6]);
    m
}

/// Nachricht „Get VCP Feature“ (ohne I²C-Adressbyte).
pub fn encode_get(vcp: u8) -> [u8; 5] {
    let mut m = [0x51, 0x82, 0x01, vcp, 0];
    m[4] = checksum(0x6E, &m[..4]);
    m
}

fn checksum(seed: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(seed, |a, &b| a ^ b)
}

/// Fehler einer DDC/CI-Antwort.
#[derive(Debug, PartialEq, Eq)]
pub enum ReplyError {
    /// Leere Antwort („Null-Nachricht“): Monitor beschäftigt oder Funktion fehlt.
    Null,
    /// Monitor kennt diese Funktion nicht.
    Unsupported,
    /// Prüfsumme, Länge oder Inhalt passen nicht.
    Invalid,
}

/// Wertet die Antwort auf „Get VCP Feature“ aus → `(aktuell, maximum)`.
pub fn decode_reply(vcp: u8, r: &[u8]) -> Result<(u32, u32), ReplyError> {
    if r.len() >= 3 && r[0] == 0x6E && r[1] == 0x80 {
        return Err(ReplyError::Null);
    }
    if r.len() < 11 || r[0] != 0x6E || r[1] != 0x88 || r[2] != 0x02 {
        return Err(ReplyError::Invalid);
    }
    if checksum(0x50, &r[..10]) != r[10] {
        return Err(ReplyError::Invalid);
    }
    if r[3] != 0 {
        return Err(ReplyError::Unsupported);
    }
    if r[4] != vcp {
        return Err(ReplyError::Invalid);
    }
    let max = u16::from_be_bytes([r[6], r[7]]) as u32;
    let cur = u16::from_be_bytes([r[8], r[9]]) as u32;
    if max == 0 {
        return Err(ReplyError::Invalid);
    }
    Ok((cur.min(max), max))
}

/// Pfad des Gerätes `/dev/i2c-N`.
pub fn dev_path(bus: u32) -> PathBuf {
    PathBuf::from(format!("/dev/i2c-{bus}"))
}

/// Offene I²C-Verbindung zu einem Monitor.
pub struct Bus {
    file: File,
    addr: u16,
    last: Option<Instant>,
}

impl Bus {
    pub fn open(path: &Path) -> std::io::Result<Bus> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Bus {
            file,
            addr: 0,
            last: None,
        })
    }

    fn select(&mut self, addr: u16) -> std::io::Result<()> {
        if self.addr == addr {
            return Ok(());
        }
        let fd = self.file.as_raw_fd();
        // SAFETY: ioctl mit gültigem Dateideskriptor und ganzzahligem Argument.
        let mut rc = unsafe { libc::ioctl(fd, I2C_SLAVE, addr as libc::c_ulong) };
        if rc < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EBUSY) {
            // Adresse von einem Kernel-Treiber belegt (z. B. ddcci) – trotzdem ansprechen.
            // SAFETY: wie oben.
            rc = unsafe { libc::ioctl(fd, I2C_SLAVE_FORCE, addr as libc::c_ulong) };
        }
        if rc < 0 {
            return Err(std::io::Error::last_os_error());
        }
        self.addr = addr;
        Ok(())
    }

    fn pause(&mut self) {
        if let Some(t) = self.last {
            let since = t.elapsed();
            if since < GAP {
                sleep(GAP - since);
            }
        }
    }

    fn done(&mut self) {
        self.last = Some(Instant::now());
    }

    /// Liest einen VCP-Wert → `(aktuell, maximum)`.
    pub fn get_vcp(&mut self, vcp: u8) -> Option<(u32, u32)> {
        self.select(DDC_ADDR).ok()?;
        for _ in 0..RETRIES {
            self.pause();
            let ok = self.file.write_all(&encode_get(vcp)).is_ok();
            if ok {
                sleep(REPLY_DELAY);
                let mut buf = [0u8; 11];
                let read = self.file.read(&mut buf);
                self.done();
                match read.map(|n| decode_reply(vcp, &buf[..n])) {
                    Ok(Ok(v)) => return Some(v),
                    Ok(Err(ReplyError::Unsupported)) => return None,
                    _ => {}
                }
            } else {
                self.done();
            }
        }
        None
    }

    /// Setzt einen VCP-Wert (Rohwert).
    pub fn set_vcp(&mut self, vcp: u8, value: u32) -> bool {
        if self.select(DDC_ADDR).is_err() {
            return false;
        }
        let msg = encode_set(vcp, value.min(u16::MAX as u32) as u16);
        for _ in 0..RETRIES {
            self.pause();
            let ok = self.file.write_all(&msg).is_ok();
            self.done();
            if ok {
                return true;
            }
        }
        false
    }

    /// Liest den EDID-Grundblock über Adresse 0x50.
    pub fn read_edid(&mut self) -> Option<Vec<u8>> {
        self.select(EDID_ADDR).ok()?;
        self.file.write_all(&[0]).ok()?;
        let mut buf = vec![0u8; 128];
        self.file.read_exact(&mut buf).ok()?;
        Some(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_set_and_get() {
        // Werte wie in ddcutil-Mitschnitten: Helligkeit 50 setzen.
        assert_eq!(
            encode_set(0x10, 50),
            [0x51, 0x84, 0x03, 0x10, 0x00, 0x32, 0x9A]
        );
        assert_eq!(encode_get(0x10), [0x51, 0x82, 0x01, 0x10, 0xAC]);
    }

    fn reply(vcp: u8, rc: u8, cur: u16, max: u16) -> Vec<u8> {
        let mut r = vec![0x6E, 0x88, 0x02, rc, vcp, 0x00];
        r.extend_from_slice(&max.to_be_bytes());
        r.extend_from_slice(&cur.to_be_bytes());
        let c = checksum(0x50, &r);
        r.push(c);
        r
    }

    #[test]
    fn decodes_reply() {
        assert_eq!(decode_reply(0x10, &reply(0x10, 0, 70, 100)), Ok((70, 100)));
        assert_eq!(
            decode_reply(0x12, &reply(0x12, 0, 300, 255)),
            Ok((255, 255))
        );
        assert_eq!(
            decode_reply(0x10, &reply(0x10, 1, 0, 100)),
            Err(ReplyError::Unsupported)
        );
        assert_eq!(
            decode_reply(0x12, &reply(0x10, 0, 5, 100)),
            Err(ReplyError::Invalid)
        );
        let mut bad = reply(0x10, 0, 70, 100);
        bad[10] ^= 0xFF;
        assert_eq!(decode_reply(0x10, &bad), Err(ReplyError::Invalid));
        assert_eq!(
            decode_reply(0x10, &[0x6E, 0x80, 0xBE]),
            Err(ReplyError::Null)
        );
        assert_eq!(
            decode_reply(0x10, &reply(0x10, 0, 0, 0)),
            Err(ReplyError::Invalid)
        );
    }
}
