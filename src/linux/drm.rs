//! Angeschlossene Bildschirme aus `/sys/class/drm` und ihre I²C-Busse.

use super::edid::Edid;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Connector {
    /// Anschluss, z. B. `DP-2` oder `eDP-1`.
    pub port: String,
    pub dir: PathBuf,
    pub internal: bool,
    pub edid_raw: Vec<u8>,
    pub edid: Option<Edid>,
    /// I²C-Bus für DDC/CI (`/dev/i2c-N`), falls der Treiber ihn verrät.
    pub bus: Option<u32>,
}

fn bus_number(name: &str) -> Option<u32> {
    name.strip_prefix("i2c-")?.parse().ok()
}

fn bus_of(dir: &Path) -> Option<u32> {
    if let Ok(target) = std::fs::read_link(dir.join("ddc")) {
        if let Some(n) = target
            .file_name()
            .and_then(|n| bus_number(&n.to_string_lossy()))
        {
            return Some(n);
        }
    }
    // DisplayPort: Der AUX-Kanal legt seinen I²C-Adapter direkt unter dem Anschluss an.
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find_map(|e| bus_number(&e.file_name().to_string_lossy()))
}

/// Alle verbundenen Anschlüsse, sortiert nach Name.
pub fn connectors(sys: &Path) -> Vec<Connector> {
    let Ok(rd) = std::fs::read_dir(sys.join("class/drm")) else {
        return Vec::new();
    };
    let mut v: Vec<Connector> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // Nur Anschlüsse wie `card1-DP-2`, nicht `card1` oder `renderD128`.
            let (card, port) = name.split_once('-')?;
            card.strip_prefix("card")?.parse::<u32>().ok()?;
            let dir = e.path();
            let status = std::fs::read_to_string(dir.join("status")).ok()?;
            if status.trim() != "connected" {
                return None;
            }
            let internal = ["eDP", "LVDS", "DSI"].iter().any(|p| port.starts_with(p));
            let edid_raw = std::fs::read(dir.join("edid")).unwrap_or_default();
            let edid = Edid::parse(&edid_raw);
            Some(Connector {
                port: port.to_owned(),
                bus: bus_of(&dir),
                dir,
                internal,
                edid_raw,
                edid,
            })
        })
        .collect();
    v.sort_by(|a, b| a.port.cmp(&b.port));
    v
}

/// I²C-Busse, die zu einer Grafikkarte gehören (PCI-Klasse 0x03…). Andere Busse
/// (z. B. SMBus mit RAM-Bausteinen) werden nie angesprochen.
pub fn display_buses(sys: &Path) -> Vec<u32> {
    let Ok(rd) = std::fs::read_dir(sys.join("bus/i2c/devices")) else {
        return Vec::new();
    };
    let mut v: Vec<u32> = rd
        .flatten()
        .filter_map(|e| {
            let n = bus_number(&e.file_name().to_string_lossy())?;
            let real = std::fs::canonicalize(e.path()).ok()?;
            real.ancestors()
                .skip(1)
                .take(6)
                .any(|a| {
                    std::fs::read_to_string(a.join("class"))
                        .is_ok_and(|c| c.trim().starts_with("0x03"))
                })
                .then_some(n)
        })
        .collect();
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::edid::tests::sample;

    #[test]
    fn finds_connectors_and_buses() {
        let sys = crate::linux::tests::tmpdir("drm");
        let pci = sys.join("devices/pci0000:00/0000:00:02.0");
        std::fs::create_dir_all(&pci).unwrap();
        std::fs::write(pci.join("class"), "0x030000\n").unwrap();
        let cls = sys.join("class/drm");
        std::fs::create_dir_all(&cls).unwrap();
        let mk = |name: &str, status: &str, edid: &[u8]| {
            let d = pci.join("drm/card1").join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("status"), format!("{status}\n")).unwrap();
            std::fs::write(d.join("edid"), edid).unwrap();
            std::os::unix::fs::symlink(&d, cls.join(name)).unwrap();
            d
        };
        let ext = sample("ASM", 0x156F, 7, Some("ASM-156FC"));
        let dp = mk("card1-DP-2", "connected", &ext);
        let i2c = dp.join("i2c-7");
        std::fs::create_dir_all(&i2c).unwrap();
        let edp = mk("card1-eDP-1", "connected", &[]);
        std::os::unix::fs::symlink(pci.join("i2c-3"), edp.join("ddc")).unwrap();
        mk("card1-HDMI-A-1", "disconnected", &[]);
        std::fs::create_dir_all(cls.join("card1")).unwrap();

        let v = connectors(&sys);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].port, "DP-2");
        assert!(!v[0].internal);
        assert_eq!(v[0].bus, Some(7));
        assert_eq!(v[0].edid.as_ref().unwrap().display_name(), "ASM-156FC");
        assert_eq!(v[1].port, "eDP-1");
        assert!(v[1].internal);
        assert_eq!(v[1].bus, Some(3));
        assert!(v[1].edid.is_none());

        // Busliste: i2c-7 hängt unter der Grafikkarte, i2c-0 unter einem SMBus-Controller.
        let smbus = sys.join("devices/pci0000:00/0000:00:1f.4");
        std::fs::create_dir_all(smbus.join("i2c-0")).unwrap();
        std::fs::write(smbus.join("class"), "0x0c0500\n").unwrap();
        let devs = sys.join("bus/i2c/devices");
        std::fs::create_dir_all(&devs).unwrap();
        std::os::unix::fs::symlink(&i2c, devs.join("i2c-7")).unwrap();
        std::os::unix::fs::symlink(smbus.join("i2c-0"), devs.join("i2c-0")).unwrap();
        assert_eq!(display_buses(&sys), vec![7]);

        std::fs::remove_dir_all(&sys).ok();
    }
}
