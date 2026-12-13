//! Kernel-uevents über Netlink (`NETLINK_KOBJECT_UEVENT`, Gruppe 1, ohne Root).

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Uevent {
    pub action: String,
    pub subsystem: String,
    pub devpath: String,
    pub hotplug: bool,
}

impl Uevent {
    /// Letzter Teil des Gerätepfads, z. B. `intel_backlight`.
    pub fn devname(&self) -> &str {
        self.devpath.rsplit('/').next().unwrap_or("")
    }
}

/// Wertet eine Kernel-Nachricht `aktion@pfad\0SCHLÜSSEL=WERT\0…` aus.
pub fn parse(buf: &[u8]) -> Option<Uevent> {
    let mut parts = buf.split(|&b| b == 0).filter(|p| !p.is_empty());
    let head = std::str::from_utf8(parts.next()?).ok()?;
    // Nachrichten von udevd (beginnen mit „libudev“) haben ein anderes Format.
    head.contains('@').then_some(())?;
    let mut ev = Uevent::default();
    for p in parts {
        let Ok(s) = std::str::from_utf8(p) else {
            continue;
        };
        let Some((k, v)) = s.split_once('=') else {
            continue;
        };
        match k {
            "ACTION" => ev.action = v.to_owned(),
            "SUBSYSTEM" => ev.subsystem = v.to_owned(),
            "DEVPATH" => ev.devpath = v.to_owned(),
            "HOTPLUG" => ev.hotplug = v == "1",
            _ => {}
        }
    }
    if ev.action.is_empty() {
        let (action, path) = head.split_once('@')?;
        ev.action = action.to_owned();
        ev.devpath = path.to_owned();
    }
    Some(ev)
}

pub struct Socket(OwnedFd);

impl Socket {
    pub fn open() -> io::Result<Socket> {
        // SAFETY: einfache Systemaufrufe; der Deskriptor wird sofort in OwnedFd übernommen.
        unsafe {
            let fd = libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                libc::NETLINK_KOBJECT_UEVENT,
            );
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
            addr.nl_groups = 1;
            let rc = libc::bind(
                fd.as_raw_fd(),
                &addr as *const libc::sockaddr_nl as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            );
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Socket(fd))
        }
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Liest alle anstehenden Ereignisse (nicht blockierend).
    pub fn drain(&self) -> Vec<Uevent> {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            // SAFETY: Puffer gültig und groß genug.
            let n = unsafe { libc::recv(self.fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n <= 0 {
                break;
            }
            if let Some(ev) = parse(&buf[..n as usize]) {
                out.push(ev);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kernel_message() {
        let msg = b"change@/devices/pci0000:00/0000:00:02.0/drm/card1/card1-eDP-1/intel_backlight\0ACTION=change\0DEVPATH=/devices/pci0000:00/0000:00:02.0/drm/card1/card1-eDP-1/intel_backlight\0SUBSYSTEM=backlight\0SOURCE=sysfs\0SEQNUM=4711\0";
        let ev = parse(msg).unwrap();
        assert_eq!(ev.action, "change");
        assert_eq!(ev.subsystem, "backlight");
        assert_eq!(ev.devname(), "intel_backlight");
        assert!(!ev.hotplug);

        let ev = parse(b"change@/devices/x/drm/card1\0ACTION=change\0SUBSYSTEM=drm\0HOTPLUG=1\0")
            .unwrap();
        assert_eq!(ev.subsystem, "drm");
        assert!(ev.hotplug);
    }

    #[test]
    fn ignores_udev_messages() {
        assert!(parse(b"libudev\0\xfe\xed\xca\xfe").is_none());
        assert!(parse(b"").is_none());
    }
}
