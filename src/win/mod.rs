//! Windows-Teil: App-Zustand, unsichtbares Hauptfenster, Tray-Menü und Ereignisse.

mod autostart;
mod dim;
mod flyout;
mod gfx;
mod monitors;
mod tray;
mod usb;
mod util;
mod wmi;
mod worker;

use crate::config::Config;
use crate::logic::{assist_dim, propagate, raw_to_percent, EchoFilter, Member, Range, Retry};
use monitors::Found;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tray::Tray;
use util::*;
use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::Devices::Display::GUID_DEVINTERFACE_MONITOR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Com::{
    CoInitializeEx, CoInitializeSecurity, COINIT_APARTMENTTHREADED, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{ShellExecuteW, NIN_SELECT};

/// NIN_SELECT | NINF_KEY
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Zugriff auf den App-Zustand (nur UI-Thread). Liefert `None`, falls der Zustand gerade
/// anderweitig in Benutzung ist (Re-Entrancy) – Aufrufer behandeln das als „nichts tun“.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

const MAIN_CLASS: PCWSTR = w!("DisplaxyMain");
const TIMER_REENUM: usize = 1;
const TIMER_SAVE: usize = 2;
/// Eingaben des Nutzers haben so lange Vorrang vor (älteren) gelesenen Hardwarewerten.
const USER_PRIORITY: Duration = Duration::from_millis(1500);

pub fn hinstance() -> HINSTANCE {
    unsafe {
        GetModuleHandleW(None)
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default()
    }
}

pub enum Ctrl {
    Ddc(worker::DdcWorker),
    Wmi,
    /// Kein DDC/CI, aber Beleuchtung über USB steuerbar.
    Usb(usb::UsbWorker),
    /// Kein DDC/CI: Bild per Software abdunkeln.
    Soft,
    /// Vorschau-Modus (`--demo`): keine Hardware.
    Demo,
}

pub struct Monitor {
    pub id: String,
    pub default_name: String,
    pub internal: bool,
    /// Hinweis im Flyout, wenn der Monitor kein DDC/CI kann („USB“, „Software“).
    pub tag: Option<&'static str>,
    /// Steuerbar und im Flyout sichtbar.
    pub ready: bool,
    pub brightness: u32,
    pub contrast: Option<u32>,
    pub ctrl: Ctrl,
    /// Software-Abdunklung; `None`, wenn nicht möglich (duplizierte Anzeige, Vorschau).
    dim: Option<dim::Dim>,
    pub last_user: Option<Instant>,
}

impl Monitor {
    fn user_recent(&self) -> bool {
        self.last_user.is_some_and(|t| t.elapsed() < USER_PRIORITY)
    }
}

pub struct App {
    pub main: HWND,
    pub tray: Option<Tray>,
    pub flyout: Option<HWND>,
    pub ui: flyout::Ui,
    pub cfg: Config,
    cfg_path: Option<PathBuf>,
    pub monitors: Vec<Monitor>,
    enum_gen: u64,
    retry: Retry,
    wmi: Option<wmi::WmiWorker>,
    wmi_events: bool,
    echo: EchoFilter,
    pub last_close: Option<Instant>,
    demo: bool,
}

impl App {
    fn new(main: HWND, cfg: Config, cfg_path: Option<PathBuf>, demo: bool) -> App {
        App {
            main,
            tray: None,
            flyout: None,
            ui: flyout::Ui::default(),
            cfg,
            cfg_path,
            monitors: Vec::new(),
            enum_gen: 0,
            retry: Retry::default(),
            wmi: None,
            wmi_events: false,
            echo: EchoFilter::default(),
            last_close: None,
            demo,
        }
    }

    fn notify(&self) -> Notify {
        Notify::new(self.main)
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.monitors.iter().position(|m| m.id == id)
    }

    /// Indizes der im Flyout sichtbaren Monitore.
    pub fn visible(&self) -> Vec<usize> {
        (0..self.monitors.len())
            .filter(|&i| self.monitors[i].ready)
            .collect()
    }

    pub fn name(&self, i: usize) -> String {
        let m = &self.monitors[i];
        self.cfg
            .monitors
            .get(&m.id)
            .and_then(|s| s.name.clone())
            .unwrap_or_else(|| m.default_name.clone())
    }

    pub fn range(&self, i: usize) -> Range {
        self.cfg.monitor(&self.monitors[i].id).range()
    }

    pub fn linked(&self, i: usize) -> bool {
        self.cfg
            .monitors
            .get(&self.monitors[i].id)
            .is_some_and(|s| s.linked)
    }

    fn members(&self) -> Vec<Member> {
        (0..self.monitors.len())
            .map(|i| Member {
                linked: self.monitors[i].ready && self.linked(i),
                range: self.range(i),
                value: self.monitors[i].brightness,
            })
            .collect()
    }

    /// Ist „Extra dunkel“ für den Monitor an? `None`, wenn es dort nicht geht.
    pub fn extra_dark(&self, i: usize) -> Option<bool> {
        let m = &self.monitors[i];
        if m.dim.is_none() || matches!(m.ctrl, Ctrl::Soft) {
            return None;
        }
        let default = matches!(m.ctrl, Ctrl::Usb(_));
        Some(self.cfg.monitor(&m.id).extra_dark.unwrap_or(default))
    }

    pub fn toggle_extra_dark(&mut self, i: usize) {
        if let Some(on) = self.extra_dark(i) {
            let id = self.monitors[i].id.clone();
            self.cfg.monitor_mut(&id).extra_dark = Some(!on);
            self.schedule_save();
            self.changed();
        }
    }

    /// Nach geänderten Werten: Abdunklung nachführen und Flyout neu zeichnen.
    fn changed(&mut self) {
        for i in 0..self.monitors.len() {
            let extra = self.extra_dark(i) == Some(true);
            let m = &mut self.monitors[i];
            let percent = match m.ctrl {
                Ctrl::Soft => m.brightness,
                _ if extra && m.ready => assist_dim(m.brightness),
                _ => 100,
            };
            if let Some(d) = &mut m.dim {
                d.set_brightness(percent);
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&self) {
        if let Some(f) = self.flyout {
            unsafe {
                let _ = InvalidateRect(Some(f), None, false);
            }
        }
    }

    /// Flyout-Größe neu berechnen lassen (Monitore hinzugekommen/entfernt, Kontrast an/aus).
    pub fn relayout(&self) {
        if let Some(f) = self.flyout {
            Notify::new(f).post(WM_APP_RELAYOUT, 0, 0);
        }
    }

    pub fn schedule_save(&self) {
        unsafe {
            SetTimer(Some(self.main), TIMER_SAVE, 2000, None);
        }
    }

    fn save_now(&self) {
        if let Some(p) = &self.cfg_path {
            let _ = self.cfg.save(p);
        }
    }

    /// Schickt einen Helligkeitswert an die Hardware (ohne Koppel-Logik).
    fn send(&mut self, i: usize, v: u32) {
        match &self.monitors[i].ctrl {
            Ctrl::Ddc(w) => w.set_brightness(v),
            Ctrl::Usb(w) => {
                w.set_brightness(v);
                let id = self.monitors[i].id.clone();
                self.cfg.monitor_mut(&id).usb_brightness = Some(v);
                self.schedule_save();
            }
            Ctrl::Soft => {
                let id = self.monitors[i].id.clone();
                self.cfg.monitor_mut(&id).soft_brightness = Some(v);
                self.schedule_save();
            }
            Ctrl::Wmi => {
                self.echo.record(v, Instant::now());
                if let Some(w) = &self.wmi {
                    w.set_brightness(v);
                }
            }
            Ctrl::Demo => {}
        }
    }

    /// Helligkeit eines Monitors durch den Nutzer setzen – gekoppelte Monitore folgen.
    pub fn set_brightness(&mut self, i: usize, v: u32) {
        let v = self.range(i).clamp(v);
        if self.monitors[i].brightness == v {
            return;
        }
        let now = Instant::now();
        self.monitors[i].brightness = v;
        self.monitors[i].last_user = Some(now);
        self.send(i, v);
        if let Some((g, changes)) = propagate(&self.members(), i, v) {
            self.cfg.group_value = g;
            for (j, t) in changes {
                self.monitors[j].brightness = t;
                self.monitors[j].last_user = Some(now);
                self.send(j, t);
            }
        }
        self.changed();
    }

    pub fn set_contrast(&mut self, i: usize, v: u32) {
        let m = &mut self.monitors[i];
        if m.contrast.is_none() || m.contrast == Some(v) {
            return;
        }
        m.contrast = Some(v.min(100));
        m.last_user = Some(Instant::now());
        if let Ctrl::Ddc(w) = &m.ctrl {
            w.set_contrast(v.min(100));
        }
        self.changed();
    }

    /// Alle gekoppelten Monitore auf den Gruppenwert bringen. Mit `anchor` wird der
    /// Gruppenwert zuerst aus diesem Monitor abgeleitet (z. B. interner Bildschirm).
    fn sync_group(&mut self, anchor: Option<usize>) {
        if let Some(a) = anchor {
            self.cfg.group_value = self.range(a).group_of(self.monitors[a].brightness);
        }
        let g = self.cfg.group_value;
        for j in 0..self.monitors.len() {
            if Some(j) == anchor || !self.monitors[j].ready || !self.linked(j) {
                continue;
            }
            let t = self.range(j).value_at(g);
            if t != self.monitors[j].brightness {
                self.monitors[j].brightness = t;
                self.send(j, t);
            }
        }
        self.changed();
    }

    pub fn toggle_link(&mut self, i: usize) {
        let id = self.monitors[i].id.clone();
        if self.linked(i) {
            self.cfg.monitor_mut(&id).linked = false;
        } else {
            let others = (0..self.monitors.len())
                .any(|j| j != i && self.monitors[j].ready && self.linked(j));
            self.cfg.monitor_mut(&id).linked = true;
            if others {
                // Rastet in die Gruppe ein: übernimmt den Gruppenwert.
                let t = self.range(i).value_at(self.cfg.group_value);
                if t != self.monitors[i].brightness {
                    self.monitors[i].brightness = t;
                    self.monitors[i].last_user = Some(Instant::now());
                    self.send(i, t);
                }
            } else {
                self.cfg.group_value = self.range(i).group_of(self.monitors[i].brightness);
            }
        }
        self.schedule_save();
        self.changed();
    }

    pub fn set_range(&mut self, i: usize, r: Range) {
        let id = self.monitors[i].id.clone();
        if self.range(i) == r {
            return;
        }
        self.cfg.monitor_mut(&id).set_range(r);
        let cur = self.monitors[i].brightness;
        let target = if self.linked(i) {
            r.value_at(self.cfg.group_value)
        } else {
            r.clamp(cur)
        };
        if target != cur {
            self.monitors[i].brightness = target;
            self.monitors[i].last_user = Some(Instant::now());
            self.send(i, target);
        }
        self.schedule_save();
        self.changed();
    }

    pub fn rename(&mut self, id: &str, name: Option<String>) {
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self.cfg.monitor_mut(id).name = name;
        self.schedule_save();
        self.changed();
    }

    /// Aktuelle Werte im Hintergrund neu einlesen (z. B. am Monitor per OSD geändert).
    pub fn refresh_values(&self) {
        for m in &self.monitors {
            match &m.ctrl {
                Ctrl::Ddc(w) => w.request_read(),
                Ctrl::Wmi => {
                    if let Some(w) = &self.wmi {
                        w.request_read();
                    }
                }
                Ctrl::Usb(_) | Ctrl::Soft | Ctrl::Demo => {}
            }
        }
    }

    fn on_enum(&mut self, found: Vec<Found>, mut usb: Vec<usb::UsbDisplay>) {
        let notify = self.notify();
        let mut old = std::mem::take(&mut self.monitors);
        // Welcher Bildschirm zum USB-Gerät gehört, ist nur bei je genau einem Kandidaten klar.
        let without_ddc = found
            .iter()
            .filter(|f| !f.internal && f.ddc.is_none() && !self.cfg.monitor(&f.id).ddc_seen)
            .count();
        let mut usb = (usb.len() == 1 && without_ddc == 1)
            .then(|| usb.pop())
            .flatten();
        // Vorhandene Abdunklung weiterverwenden, damit nichts flackert.
        let mut dims: Vec<Option<dim::Dim>> = found
            .iter()
            .map(|f| {
                let prev = old.iter_mut().find(|m| m.id == f.id);
                let mut d = prev
                    .and_then(|m| m.dim.take())
                    .unwrap_or_else(|| dim::Dim::new(f.area));
                d.set_area(f.area);
                (!f.shared).then_some(d)
            })
            .collect();
        let mut list = Vec::with_capacity(found.len());
        for (k, f) in found.into_iter().enumerate() {
            let dim = dims[k].take();
            if f.internal {
                let prev = old.iter().find(|m| m.internal && m.id == f.id);
                list.push(Monitor {
                    id: f.id,
                    default_name: f.name,
                    internal: true,
                    tag: None,
                    ready: prev.is_some_and(|p| p.ready),
                    brightness: prev.map_or(50, |p| p.brightness),
                    contrast: None,
                    ctrl: Ctrl::Wmi,
                    dim,
                    last_user: None,
                });
            } else if let Some(ddc) = f.ddc {
                let (bcur, bmax) = ddc.brightness;
                if !self.cfg.monitor(&f.id).ddc_seen {
                    self.cfg.monitor_mut(&f.id).ddc_seen = true;
                    self.schedule_save();
                }
                // Während der Suche vom Nutzer verstellt: dessen Wert gilt.
                let recent = old.iter().find(|m| m.id == f.id && m.user_recent());
                let worker = worker::DdcWorker::spawn(
                    f.id.clone(),
                    ddc.handle,
                    bmax,
                    ddc.contrast.map(|c| c.1),
                    notify,
                );
                if let Some(m) = recent {
                    worker.set_brightness(m.brightness);
                }
                list.push(Monitor {
                    id: f.id,
                    default_name: f.name,
                    internal: false,
                    tag: None,
                    ready: true,
                    brightness: recent.map_or(raw_to_percent(bcur, bmax), |m| m.brightness),
                    contrast: ddc.contrast.map(|(c, m)| raw_to_percent(c, m)),
                    ctrl: Ctrl::Ddc(worker),
                    dim,
                    last_user: None,
                });
            } else {
                let cfg = self.cfg.monitor(&f.id);
                if cfg.ddc_seen {
                    continue; // antwortet nur gerade nicht (z. B. nach dem Aufwachen)
                }
                if let Some(display) = usb.take() {
                    let worker = usb::UsbWorker::spawn(display);
                    let brightness = cfg.range().clamp(cfg.usb_brightness.unwrap_or(100));
                    if cfg.usb_brightness.is_some() {
                        // Das Display vergisst den Wert evtl. beim Ausschalten.
                        worker.set_brightness(brightness);
                    }
                    if cfg.soft_brightness.is_some() {
                        self.cfg.monitor_mut(&f.id).soft_brightness = None;
                        self.schedule_save();
                    }
                    list.push(Monitor {
                        id: f.id,
                        default_name: f.name,
                        internal: false,
                        tag: Some("USB"),
                        ready: true,
                        brightness,
                        contrast: None,
                        ctrl: Ctrl::Usb(worker),
                        dim,
                        last_user: None,
                    });
                    continue;
                }
                let brightness = cfg.range().clamp(cfg.soft_brightness.unwrap_or(100));
                list.push(Monitor {
                    id: f.id,
                    default_name: f.name,
                    internal: false,
                    tag: Some("Software"),
                    ready: true,
                    brightness,
                    contrast: None,
                    ctrl: Ctrl::Soft,
                    dim,
                    last_user: None,
                });
            }
        }
        self.monitors = list;
        drop(old); // beendet die alten Worker-Threads

        let internal = self.monitors.iter().position(|m| m.internal);
        if let Some(i) = internal {
            let w = self
                .wmi
                .get_or_insert_with(|| wmi::WmiWorker::spawn(notify));
            w.request_read();
            // Ist der interne Bildschirm gekoppelt, wartet die Gruppe auf seinen echten Wert.
            if self.linked(i) && !self.monitors[i].ready {
                self.changed();
                self.relayout();
                return;
            }
        }
        let anchor = internal.filter(|&i| self.monitors[i].ready && self.linked(i));
        self.sync_group(anchor);
        self.relayout();
    }

    fn on_ddc_read(&mut self, r: worker::ReadResult) {
        let Some(i) = self.index_of(&r.id) else {
            return;
        };
        let m = &mut self.monitors[i];
        if m.user_recent() {
            return;
        }
        if let Some(b) = r.brightness {
            m.brightness = b;
        }
        if r.contrast.is_some() {
            m.contrast = r.contrast;
        }
        self.changed();
    }

    fn on_wmi_read(&mut self, v: Option<u32>) {
        let Some(i) = self.monitors.iter().position(|m| m.internal) else {
            return;
        };
        match v {
            Some(b) => {
                if !self.wmi_events {
                    self.wmi_events = true;
                    wmi::spawn_event_listener(self.notify());
                }
                let was_ready = self.monitors[i].ready;
                self.monitors[i].ready = true;
                if !self.monitors[i].user_recent() {
                    self.monitors[i].brightness = b;
                }
                if !was_ready {
                    if self.linked(i) {
                        self.sync_group(Some(i));
                    }
                    self.relayout();
                }
                self.changed();
            }
            None => {
                if self.monitors[i].ready {
                    self.monitors[i].ready = false;
                    self.relayout();
                }
            }
        }
    }

    /// Helligkeit des internen Bildschirms wurde geändert (Windows-Regler, Fn-Tasten …).
    fn on_wmi_event(&mut self, b: u32) {
        let Some(i) = self.monitors.iter().position(|m| m.internal && m.ready) else {
            return;
        };
        let echo = self.echo.is_echo(b, Instant::now());
        self.monitors[i].brightness = b;
        if !echo {
            if let Some((g, changes)) = propagate(&self.members(), i, b) {
                self.cfg.group_value = g;
                for (j, t) in changes {
                    self.monitors[j].brightness = t;
                    self.send(j, t);
                }
                self.schedule_save();
            }
        }
        self.changed();
    }

    /// Vorschau mit erfundenen Bildschirmen (keine Hardware-Zugriffe, nichts wird gespeichert).
    fn load_demo(&mut self) {
        let demo = |id: &str, name: &str, internal: bool, b: u32, c: Option<u32>| Monitor {
            id: id.into(),
            default_name: name.into(),
            internal,
            tag: (id == "demo-4").then_some("Software"),
            ready: true,
            brightness: b,
            contrast: c,
            ctrl: Ctrl::Demo,
            dim: None,
            last_user: None,
        };
        self.monitors = vec![
            demo("demo-1", "Integrierter Bildschirm", true, 47, None),
            demo("demo-2", "ASM-156FC", false, 20, Some(50)),
            demo("demo-3", "DELL U2723QE", false, 60, Some(75)),
            demo("demo-4", "5-Zoll-Touch", false, 80, None),
        ];
        self.cfg.show_contrast = true;
        self.cfg.monitor_mut("demo-1").linked = true;
        self.cfg.monitor_mut("demo-2").linked = true;
        self.cfg.monitor_mut("demo-2").set_range(Range::new(10, 60));
        self.cfg.monitor_mut("demo-3").name = Some("Monitor rechts".into());
        self.sync_group(Some(0));
    }

    fn on_theme_change(&mut self) {
        if let Some(t) = self.tray.as_mut() {
            t.refresh();
        }
        self.ui.pal = flyout::Palette::current();
        self.ui.recreate_brush();
        self.invalidate();
    }
}

/// Plant eine Suche nach einem neuen Anlass (Aufwachen, Hotplug …).
fn schedule_enumeration(hwnd: HWND, ms: u32) {
    with_app(|a| a.retry.reset());
    unsafe {
        SetTimer(Some(hwnd), TIMER_REENUM, ms, None);
    }
}

fn is_dragging() -> bool {
    with_app(|a| a.ui.is_dragging()) == Some(true)
}

/// Gefundene Bildschirme, „einer antwortet nicht“, USB-steuerbare Displays.
type EnumResult = (Vec<Found>, bool, Vec<usb::UsbDisplay>);

fn start_enumeration() {
    if with_app(|a| a.demo) != Some(false) {
        return;
    }
    let Some((gen, notify)) = with_app(|a| {
        a.enum_gen += 1;
        (a.enum_gen, a.notify())
    }) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("enum".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let (found, silent) = monitors::enumerate();
            let result = (found, silent, usb::find());
            notify.post_box(WM_APP_ENUM_DONE, gen as usize, Box::new(result));
        });
}

fn toggle_flyout() {
    let Some((open, last_close)) = with_app(|a| (a.flyout, a.last_close)) else {
        return;
    };
    if let Some(f) = open {
        unsafe {
            let _ = DestroyWindow(f);
        }
    } else if last_close.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
        // Der Klick auf das Tray-Icon hat das Flyout gerade erst geschlossen.
    } else {
        flyout::open();
    }
}

const CMD_AUTOSTART: usize = 1;
const CMD_CONTRAST: usize = 2;
const CMD_REDETECT: usize = 3;
const CMD_ABOUT: usize = 4;
const CMD_EXIT: usize = 5;

fn tray_menu(hwnd: HWND, x: i32, y: i32) {
    let Some(show_contrast) = with_app(|a| a.cfg.show_contrast) else {
        return;
    };
    let autostart = autostart::is_enabled();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(
            menu,
            MF_STRING | check(autostart),
            CMD_AUTOSTART,
            w!("Beim Anmelden starten"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING | check(show_contrast),
            CMD_CONTRAST,
            w!("Kontrastregler anzeigen"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_REDETECT, w!("Monitore neu erkennen"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_ABOUT, w!("Über Displaxy"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Beenden"));

        // Ohne Vordergrund schließt sich das Menü nicht beim Wegklicken.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            x,
            y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        match cmd.0 as usize {
            CMD_AUTOSTART => {
                autostart::set(!autostart);
            }
            CMD_CONTRAST => {
                with_app(|a| {
                    a.cfg.show_contrast = !a.cfg.show_contrast;
                    a.schedule_save();
                    a.relayout();
                });
            }
            CMD_REDETECT => {
                with_app(|a| a.retry.reset());
                start_enumeration();
            }
            CMD_ABOUT => {
                let text = wide(&format!(
                    "Displaxy {}\n\nSchlanker Helligkeitsregler für mehrere Bildschirme.\n\n\
                     • Externe Monitore über DDC/CI, Laptop-Bildschirm über Windows.\n\
                     • Ketten-Symbol: Bildschirme koppeln. Ist der Laptop-Bildschirm gekoppelt,\n  \
                     steuert der Windows-Helligkeitsregler alle gekoppelten Bildschirme.\n\
                     • Bereichs-Symbol: Min/Max je Bildschirm festlegen.\n\
                     • Rechtsklick oder Doppelklick auf einen Namen: umbenennen.\n\n\
                     Quellcode und Downloads:\n{}\n\nGitHub-Seite jetzt öffnen?",
                    env!("CARGO_PKG_VERSION"),
                    GITHUB_URL
                ));
                let answer = MessageBoxW(
                    Some(hwnd),
                    PCWSTR(text.as_ptr()),
                    w!("Über Displaxy"),
                    MB_YESNO | MB_ICONINFORMATION,
                );
                if answer == IDYES {
                    ShellExecuteW(
                        Some(hwnd),
                        w!("open"),
                        w!("https://github.com/irondrax/Displaxy"),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
            CMD_EXIT => {
                let _ = DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

const GITHUB_URL: &str = "https://github.com/irondrax/Displaxy";

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_APP_TRAY => {
                match loword_i(lp.0) as u32 {
                    NIN_SELECT | NIN_KEYSELECT => toggle_flyout(),
                    WM_CONTEXTMENU => {
                        tray_menu(hwnd, loword_i(wp.0 as isize), hiword_i(wp.0 as isize))
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_APP_SHOW => {
                if with_app(|a| a.flyout.is_none()) == Some(true) {
                    flyout::open();
                }
                return LRESULT(0);
            }
            WM_APP_ENUM_DONE => {
                let (found, silent, usb) = *take_box::<EnumResult>(lp);
                let gen = wp.0 as u64;
                if with_app(|a| gen == a.enum_gen) != Some(true) {
                    return LRESULT(0);
                }
                if is_dragging() {
                    // Regler nicht unter dem Mauszeiger austauschen – gleich noch einmal suchen.
                    SetTimer(Some(hwnd), TIMER_REENUM, 2000, None);
                    return LRESULT(0);
                }
                let delay = with_app(|a| {
                    a.on_enum(found, usb);
                    silent.then(|| a.retry.next_delay()).flatten()
                })
                .flatten();
                if let Some(d) = delay {
                    SetTimer(Some(hwnd), TIMER_REENUM, d.as_millis() as u32, None);
                }
                return LRESULT(0);
            }
            WM_APP_DDC_READ => {
                let r = take_box::<worker::ReadResult>(lp);
                with_app(|a| a.on_ddc_read(*r));
                return LRESULT(0);
            }
            WM_APP_WMI_READ => {
                let v = (wp.0 != wmi::NO_VALUE).then_some(wp.0 as u32);
                with_app(|a| a.on_wmi_read(v));
                return LRESULT(0);
            }
            WM_APP_WMI_EVENT => {
                with_app(|a| a.on_wmi_event(wp.0 as u32));
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE => {
                schedule_enumeration(hwnd, 1500);
            }
            WM_DEVICECHANGE => {
                if matches!(wp.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE)
                    && is_display_device(lp)
                {
                    schedule_enumeration(hwnd, 1500);
                }
            }
            WM_POWERBROADCAST => {
                if matches!(wp.0 as u32, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                    schedule_enumeration(hwnd, 3000);
                }
                return LRESULT(1);
            }
            WM_TIMER => {
                let _ = KillTimer(Some(hwnd), wp.0);
                match wp.0 {
                    TIMER_REENUM => start_enumeration(),
                    TIMER_SAVE => {
                        with_app(|a| a.save_now());
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_SETTINGCHANGE => {
                if lp.0 != 0 {
                    let s = PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default();
                    if s == "ImmersiveColorSet" {
                        with_app(|a| a.on_theme_change());
                    }
                }
            }
            WM_QUERYENDSESSION => return LRESULT(1),
            WM_ENDSESSION => {
                with_app(|a| a.save_now());
                return LRESULT(0);
            }
            WM_DESTROY => {
                let flyout = with_app(|a| a.flyout).flatten();
                if let Some(f) = flyout {
                    let _ = DestroyWindow(f);
                }
                with_app(|a| {
                    a.save_now();
                    a.tray = None;
                });
                PostQuitMessage(0);
                return LRESULT(0);
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                with_app(|a| {
                    if let Some(t) = a.tray.as_mut() {
                        t.add();
                    }
                });
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// Dunkle Kontextmenüs, wenn Windows im dunklen Modus ist (undokumentiert, aber seit Windows 10 1903 stabil).
fn enable_dark_menus() {
    unsafe {
        let Ok(lib) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        // Ordinal 135: SetPreferredAppMode(AllowDark = 1)
        if let Some(f) = GetProcAddress(lib, PCSTR(135usize as *const u8)) {
            let f: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            f(1);
        }
        // Ordinal 136: FlushMenuThemes()
        if let Some(f) = GetProcAddress(lib, PCSTR(136usize as *const u8)) {
            let f: extern "system" fn() = std::mem::transmute(f);
            f();
        }
    }
}

/// Betrifft die Geräte-Nachricht einen Bildschirm? Andere HID-Geräte (Maus …) sind egal.
unsafe fn is_display_device(lp: LPARAM) -> bool {
    let Some(hdr) = (lp.0 as *const DEV_BROADCAST_HDR).as_ref() else {
        return false;
    };
    if hdr.dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE {
        return false;
    }
    let dev = lp.0 as *const DEV_BROADCAST_DEVICEINTERFACE_W;
    if (*dev).dbcc_classguid != usb::hid_guid() {
        return true;
    }
    let name = PCWSTR(std::ptr::addr_of!((*dev).dbcc_name).cast());
    name.to_string().is_ok_and(|n| usb::is_supported(&n))
}

fn register_device_notifications(hwnd: HWND) {
    for guid in [GUID_DEVINTERFACE_MONITOR, usb::hid_guid()] {
        register_device_class(hwnd, guid);
    }
}

fn register_device_class(hwnd: HWND, guid: windows::core::GUID) {
    let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        dbcc_classguid: guid,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterDeviceNotificationW(
            HANDLE(hwnd.0),
            &filter as *const _ as *const std::ffi::c_void,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
    }
}

/// `--exit`: laufende Instanz sauber beenden (für Installer/Updates) und auf ihr Ende warten.
fn exit_running_instance() {
    unsafe {
        let Ok(h) = FindWindowW(MAIN_CLASS, PCWSTR::null()) else {
            return;
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        // WM_CLOSE → WM_DESTROY: speichert die Einstellungen und entfernt das Tray-Icon.
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        if let Some(p) = process {
            WaitForSingleObject(p, 5000);
            let _ = CloseHandle(p);
        }
    }
}

/// Einstiegspunkt.
pub fn run() {
    if std::env::args().any(|a| a == "--exit") {
        exit_running_instance();
        return;
    }
    unsafe {
        // Nur eine Instanz: eine zweite öffnet stattdessen das Flyout der ersten.
        let _mutex = CreateMutexW(None, true, w!("Local\\Displaxy.SingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(MAIN_CLASS, PCWSTR::null()) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(h), WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
            return;
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );
        enable_dark_menus();
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );

        let hinst = hinstance();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: hinst,
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        flyout::register_class();

        // Unsichtbares Top-Level-Fenster (bekommt im Gegensatz zu Message-Only-Fenstern
        // WM_DISPLAYCHANGE und WM_SETTINGCHANGE).
        let Ok(main) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MAIN_CLASS,
            w!("Displaxy"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            return;
        };
        register_device_notifications(main);

        let demo = std::env::args().any(|a| a == "--demo");
        let cfg_path = if demo { None } else { Config::default_path() };
        let cfg = cfg_path.as_deref().map(Config::load).unwrap_or_default();
        autostart::refresh_path();

        APP.with(|c| *c.borrow_mut() = Some(App::new(main, cfg, cfg_path, demo)));
        with_app(|a| a.tray = Some(Tray::new(main)));
        if demo {
            with_app(|a| a.load_demo());
            let _ = PostMessageW(Some(main), WM_APP_SHOW, WPARAM(0), LPARAM(0));
        } else {
            start_enumeration();
        }
        set_efficiency_mode(true);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Aufräumen: Worker beenden, Handles freigeben.
        APP.with(|c| c.borrow_mut().take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RECT;

    fn found(ddc: bool) -> Vec<Found> {
        vec![Found {
            id: "touch".into(),
            name: "Touch".into(),
            internal: false,
            area: RECT {
                left: 0,
                top: 0,
                right: 80,
                bottom: 48,
            },
            shared: false,
            ddc: ddc.then(|| monitors::Ddc {
                handle: monitors::PhysHandle(0),
                brightness: (30, 100),
                contrast: None,
            }),
        }]
    }

    fn window(a: &App) -> Option<HWND> {
        a.monitors[0].dim.as_ref()?.window()
    }

    #[test]
    fn monitor_without_ddc_is_dimmed_until_ddc_answers() {
        let mut a = App::new(HWND::default(), Config::default(), None, false);
        a.on_enum(found(false), vec![]);
        assert!(a.monitors[0].tag == Some("Software") && window(&a).is_none());
        assert_eq!(a.monitors[0].brightness, 100);

        a.set_brightness(0, 40);
        let w = window(&a);
        assert!(w.is_some());
        // Erneute Suche: gleicher Wert, gleiches Fenster.
        a.on_enum(found(false), vec![]);
        assert_eq!((a.monitors[0].brightness, window(&a)), (40, w));

        // DDC/CI antwortet doch → echte Steuerung, Abdunklung weg.
        // USB-Steuerung gefunden → echte Beleuchtung statt Abdunklung.
        a.on_enum(found(false), vec![usb::UsbDisplay::fake()]);
        assert_eq!(a.monitors[0].tag, Some("USB"));
        assert!(!unsafe { IsWindow(w) }.as_bool());
        a.set_brightness(0, 70);
        a.on_enum(found(false), vec![usb::UsbDisplay::fake()]);
        assert_eq!((a.monitors[0].brightness, window(&a)), (70, None));
        // Untere Reglerhälfte: Abdunklung kommt dazu und übersteht eine neue Suche.
        a.set_brightness(0, 20);
        let w = window(&a);
        assert!(w.is_some());
        a.on_enum(found(false), vec![usb::UsbDisplay::fake()]);
        assert_eq!((a.monitors[0].brightness, window(&a)), (20, w));
        // USB-Kabel ab: Software-Regler beginnt wieder bei 100 %, nichts wird doppelt dunkel.
        a.on_enum(found(false), vec![]);
        assert_eq!((a.monitors[0].brightness, window(&a)), (100, None));
        a.on_enum(found(true), vec![]);
        assert!(matches!(a.monitors[0].ctrl, Ctrl::Ddc(_)));
        // Danach nur kurz stumm → nicht per Software abdunkeln.
        a.on_enum(found(false), vec![]);
        assert!(a.monitors.is_empty());
    }

    #[test]
    fn extra_dark_works_for_ddc_monitors() {
        let mut a = App::new(HWND::default(), Config::default(), None, false);
        a.on_enum(found(true), vec![]);
        a.set_brightness(0, 20);
        assert_eq!((a.extra_dark(0), window(&a)), (Some(false), None));

        a.toggle_extra_dark(0);
        let w = window(&a);
        assert!(w.is_some());
        a.set_brightness(0, 60); // obere Hälfte: nur echte Beleuchtung
        assert!(window(&a).is_none());
        a.set_brightness(0, 10);
        assert!(window(&a).is_some());
        a.toggle_extra_dark(0);
        assert!(window(&a).is_none());

        // Dupliziert: Abdunkeln träfe auch andere Bildschirme.
        let mut f = found(true);
        f[0].shared = true;
        a.on_enum(f, vec![]);
        assert_eq!(a.extra_dark(0), None);
    }
}
