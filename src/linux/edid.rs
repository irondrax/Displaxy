//! Minimaler EDID-Leser: Hersteller, Produkt, Seriennummer und Monitorname.

/// Ausgewertete Kennung eines Monitors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edid {
    /// Drei Buchstaben, z. B. `ASM`.
    pub manufacturer: String,
    pub product: u16,
    pub serial: u32,
    /// Klartext-Seriennummer (Deskriptor 0xFF).
    pub serial_text: Option<String>,
    /// Monitorname (Deskriptor 0xFC).
    pub name: Option<String>,
}

const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];

impl Edid {
    /// Wertet den 128-Byte-Grundblock aus. `None` bei ungültigem Kopf oder Prüfsumme.
    pub fn parse(data: &[u8]) -> Option<Edid> {
        let b = data.get(..128)?;
        if b[..8] != HEADER || b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) != 0 {
            return None;
        }
        let m = u16::from_be_bytes([b[8], b[9]]);
        let letter = |shift: u16| {
            let v = ((m >> shift) & 0x1F) as u8;
            if (1..=26).contains(&v) {
                (b'A' + v - 1) as char
            } else {
                '?'
            }
        };
        let manufacturer = [letter(10), letter(5), letter(0)].iter().collect();
        let product = u16::from_le_bytes([b[10], b[11]]);
        let serial = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);

        let mut name = None;
        let mut serial_text = None;
        for off in [54usize, 72, 90, 108] {
            let d = &b[off..off + 18];
            if d[0] != 0 || d[1] != 0 || d[2] != 0 {
                continue; // Timing-Deskriptor
            }
            let text = descriptor_text(&d[5..18]);
            match d[3] {
                0xFC => name = text,
                0xFF => serial_text = text,
                _ => {}
            }
        }
        Some(Edid {
            manufacturer,
            product,
            serial,
            serial_text,
            name,
        })
    }

    /// Stabile Kennung für die Konfiguration, unabhängig vom Anschluss.
    pub fn id(&self) -> String {
        let serial = match (&self.serial_text, self.serial) {
            (Some(s), _) => s.clone(),
            (None, 0) => String::new(),
            (None, n) => n.to_string(),
        };
        format!("{}-{:04X}-{}", self.manufacturer, self.product, serial)
    }

    /// Anzeigename: Name aus dem EDID, sonst Hersteller und Produktnummer.
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("{} {:04X}", self.manufacturer, self.product))
    }
}

fn descriptor_text(raw: &[u8]) -> Option<String> {
    let end = raw.iter().position(|&c| c == 0x0A).unwrap_or(raw.len());
    let s: String = raw[..end]
        .iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                ' '
            }
        })
        .collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Baut einen gültigen EDID-Grundblock für Tests.
    pub fn sample(mfg: &str, product: u16, serial: u32, name: Option<&str>) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..8].copy_from_slice(&HEADER);
        let c: Vec<u16> = mfg.bytes().map(|x| (x - b'A' + 1) as u16).collect();
        let m = (c[0] << 10) | (c[1] << 5) | c[2];
        b[8..10].copy_from_slice(&m.to_be_bytes());
        b[10..12].copy_from_slice(&product.to_le_bytes());
        b[12..16].copy_from_slice(&serial.to_le_bytes());
        b[18] = 1;
        b[19] = 4;
        // Deskriptor 1: Timing (nicht leer), Deskriptor 2: Name.
        b[54] = 0x01;
        b[55] = 0x1D;
        if let Some(n) = name {
            b[72 + 3] = 0xFC;
            let mut text = [b' '; 13];
            let n = n.as_bytes();
            text[..n.len()].copy_from_slice(n);
            if n.len() < 13 {
                text[n.len()] = 0x0A;
            }
            b[77..90].copy_from_slice(&text);
        } else {
            b[72 + 3] = 0x10; // Dummy
        }
        b[90 + 3] = 0x10;
        b[108 + 3] = 0x10;
        let sum = b[..127].iter().fold(0u8, |a, &x| a.wrapping_add(x));
        b[127] = 0u8.wrapping_sub(sum);
        b
    }

    #[test]
    fn parses_name_and_id() {
        let e = Edid::parse(&sample("ASM", 0x156F, 1234, Some("ASM-156FC"))).unwrap();
        assert_eq!(e.manufacturer, "ASM");
        assert_eq!(e.product, 0x156F);
        assert_eq!(e.name.as_deref(), Some("ASM-156FC"));
        assert_eq!(e.display_name(), "ASM-156FC");
        assert_eq!(e.id(), "ASM-156F-1234");
    }

    #[test]
    fn falls_back_without_name() {
        let e = Edid::parse(&sample("DEL", 0xA0B1, 0, None)).unwrap();
        assert_eq!(e.display_name(), "DEL A0B1");
        assert_eq!(e.id(), "DEL-A0B1-");
    }

    #[test]
    fn rejects_garbage() {
        assert!(Edid::parse(&[0u8; 128]).is_none());
        assert!(Edid::parse(&[0u8; 10]).is_none());
        let mut b = sample("ASM", 1, 1, None);
        b[20] ^= 1; // Prüfsumme kaputt
        assert!(Edid::parse(&b).is_none());
    }
}
