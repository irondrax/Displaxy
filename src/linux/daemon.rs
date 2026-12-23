//! Hintergrunddienst `displaxyd`.
//!
//! Ein Thread wartet mit `poll()` auf Kernel-Ereignisse (Backlight, Bildschirm-Hotplug),
//! Einstellungsfenster und Signale; im Leerlauf verbraucht er keine Rechenzeit. Ändert der
//! Desktop die Helligkeit des Panels, folgen alle gekoppelten externen Monitore.

use super::backlight::Backlight;
use super::ipc::{self, LineBuffer, MonitorState, ProblemState, Request, State, PANEL_ID};
use super::monitors::{self, Scan, PANEL_NAME};
use super::uevent;
use super::worker::{DdcWorker, Msg, Queue};
use crate::config::Config;
use crate::logic::{propagate, raw_to_percent, EchoFilter, Member, Range, Retry};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wartezeit nach einem Hotplug-Ereignis, bis neu erkannt wird.
const RESCAN_DELAY: Duration = Duration::from_millis(1500);
/// Verzögerung beim Speichern der Konfiguration.
const SAVE_DELAY: Duration = Duration::from_millis(500);

enum Ctrl {
    Panel(Vec<Backlight>),
    Ddc(DdcWorker),
    Demo,
    /// Während einer Neuerkennung vorübergehend ohne Verbindung.
    /// Zwischenzeitlich gewünschte Werte (Helligkeit, Kontrast) werden danach gesetzt.
    Detached(Option<u32>, Option<u32>),
}

struct Mon {
    id: String,
    default_name: String,
    port: String,
    internal: bool,
    brightness: Option<u32>,
    contrast: Option<u32>,
    ctrl: Ctrl,
}

struct Client {
    stream: UnixStream,
    buf: LineBuffer,
    subscribed: bool,
}

pub struct Options {
    pub demo: bool,
    pub sys: PathBuf,
    pub socket: PathBuf,
    pub cfg_path: Option<PathBuf>,
}

pub struct Daemon {
    opts: Options,
    cfg: Config,
    mons: Vec<Mon>,
    problems: Vec<ProblemState>,
    queue: Arc<Queue>,
    listener: UnixListener,
    uevents: Option<uevent::Socket>,
    signals: Option<OwnedFd>,
    notify: Vec<(File, String)>,
    clients: Vec<Client>,
    echo: EchoFilter,
    scanning: bool,
    rescan_at: Option<Instant>,
    rescan_again: bool,
    retry: Retry,
    wake: Option<OwnedFd>,
    save_at: Option<Instant>,
    dirty: bool,
    quit: bool,
}

/// Blockiert SIGTERM/SIGINT/SIGHUP und liefert sie über einen signalfd.
/// Muss vor dem Start weiterer Threads aufgerufen werden (die Maske wird vererbt).
fn signal_fd() -> Option<OwnedFd> {
    // SAFETY: Standard-Signalverwaltung mit lokal initialisierten Mengen.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
    }
}

/// timerfd, der lesbar wird, sobald die Systemuhr springt. Das passiert bei jedem Aufwachen
/// aus Standby/Ruhezustand; der Dienst muss dafür nichts abfragen.
fn wake_fd() -> Option<OwnedFd> {
    // SAFETY: Systemaufrufe mit gültigen Argumenten; der Deskriptor geht in OwnedFd über.
    unsafe {
        let fd = libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK);
        if fd < 0 {
            return None;
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let mut spec: libc::itimerspec = std::mem::zeroed();
        spec.it_value.tv_sec = i32::MAX as libc::time_t; // 2038: läuft praktisch nie ab
        let flags = libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET;
        (libc::timerfd_settime(fd.as_raw_fd(), flags, &spec, std::ptr::null_mut()) == 0)
            .then_some(fd)
    }
}

/// Fehler beim Start.
pub enum StartError {
    AlreadyRunning,
    Io(std::io::Error),
}

/// Prüft, ob unter `path` schon ein Dienst antwortet.
pub fn is_running(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

impl Daemon {
    pub fn new(opts: Options) -> Result<Daemon, StartError> {
        if is_running(&opts.socket) {
            return Err(StartError::AlreadyRunning);
        }
        let _ = std::fs::remove_file(&opts.socket);
        let listener = UnixListener::bind(&opts.socket).map_err(StartError::Io)?;
        let _ = std::fs::set_permissions(&opts.socket, std::fs::Permissions::from_mode(0o600));
        listener.set_nonblocking(true).map_err(StartError::Io)?;

        let signals = signal_fd();
        let uevents = if opts.demo {
            None
        } else {
            uevent::Socket::open()
                .map_err(|e| eprintln!("displaxyd: Kernel-Ereignisse nicht verfügbar: {e}"))
                .ok()
        };
        let cfg = opts
            .cfg_path
            .as_deref()
            .map(Config::load)
            .unwrap_or_default();
        Ok(Daemon {
            opts,
            cfg,
            mons: Vec::new(),
            problems: Vec::new(),
            queue: Queue::new().map_err(StartError::Io)?,
            listener,
            uevents,
            signals,
            notify: Vec::new(),
            clients: Vec::new(),
            echo: EchoFilter::default(),
            scanning: false,
            rescan_at: None,
            rescan_again: false,
            retry: Retry::default(),
            wake: wake_fd(),
            save_at: None,
            dirty: false,
            quit: false,
        })
    }

    // ---------- Zustand ----------

    fn state(&self) -> State {
        State {
            demo: self.opts.demo,
            scanning: self.scanning,
            show_contrast: self.cfg.show_contrast,
            problems: self.problems.clone(),
            monitors: self
                .mons
                .iter()
                .map(|m| {
                    let s = self.cfg.monitor(&m.id);
                    let (backlight, backlight_max) = match &m.ctrl {
                        Ctrl::Panel(b) => {
                            (b.first().map(|b| b.name.clone()), b.first().map(|b| b.max))
                        }
                        _ => (None, None),
                    };
                    let range = self.range_of(m);
                    MonitorState {
                        id: m.id.clone(),
                        name: s.name.clone().unwrap_or_else(|| m.default_name.clone()),
                        default_name: m.default_name.clone(),
                        custom_name: s.name.is_some(),
                        internal: m.internal,
                        port: m.port.clone(),
                        linked: s.linked,
                        min: range.min,
                        max: range.max,
                        brightness: m.brightness,
                        contrast: m.contrast,
                        backlight,
                        backlight_max,
                    }
                })
                .collect(),
        }
    }

    /// Das Panel regelt der Desktop über den vollen Bereich; Bereiche gelten für Externe.
    fn range_of(&self, m: &Mon) -> Range {
        if m.internal {
            Range::default()
        } else {
            self.cfg.monitor(&m.id).range()
        }
    }

    fn members(&self) -> Vec<Member> {
        self.mons
            .iter()
            .map(|m| Member {
                linked: self.cfg.monitor(&m.id).linked,
                range: self.range_of(m),
                value: m.brightness.unwrap_or(u32::MAX),
            })
            .collect()
    }

    fn panel_index(&self) -> Option<usize> {
        self.mons.iter().position(|m| m.internal)
    }

    fn config_changed(&mut self) {
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        self.dirty = true;
    }

    fn save(&mut self) {
        self.save_at = None;
        if let Some(p) = &self.opts.cfg_path {
            if let Err(e) = self.cfg.save(p) {
                eprintln!("displaxyd: Konfiguration nicht gespeichert: {e}");
            }
        }
    }

    // ---------- Helligkeit ----------

    /// Setzt einen Monitor auf `value` (ohne Kopplung).
    fn apply(&mut self, i: usize, value: u32) {
        let m = &mut self.mons[i];
        match &mut m.ctrl {
            Ctrl::Ddc(w) => w.set_brightness(value),
            // Das Panel stellt im echten Betrieb das Einstellungsfenster über logind ein;
            // die zu erwartende Rückmeldung soll keine neue Kopplung auslösen.
            Ctrl::Panel(_) => self.echo.record(value, Instant::now()),
            Ctrl::Detached(b, _) => *b = Some(value),
            Ctrl::Demo => {}
        }
        m.brightness = Some(value);
        self.dirty = true;
    }

    /// Monitor `i` wurde auf `value` gestellt: übernehmen und Gekoppelte nachziehen.
    fn set_linked_value(&mut self, i: usize, value: u32) {
        let value = value.min(crate::logic::MAX);
        let members = self.members();
        self.mons[i].brightness = Some(value);
        self.dirty = true;
        if let Some((_, changes)) = propagate(&members, i, value) {
            for (j, target) in changes {
                self.apply(j, target);
            }
        }
    }

    /// Der Desktop hat das Panel verändert (Kernel-Ereignis).
    fn on_panel_percent(&mut self, percent: u32) {
        let Some(i) = self.panel_index() else { return };
        if self.echo.is_echo(percent, Instant::now()) {
            self.mons[i].brightness = Some(percent);
            self.dirty = true;
            return;
        }
        if self.mons[i].brightness == Some(percent) {
            return;
        }
        self.set_linked_value(i, percent);
    }

    /// Bringt alle gekoppelten Externen auf den Wert, der zum Panel passt.
    fn apply_group(&mut self) {
        let Some(p) = self.panel_index() else { return };
        let Some(value) = self.mons[p].brightness else {
            return;
        };
        if !self.cfg.monitor(PANEL_ID).linked {
            return;
        }
        let g = Range::default().group_of(value);
        for i in 0..self.mons.len() {
            let s = self.cfg.monitor(&self.mons[i].id);
            if i != p && s.linked {
                let target = s.range().value_at(g);
                if self.mons[i].brightness != Some(target) {
                    self.apply(i, target);
                }
            }
        }
    }

    fn read_panel_device(&mut self, name: &str) {
        let Some(i) = self.panel_index() else { return };
        let Ctrl::Panel(bls) = &self.mons[i].ctrl else {
            return;
        };
        if let Some(p) = bls
            .iter()
            .find(|b| b.name == name)
            .and_then(|b| b.percent())
        {
            self.on_panel_percent(p);
        }
    }

    // ---------- Erkennung ----------

    /// Plant eine Suche nach einem neuen Anlass (Aufwachen, Hotplug …).
    fn schedule_scan(&mut self) {
        self.retry.reset();
        self.rescan_at = Some(Instant::now() + RESCAN_DELAY);
    }

    fn start_scan(&mut self) {
        self.rescan_at = None;
        if self.scanning {
            self.rescan_again = true;
            return;
        }
        self.scanning = true;
        self.dirty = true;
        if self.opts.demo {
            self.queue.push(Msg::Scanned(Scan::default()));
            return;
        }
        // Alte Verbindungen schließen, damit sich Erkennung und Worker nicht in die Quere kommen.
        for m in &mut self.mons {
            if matches!(m.ctrl, Ctrl::Ddc(_)) {
                m.ctrl = Ctrl::Detached(None, None);
            }
        }
        let q = self.queue.clone();
        let sys = self.opts.sys.clone();
        let spawned = std::thread::Builder::new()
            .name("scan".into())
            .spawn(move || q.push(Msg::Scanned(monitors::scan(&sys))));
        if spawned.is_err() {
            self.scanning = false;
        }
    }

    fn ensure_settings(&mut self, id: &str) {
        if !self.cfg.monitors.contains_key(id) {
            // Neue Monitore folgen standardmäßig dem Systemregler.
            self.cfg.monitor_mut(id).linked = true;
            self.config_changed();
        }
    }

    fn on_scanned(&mut self, scan: Scan) {
        self.scanning = false;
        self.dirty = true;
        let silent = scan.silent();
        self.problems = scan
            .problems
            .iter()
            .map(|p| ProblemState {
                port: p.port.clone(),
                name: p.name.clone(),
                text: p.reason.help().to_owned(),
            })
            .collect();
        let mut mons = Vec::new();
        if self.opts.demo {
            mons = demo_monitors(&self.mons);
        } else {
            if !scan.backlights.is_empty() {
                mons.push(Mon {
                    id: PANEL_ID.into(),
                    default_name: PANEL_NAME.into(),
                    port: String::new(),
                    internal: true,
                    brightness: scan.backlights[0].percent(),
                    contrast: None,
                    ctrl: Ctrl::Panel(scan.backlights),
                });
            }
            for e in scan.exts {
                let worker = DdcWorker::spawn(
                    e.id.clone(),
                    e.bus,
                    e.brightness.1,
                    e.contrast.map(|c| c.1),
                    self.queue.clone(),
                );
                // Während der Suche gewünschte Werte jetzt nachholen.
                let (want_b, want_c) = match self.mons.iter().find(|m| m.id == e.id) {
                    Some(Mon {
                        ctrl: Ctrl::Detached(b, c),
                        ..
                    }) => (*b, *c),
                    _ => (None, None),
                };
                if let Some(b) = want_b {
                    worker.set_brightness(b);
                }
                if let Some(c) = want_c {
                    worker.set_contrast(c);
                }
                let read_b = raw_to_percent(e.brightness.0, e.brightness.1);
                let read_c = e.contrast.map(|(c, m)| raw_to_percent(c, m));
                mons.push(Mon {
                    id: e.id,
                    default_name: e.name,
                    port: e.port,
                    internal: false,
                    brightness: want_b.or(Some(read_b)),
                    contrast: read_c.map(|c| want_c.unwrap_or(c)),
                    ctrl: Ctrl::Ddc(worker),
                });
            }
        }
        for id in mons.iter().map(|m| m.id.clone()).collect::<Vec<_>>() {
            self.ensure_settings(&id);
        }
        self.mons = mons;
        self.notify = self
            .mons
            .iter()
            .filter_map(|m| match &m.ctrl {
                Ctrl::Panel(b) => Some(b),
                _ => None,
            })
            .flatten()
            .filter_map(|b| {
                let mut f = File::open(b.notify_file()).ok()?;
                let mut s = String::new();
                let _ = f.read_to_string(&mut s); // nötig, damit POLLPRI scharf ist
                Some((f, b.name.clone()))
            })
            .collect();
        self.apply_group();
        if std::mem::take(&mut self.rescan_again) {
            self.rescan_at = Some(Instant::now() + RESCAN_DELAY);
        } else if silent && self.rescan_at.is_none() {
            self.rescan_at = self.retry.next_delay().map(|d| Instant::now() + d);
        }
    }

    fn on_read(&mut self, id: &str, brightness: Option<u32>, contrast: Option<u32>) {
        if let Some(m) = self.mons.iter_mut().find(|m| m.id == id) {
            if brightness.is_some() {
                m.brightness = brightness;
            }
            if contrast.is_some() {
                m.contrast = contrast;
            }
            self.dirty = true;
        }
    }

    // ---------- Aufträge ----------

    fn handle(&mut self, client: usize, req: Request) {
        let idx = |s: &Self, id: &str| s.mons.iter().position(|m| m.id == id);
        match req {
            Request::Subscribe => {
                self.clients[client].subscribed = true;
                self.dirty = true;
                // Werte könnten am Monitor selbst verstellt worden sein.
                for m in &self.mons {
                    if let Ctrl::Ddc(w) = &m.ctrl {
                        w.request_read();
                    }
                }
            }
            Request::SetBrightness { id, value } => {
                let Some(i) = idx(self, &id) else { return };
                if self.mons[i].internal && !self.opts.demo {
                    return; // Panel stellt das Fenster über logind ein.
                }
                match &mut self.mons[i].ctrl {
                    Ctrl::Ddc(w) => w.set_brightness(value.min(crate::logic::MAX)),
                    Ctrl::Detached(b, _) => *b = Some(value.min(crate::logic::MAX)),
                    _ => {}
                }
                self.set_linked_value(i, value);
            }
            Request::SetContrast { id, value } => {
                let Some(i) = idx(self, &id) else { return };
                let value = value.min(crate::logic::MAX);
                match &mut self.mons[i].ctrl {
                    Ctrl::Ddc(w) => w.set_contrast(value),
                    Ctrl::Detached(_, c) => *c = Some(value),
                    _ => {}
                }
                if self.mons[i].contrast.is_some() {
                    self.mons[i].contrast = Some(value);
                    self.dirty = true;
                }
            }
            Request::SetLinked { id, linked } => {
                if idx(self, &id).is_none() {
                    return;
                }
                self.cfg.monitor_mut(&id).linked = linked;
                self.config_changed();
                if linked {
                    self.apply_group();
                }
            }
            Request::SetRange { id, min, max } => {
                let Some(i) = idx(self, &id) else { return };
                if self.mons[i].internal {
                    return;
                }
                self.cfg.monitor_mut(&id).set_range(Range::new(min, max));
                self.config_changed();
                self.apply_group();
            }
            Request::Rename { id, name } => {
                let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
                self.cfg.monitor_mut(&id).name = name;
                self.config_changed();
            }
            Request::SetShowContrast { show } => {
                self.cfg.show_contrast = show;
                self.config_changed();
            }
            Request::Rescan => {
                self.retry.reset();
                self.start_scan();
            }
            Request::Quit => self.quit = true,
        }
    }

    fn accept(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            if stream.set_nonblocking(true).is_ok() {
                self.clients.push(Client {
                    stream,
                    buf: LineBuffer::default(),
                    subscribed: false,
                });
            }
        }
    }

    /// Liest Aufträge eines Fensters; `false` = Verbindung beendet.
    fn read_client(&mut self, c: usize) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            match self.clients[c].stream.read(&mut buf) {
                Ok(0) => return false,
                Ok(n) => {
                    for line in self.clients[c].buf.feed(&buf[..n]) {
                        match serde_json::from_str::<Request>(&line) {
                            Ok(req) => self.handle(c, req),
                            Err(e) => eprintln!("displaxyd: ungültiger Auftrag: {e}"),
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
    }

    fn broadcast(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let state = self.state();
        self.clients
            .retain_mut(|c| !c.subscribed || ipc::send(&mut c.stream, &state).is_ok());
    }

    // ---------- Ereignisschleife ----------

    pub fn run(&mut self) {
        self.start_scan();
        while !self.quit {
            let mut fds = vec![
                pollfd(self.listener.as_raw_fd(), libc::POLLIN),
                pollfd(self.queue.fd(), libc::POLLIN),
                pollfd(
                    self.signals.as_ref().map_or(-1, |s| s.as_raw_fd()),
                    libc::POLLIN,
                ),
                pollfd(self.uevents.as_ref().map_or(-1, |u| u.fd()), libc::POLLIN),
                pollfd(
                    self.wake.as_ref().map_or(-1, |w| w.as_raw_fd()),
                    libc::POLLIN,
                ),
            ];
            let n_fixed = fds.len();
            fds.extend(
                self.notify
                    .iter()
                    .map(|(f, _)| pollfd(f.as_raw_fd(), libc::POLLPRI | libc::POLLERR)),
            );
            let n_notify = self.notify.len();
            fds.extend(
                self.clients
                    .iter()
                    .map(|c| pollfd(c.stream.as_raw_fd(), libc::POLLIN)),
            );

            let timeout = [self.rescan_at, self.save_at]
                .into_iter()
                .flatten()
                .min()
                .map_or(-1, |t| {
                    let d = t.saturating_duration_since(Instant::now());
                    d.as_millis().min(i32::MAX as u128) as i32 + 1
                });
            // SAFETY: `fds` ist ein gültiges, veränderbares Feld der angegebenen Länge.
            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if rc < 0 {
                if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                    continue;
                }
                eprintln!("displaxyd: poll fehlgeschlagen");
                break;
            }
            let ready = |i: usize| fds[i].revents != 0;

            if ready(2) {
                self.quit = true;
            }
            if ready(1) {
                for m in self.queue.take() {
                    match m {
                        Msg::Scanned(s) => self.on_scanned(s),
                        Msg::Read {
                            id,
                            brightness,
                            contrast,
                        } => self.on_read(&id, brightness, contrast),
                    }
                }
            }
            if ready(3) {
                let events = self.uevents.as_ref().map(|u| u.drain()).unwrap_or_default();
                for ev in events {
                    match ev.subsystem.as_str() {
                        "backlight" if ev.action == "change" => {
                            self.read_panel_device(ev.devname());
                        }
                        "backlight" | "drm" => self.schedule_scan(),
                        _ => {}
                    }
                }
            }
            if ready(4) {
                if let Some(w) = &self.wake {
                    let mut n = 0u64;
                    // SAFETY: liest 8 Bytes in eine gültige Variable; ECANCELED ist erwartet
                    // und macht den Zeitgeber für das nächste Aufwachen wieder scharf.
                    unsafe { libc::read(w.as_raw_fd(), (&mut n as *mut u64).cast(), 8) };
                }
                self.schedule_scan();
            }
            let changed: Vec<String> = (0..n_notify)
                .filter(|&k| ready(n_fixed + k))
                .map(|k| {
                    let (f, name) = &mut self.notify[k];
                    let mut s = String::new();
                    let _ = f.rewind().and_then(|_| f.read_to_string(&mut s));
                    name.clone()
                })
                .collect();
            for name in changed {
                self.read_panel_device(&name);
            }
            // Fenster: rückwärts, damit Indizes beim Entfernen gültig bleiben.
            let n_clients = self.clients.len();
            for c in (0..n_clients).rev() {
                if ready(n_fixed + n_notify + c) && !self.read_client(c) {
                    self.clients.remove(c);
                }
            }
            if ready(0) {
                self.accept();
            }

            let now = Instant::now();
            if self.rescan_at.is_some_and(|t| t <= now) {
                self.start_scan();
            }
            if self.save_at.is_some_and(|t| t <= now) {
                self.save();
            }
            self.broadcast();
        }
        if self.save_at.is_some() {
            self.save();
        }
        let _ = std::fs::remove_file(&self.opts.socket);
    }
}

const HELP: &str = "displaxyd – externe Monitore folgen dem Helligkeitsregler des Systems

Aufruf: displaxyd [OPTION]
  (ohne)        Dienst starten (läuft im Hintergrund der Sitzung)
  --demo        mit simulierten Monitoren starten (zum Ausprobieren)
  --diagnose    erkannte Bildschirme, I²C-Zugriff und DDC/CI prüfen
  --exit        laufenden Dienst beenden
  --version     Version anzeigen
";

/// Einstiegspunkt von `displaxyd`; liefert den Exit-Code.
pub fn main() -> i32 {
    let arg = std::env::args().nth(1);
    let socket = ipc::socket_path();
    match arg.as_deref() {
        None | Some("--demo") => {}
        Some("--diagnose") => {
            print!("{}", super::diag::report(&super::sys_root()));
            return 0;
        }
        Some("--exit") => return if stop_running(&socket) { 0 } else { 1 },
        Some("--version") => {
            println!("displaxyd {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Some("-h" | "--help") => {
            print!("{HELP}");
            return 0;
        }
        Some(other) => {
            eprint!("Unbekannte Option: {other}\n\n{HELP}");
            return 2;
        }
    }
    let demo = arg.is_some();
    let opts = Options {
        demo,
        sys: super::sys_root(),
        socket,
        cfg_path: if demo { None } else { Config::default_path() },
    };
    match Daemon::new(opts) {
        Ok(mut d) => {
            d.run();
            0
        }
        Err(StartError::AlreadyRunning) => {
            eprintln!("displaxyd läuft bereits.");
            0
        }
        Err(StartError::Io(e)) => {
            eprintln!("displaxyd: Start fehlgeschlagen: {e}");
            1
        }
    }
}

/// Beendet einen laufenden Dienst und wartet (höchstens 3 s), bis er weg ist.
pub fn stop_running(socket: &Path) -> bool {
    let Ok(mut s) = UnixStream::connect(socket) else {
        return true; // läuft nicht
    };
    if ipc::send(&mut s, &Request::Quit).is_err() {
        return false;
    }
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = [0u8; 256];
    // Der Dienst schließt die Verbindung beim Beenden.
    while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
    !is_running(socket)
}

fn pollfd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

/// Simulierte Monitore für `--demo` (Werte bleiben über Neuerkennungen erhalten).
fn demo_monitors(old: &[Mon]) -> Vec<Mon> {
    let keep = |id: &str, b: u32, c: Option<u32>| {
        old.iter()
            .find(|m| m.id == id)
            .map_or((Some(b), c), |m| (m.brightness, m.contrast))
    };
    let mk = |id: &str, name: &str, port: &str, internal: bool, b: u32, c: Option<u32>| {
        let (brightness, contrast) = keep(id, b, c);
        Mon {
            id: id.into(),
            default_name: name.into(),
            port: port.into(),
            internal,
            brightness,
            contrast,
            ctrl: Ctrl::Demo,
        }
    };
    vec![
        mk(PANEL_ID, PANEL_NAME, "eDP-1", true, 47, None),
        mk("DEMO-1", "ASM-156FC", "DP-2", false, 20, Some(50)),
        mk("DEMO-2", "DELL U2720Q", "HDMI-A-1", false, 60, Some(75)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daemon(name: &str) -> Daemon {
        let dir = crate::linux::tests::tmpdir(name);
        let mut d = match Daemon::new(Options {
            demo: true,
            sys: dir.clone(),
            socket: dir.join("s.sock"),
            cfg_path: None,
        }) {
            Ok(d) => d,
            Err(_) => panic!("start"),
        };
        d.start_scan();
        for m in d.queue.take() {
            if let Msg::Scanned(s) = m {
                d.on_scanned(s);
            }
        }
        d
    }

    fn values(d: &Daemon) -> Vec<Option<u32>> {
        d.mons.iter().map(|m| m.brightness).collect()
    }

    #[test]
    fn externals_follow_panel_with_ranges() {
        let mut d = daemon("dmn1");
        // Neue Monitore sind gekoppelt und folgen sofort dem Panel (47 %).
        assert_eq!(values(&d), vec![Some(47), Some(47), Some(47)]);

        d.cfg.monitor_mut("DEMO-1").set_range(Range::new(10, 60));
        d.apply_group();
        assert_eq!(values(&d)[1], Some(34)); // 10 + 0,47 · 50

        // Desktop stellt das Panel auf 80 %.
        d.on_panel_percent(80);
        assert_eq!(values(&d), vec![Some(80), Some(50), Some(80)]);

        // Entkoppelter Monitor bleibt stehen.
        d.cfg.monitor_mut("DEMO-2").linked = false;
        d.on_panel_percent(20);
        assert_eq!(values(&d), vec![Some(20), Some(20), Some(80)]);

        // Externer gekoppelter Regler im Fenster → Panel folgt (Echo wird nicht erneut verteilt).
        d.handle_test(Request::SetBrightness {
            id: "DEMO-1".into(),
            value: 60,
        });
        assert_eq!(values(&d), vec![Some(100), Some(60), Some(80)]);
    }

    #[test]
    fn silent_monitor_is_retried_until_exhausted() {
        let silent = || Scan {
            problems: vec![monitors::Problem {
                port: "DP-2".into(),
                name: "ASM-156FC".into(),
                reason: monitors::Reason::NoReply,
                detail: String::new(),
            }],
            ..Scan::default()
        };
        let mut d = daemon("dmn4");
        assert!(d.wake.is_some());
        assert!(d.rescan_at.is_none()); // alles gefunden → keine Wiederholung
        for _ in 0..5 {
            d.on_scanned(silent());
            assert!(d.rescan_at.take().is_some());
        }
        d.on_scanned(silent());
        assert!(d.rescan_at.is_none());
        assert_eq!(d.state().problems[0].name, "ASM-156FC");
        // Neuer Anlass (Aufwachen, Hotplug) → wieder von vorn.
        d.schedule_scan();
        d.rescan_at = None;
        d.on_scanned(silent());
        assert!(d.rescan_at.is_some());
    }

    #[test]
    fn panel_unlinked_stops_following() {
        let mut d = daemon("dmn2");
        d.cfg.monitor_mut(PANEL_ID).linked = false;
        d.on_panel_percent(90);
        assert_eq!(values(&d), vec![Some(90), Some(47), Some(47)]);
        // Wieder koppeln zieht die Externen nach.
        d.handle_test(Request::SetLinked {
            id: PANEL_ID.into(),
            linked: true,
        });
        assert_eq!(values(&d), vec![Some(90), Some(90), Some(90)]);
    }

    #[test]
    fn state_reports_names_and_ranges() {
        let mut d = daemon("dmn3");
        d.handle_test(Request::Rename {
            id: "DEMO-1".into(),
            name: Some("  Links ".into()),
        });
        d.handle_test(Request::SetRange {
            id: "DEMO-1".into(),
            min: 70,
            max: 20,
        });
        let s = d.state();
        let m = &s.monitors[1];
        assert_eq!((m.name.as_str(), m.custom_name), ("Links", true));
        assert_eq!((m.min, m.max), (20, 70));
        assert!(s.monitors[0].internal && s.monitors[0].min == 0);
        d.handle_test(Request::Rename {
            id: "DEMO-1".into(),
            name: None,
        });
        assert_eq!(d.state().monitors[1].name, "ASM-156FC");
    }

    impl Daemon {
        fn handle_test(&mut self, r: Request) {
            if self.clients.is_empty() {
                let (a, _b) = UnixStream::pair().unwrap();
                self.clients.push(Client {
                    stream: a,
                    buf: LineBuffer::default(),
                    subscribed: false,
                });
            }
            self.handle(0, r);
        }
    }
}
