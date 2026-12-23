//! Einstellungsfenster (GTK4/libadwaita). Läuft nur, solange es geöffnet ist, und spricht
//! über den Unix-Socket mit `displaxyd`.

use super::desktop;
use super::ipc::{self, MonitorState, Request, State};
use crate::logic::{percent_to_raw, Range};
use adw::prelude::*;
use gtk::{gio, glib};
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const APP_ID: &str = "io.github.irondrax.Displaxy";

/// Nach einer Eingabe werden Rückmeldungen des Dienstes für diesen Regler kurz ignoriert,
/// damit er beim Ziehen nicht zurückspringt.
const HOLD: Duration = Duration::from_millis(700);

pub fn main() -> std::process::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        if let Some(w) = app.active_window() {
            w.present();
            return;
        }
        Ui::build(app);
    });
    let code = app.run_with_args::<&str>(&[]);
    std::process::ExitCode::from(code.get())
}

// ---------- logind ----------

/// Stellt das Panel über logind ein (`Session.SetBrightness`, ohne Root) – derselbe Weg,
/// den auch GNOME und KDE nutzen. Während ein Aufruf läuft, gewinnt der neueste Wert.
#[derive(Default)]
struct Logind {
    pending: RefCell<Option<(String, u32)>>,
    busy: Cell<bool>,
}

impl Logind {
    fn set(self: &Rc<Self>, device: &str, raw: u32, ui: &Rc<Ui>) {
        *self.pending.borrow_mut() = Some((device.to_owned(), raw));
        if !self.busy.get() {
            self.flush(ui.clone());
        }
    }

    fn flush(self: &Rc<Self>, ui: Rc<Ui>) {
        let Some((device, raw)) = self.pending.borrow_mut().take() else {
            self.busy.set(false);
            return;
        };
        self.busy.set(true);
        let this = self.clone();
        gio::bus_get(
            gio::BusType::System,
            None::<&gio::Cancellable>,
            move |bus| {
                let Ok(bus) = bus else {
                    ui.toast("Systembus nicht erreichbar.");
                    this.busy.set(false);
                    return;
                };
                let this2 = this.clone();
                bus.call(
                    Some("org.freedesktop.login1"),
                    "/org/freedesktop/login1/session/auto",
                    "org.freedesktop.login1.Session",
                    "SetBrightness",
                    Some(&("backlight", device.as_str(), raw).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    3000,
                    None::<&gio::Cancellable>,
                    move |res| {
                        if let Err(e) = res {
                            eprintln!("displaxy-settings: SetBrightness: {e}");
                            ui.toast(
                                "Helligkeit des eingebauten Displays konnte nicht gesetzt werden.",
                            );
                        }
                        this2.flush(ui);
                    },
                );
            },
        );
    }
}

// ---------- Fenster ----------

struct MonRows {
    group: adw::PreferencesGroup,
    brightness: gtk::Scale,
    contrast: Option<gtk::Scale>,
    linked: adw::SwitchRow,
    range: Option<(adw::ExpanderRow, adw::SpinRow, adw::SpinRow)>,
    name: adw::EntryRow,
    reset_name: gtk::Button,
    name_dirty: Cell<bool>,
    last_brightness: Cell<Option<Instant>>,
    last_contrast: Cell<Option<Instant>>,
}

struct Ui {
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    page: adw::PreferencesPage,
    banner: adw::Banner,
    empty: adw::PreferencesGroup,
    problems: adw::PreferencesGroup,
    problem_rows: RefCell<Vec<adw::ActionRow>>,
    groups: RefCell<Vec<adw::PreferencesGroup>>,
    rows: RefCell<HashMap<String, Rc<MonRows>>>,
    layout: RefCell<String>,
    state: RefCell<State>,
    stream: RefCell<Option<gio::SocketConnection>>,
    updating: Cell<bool>,
    show_contrast: adw::SwitchRow,
    rescan: adw::ActionRow,
    kde: Option<adw::SwitchRow>,
    logind: Rc<Logind>,
    spawned: Cell<bool>,
}

fn cfg_home() -> PathBuf {
    crate::config::xdg_config_home().unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// `displaxyd` neben diesem Programm, sonst aus `$PATH`.
fn daemon_exe() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("displaxyd")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("displaxyd"))
}

impl Ui {
    fn build(app: &adw::Application) {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Displaxy")
            .default_width(480)
            .default_height(760)
            .build();
        let title = adw::WindowTitle::new("Displaxy", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        let about = gtk::Button::from_icon_name("help-about-symbolic");
        about.set_tooltip_text(Some("Über Displaxy"));
        header.pack_end(&about);

        let banner = adw::Banner::new(
            "Plasma regelt externe Monitore zusätzlich selbst – das stört die Kopplung.",
        );
        banner.set_button_label(Some("Abschalten"));

        let connecting = adw::StatusPage::builder()
            .icon_name("display-brightness-symbolic")
            .title("Verbinde mit dem Displaxy-Dienst …")
            .build();
        let page = adw::PreferencesPage::new();
        let stack = gtk::Stack::new();
        stack.add_named(&connecting, Some("connecting"));
        stack.add_named(&page, Some("page"));
        stack.set_vexpand(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&banner);
        content.append(&stack);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content));
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&toasts));
        window.set_content(Some(&view));

        // Allgemeine Einstellungen (immer unten).
        let general = adw::PreferencesGroup::builder().title("Allgemein").build();
        let autostart = adw::SwitchRow::builder()
            .title("Beim Anmelden starten")
            .subtitle("Hintergrunddienst, der externe Monitore nachführt")
            .active(desktop::autostart_enabled(&cfg_home()))
            .build();
        general.add(&autostart);
        let show_contrast = adw::SwitchRow::builder()
            .title("Kontrastregler anzeigen")
            .build();
        general.add(&show_contrast);
        let kde = desktop::is_kde().then(|| {
            let r = adw::SwitchRow::builder()
                .title("Plasma-eigene Steuerung externer Monitore abschalten")
                .subtitle("Empfohlen: sonst regelt Plasma externe Monitore zusätzlich")
                .active(desktop::kde_ddc_disabled(&cfg_home()))
                .build();
            general.add(&r);
            r
        });
        let rescan = adw::ActionRow::builder()
            .title("Monitore neu erkennen")
            .build();
        let rescan_btn = gtk::Button::with_label("Neu erkennen");
        rescan_btn.set_valign(gtk::Align::Center);
        rescan.add_suffix(&rescan_btn);
        general.add(&rescan);

        let empty = adw::PreferencesGroup::builder()
            .title("Keine steuerbaren Bildschirme gefunden")
            .description(
                "Externe Monitore brauchen DDC/CI (im Menü des Monitors einschalten). \
                 Nach der Installation einmal ab- und wieder anmelden, damit der Zugriff \
                 auf I²C erlaubt ist. Details: displaxyd --diagnose",
            )
            .visible(false)
            .build();
        page.add(&empty);
        let problems = adw::PreferencesGroup::builder()
            .title("Angeschlossen, aber nicht steuerbar")
            .description("Einzelheiten zeigt im Terminal: displaxyd --diagnose")
            .visible(false)
            .build();
        page.add(&problems);
        page.add(&general);

        let ui = Rc::new(Ui {
            window,
            title,
            toasts,
            stack,
            page,
            banner,
            empty,
            problems,
            problem_rows: RefCell::default(),
            groups: RefCell::default(),
            rows: RefCell::default(),
            layout: RefCell::default(),
            state: RefCell::default(),
            stream: RefCell::default(),
            updating: Cell::new(false),
            show_contrast,
            rescan,
            kde,
            logind: Rc::default(),
            spawned: Cell::new(false),
        });

        autostart.connect_active_notify(glib::clone!(
            #[weak(rename_to = ui)]
            ui,
            move |row| {
                if let Err(e) = desktop::set_autostart(&cfg_home(), row.is_active(), &daemon_exe())
                {
                    ui.toast(&format!("Autostart nicht geändert: {e}"));
                }
            }
        ));
        ui.show_contrast.connect_active_notify(glib::clone!(
            #[weak(rename_to = ui)]
            ui,
            move |row| {
                if !ui.updating.get() {
                    ui.send(&Request::SetShowContrast {
                        show: row.is_active(),
                    });
                }
            }
        ));
        if let Some(k) = &ui.kde {
            k.connect_active_notify(glib::clone!(
                #[weak(rename_to = ui)]
                ui,
                move |row| {
                    if ui.updating.get() {
                        return;
                    }
                    match desktop::set_kde_ddc_disabled(&cfg_home(), row.is_active()) {
                        Ok(()) => ui.toast(if row.is_active() {
                            "Plasma steuert externe Monitore nicht mehr selbst."
                        } else {
                            "Plasma steuert externe Monitore wieder selbst."
                        }),
                        Err(e) => ui.toast(&format!("Nicht geändert: {e}")),
                    }
                    ui.update_banner();
                }
            ));
        }
        ui.banner.connect_button_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            ui,
            move |_| {
                if let Some(k) = &ui.kde {
                    k.set_active(true); // löst das Abschalten aus
                }
            }
        ));
        rescan_btn.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            ui,
            move |_| ui.send(&Request::Rescan)
        ));
        about.connect_clicked(glib::clone!(
            #[weak(rename_to = ui)]
            ui,
            move |_| {
                adw::AboutDialog::builder()
                    .application_name("Displaxy")
                    .application_icon(APP_ID)
                    .version(env!("CARGO_PKG_VERSION"))
                    .comments(
                        "Schlanker Helligkeitsregler für mehrere Monitore. Der normale \
                         Helligkeitsregler des Systems steuert gekoppelte externe Monitore mit.",
                    )
                    .website("https://github.com/irondrax/Displaxy")
                    .license_type(gtk::License::MitX11)
                    .build()
                    .present(Some(&ui.window));
            }
        ));

        ui.window.present();
        ui.connect();
    }

    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    fn send(&self, req: &Request) {
        let Ok(mut line) = serde_json::to_vec(req) else {
            return;
        };
        line.push(b'\n');
        let failed = match self.stream.borrow().as_ref() {
            Some(c) => c
                .output_stream()
                .write_all(&line, None::<&gio::Cancellable>)
                .is_err(),
            None => false,
        };
        if failed {
            self.stream.borrow_mut().take();
        }
    }

    // ---------- Verbindung ----------

    fn connect(self: &Rc<Self>) {
        let addr = gio::UnixSocketAddress::new(&ipc::socket_path());
        let client = gio::SocketClient::new();
        match SocketClientExt::connect(&client, &addr, None::<&gio::Cancellable>) {
            Ok(conn) => self.attach(conn),
            Err(_) => {
                if !self.spawned.replace(true) {
                    self.spawn_daemon();
                }
                let ui = self.clone();
                glib::timeout_add_local_once(Duration::from_millis(400), move || ui.connect());
            }
        }
    }

    fn spawn_daemon(&self) {
        use std::os::unix::process::CommandExt;
        let child = std::process::Command::new(daemon_exe())
            .stdin(std::process::Stdio::null())
            .process_group(0)
            .spawn();
        match child {
            // Ein eigener Thread räumt den Prozess ab, falls er vor dem Fenster endet.
            Ok(mut c) => {
                std::thread::spawn(move || c.wait());
            }
            Err(e) => self.toast(&format!("Dienst displaxyd nicht startbar: {e}")),
        }
    }

    fn attach(self: &Rc<Self>, conn: gio::SocketConnection) {
        let input = gio::DataInputStream::new(&conn.input_stream());
        *self.stream.borrow_mut() = Some(conn);
        self.send(&Request::Subscribe);

        let ui = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(Some(line)) = input.read_line_utf8_future(glib::Priority::DEFAULT).await {
                if let Ok(state) = serde_json::from_str::<State>(&line) {
                    ui.apply_state(state);
                }
            }
            // Dienst beendet (z. B. Neustart) → neu verbinden.
            ui.stream.borrow_mut().take();
            ui.stack.set_visible_child_name("connecting");
            ui.spawned.set(false);
            glib::timeout_add_local_once(Duration::from_millis(500), move || ui.connect());
        });
    }

    // ---------- Zustand anzeigen ----------

    fn apply_state(self: &Rc<Self>, state: State) {
        let key = layout_key(&state);
        if *self.layout.borrow() != key {
            self.rebuild(&state);
            *self.layout.borrow_mut() = key;
        }
        self.updating.set(true);
        self.title.set_subtitle(if state.demo {
            "Demo (simulierte Monitore)"
        } else {
            ""
        });
        self.show_contrast.set_active(state.show_contrast);
        self.rescan
            .set_subtitle(if state.scanning { "Erkenne …" } else { "" });
        self.empty
            .set_visible(!state.scanning && state.monitors.is_empty() && state.problems.is_empty());
        self.update_problems(&state);
        let rows = self.rows.borrow();
        let panel = state.monitors.iter().any(|m| m.internal);
        for m in &state.monitors {
            if let Some(r) = rows.get(&m.id) {
                update_rows(r, m, panel);
            }
        }
        drop(rows);
        self.updating.set(false);
        *self.state.borrow_mut() = state;
        self.stack.set_visible_child_name("page");
        self.update_banner();
    }

    fn update_problems(&self, state: &State) {
        if self.state.borrow().problems == state.problems {
            return;
        }
        for row in self.problem_rows.borrow_mut().drain(..) {
            self.problems.remove(&row);
        }
        for p in &state.problems {
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(format!("{} ({})", p.name, p.port))
                .subtitle(&p.text)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
            self.problems.add(&row);
            self.problem_rows.borrow_mut().push(row);
        }
        self.problems.set_visible(!state.problems.is_empty());
    }

    fn update_banner(&self) {
        let has_external = self.state.borrow().monitors.iter().any(|m| !m.internal);
        let show = self
            .kde
            .as_ref()
            .is_some_and(|k| !k.is_active() && has_external);
        self.banner.set_revealed(show);
    }

    fn rebuild(self: &Rc<Self>, state: &State) {
        for g in self.groups.borrow_mut().drain(..) {
            self.page.remove(&g);
        }
        self.rows.borrow_mut().clear();
        let mut groups = Vec::new();
        for m in &state.monitors {
            let r = self.monitor_rows(m, state.show_contrast);
            groups.push(r.group.clone());
            self.rows.borrow_mut().insert(m.id.clone(), r);
        }
        // PreferencesPage hängt nur an; deshalb die Gruppen an den Anfang verschieben.
        for g in groups.iter().rev() {
            self.page.add(g);
            if let Some(parent) = g.parent() {
                if let Some(bx) = parent.downcast_ref::<gtk::Box>() {
                    bx.reorder_child_after(g, None::<&gtk::Widget>);
                }
            }
        }
        *self.groups.borrow_mut() = groups;
    }

    fn monitor_rows(self: &Rc<Self>, m: &MonitorState, show_contrast: bool) -> Rc<MonRows> {
        let group = adw::PreferencesGroup::new();

        let brightness = slider();
        let b_row = adw::ActionRow::builder().title("Helligkeit").build();
        b_row.add_prefix(&gtk::Image::from_icon_name("display-brightness-symbolic"));
        b_row.add_suffix(&brightness);
        group.add(&b_row);

        let contrast = (show_contrast && m.contrast.is_some()).then(|| {
            let s = slider();
            let row = adw::ActionRow::builder().title("Kontrast").build();
            row.add_prefix(&gtk::Image::from_icon_name("color-select-symbolic"));
            row.add_suffix(&s);
            group.add(&row);
            s
        });

        let linked = adw::SwitchRow::builder()
            .title(if m.internal {
                "Externe Monitore folgen diesem Display"
            } else {
                "An den Systemregler koppeln"
            })
            .build();
        group.add(&linked);

        let range = (!m.internal).then(|| {
            let exp = adw::ExpanderRow::builder()
                .title("Bereich")
                .subtitle("Helligkeit dieses Monitors bei 0 % und 100 % des Systemreglers")
                .build();
            let min = adw::SpinRow::with_range(0.0, 100.0, 1.0);
            min.set_title("Minimum (%)");
            let max = adw::SpinRow::with_range(0.0, 100.0, 1.0);
            max.set_title("Maximum (%)");
            exp.add_row(&min);
            exp.add_row(&max);
            group.add(&exp);
            (exp, min, max)
        });

        let name = adw::EntryRow::builder()
            .title("Name")
            .show_apply_button(true)
            .build();
        let reset_name = gtk::Button::from_icon_name("edit-undo-symbolic");
        reset_name.set_tooltip_text(Some("Ursprünglichen Namen verwenden"));
        reset_name.set_valign(gtk::Align::Center);
        reset_name.add_css_class("flat");
        name.add_suffix(&reset_name);
        group.add(&name);

        let rows = Rc::new(MonRows {
            group,
            brightness,
            contrast,
            linked,
            range,
            name,
            reset_name,
            name_dirty: Cell::new(false),
            last_brightness: Cell::new(None),
            last_contrast: Cell::new(None),
        });
        self.wire(m, &rows);
        rows
    }

    fn wire(self: &Rc<Self>, m: &MonitorState, rows: &Rc<MonRows>) {
        let id = m.id.clone();
        let weak = Rc::downgrade(self);
        let r = Rc::downgrade(rows);
        rows.brightness.connect_value_changed({
            let (weak, r, id) = (weak.clone(), r.clone(), id.clone());
            move |s| {
                let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                    return;
                };
                if ui.updating.get() {
                    return;
                }
                r.last_brightness.set(Some(Instant::now()));
                ui.on_brightness(&id, s.value().round() as u32);
            }
        });
        if let Some(c) = &rows.contrast {
            let (weak, r, id) = (weak.clone(), r.clone(), id.clone());
            c.connect_value_changed(move |s| {
                let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                    return;
                };
                if ui.updating.get() {
                    return;
                }
                r.last_contrast.set(Some(Instant::now()));
                ui.send(&Request::SetContrast {
                    id: id.clone(),
                    value: s.value().round() as u32,
                });
            });
        }
        rows.linked.connect_active_notify({
            let (weak, id) = (weak.clone(), id.clone());
            move |row| {
                let Some(ui) = weak.upgrade() else { return };
                if !ui.updating.get() {
                    ui.send(&Request::SetLinked {
                        id: id.clone(),
                        linked: row.is_active(),
                    });
                }
            }
        });
        if let Some((_, min, max)) = &rows.range {
            for spin in [min, max] {
                let (weak, r, id) = (weak.clone(), r.clone(), id.clone());
                spin.connect_value_notify(move |_| {
                    let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                        return;
                    };
                    if ui.updating.get() {
                        return;
                    }
                    if let Some((_, min, max)) = &r.range {
                        ui.send(&Request::SetRange {
                            id: id.clone(),
                            min: min.value().round() as u32,
                            max: max.value().round() as u32,
                        });
                    }
                });
            }
        }
        rows.name.connect_changed({
            let (weak, r) = (weak.clone(), r.clone());
            move |_| {
                let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                    return;
                };
                if !ui.updating.get() {
                    r.name_dirty.set(true);
                }
            }
        });
        rows.name.connect_apply({
            let (weak, r, id) = (weak.clone(), r.clone(), id.clone());
            move |row| {
                let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                    return;
                };
                r.name_dirty.set(false);
                ui.send(&Request::Rename {
                    id: id.clone(),
                    name: Some(row.text().to_string()),
                });
            }
        });
        rows.reset_name.connect_clicked(move |_| {
            let (Some(ui), Some(r)) = (weak.upgrade(), r.upgrade()) else {
                return;
            };
            r.name_dirty.set(false);
            ui.send(&Request::Rename {
                id: id.clone(),
                name: None,
            });
        });
    }

    /// Ein Helligkeitsregler im Fenster wurde bewegt.
    fn on_brightness(self: &Rc<Self>, id: &str, value: u32) {
        let state = self.state.borrow().clone();
        let Some(m) = state.monitors.iter().find(|m| m.id == id) else {
            return;
        };
        let panel = state.monitors.iter().find(|m| m.internal);
        if m.internal {
            if state.demo {
                self.send(&Request::SetBrightness {
                    id: id.into(),
                    value,
                });
            } else if let (Some(dev), Some(max)) = (&m.backlight, m.backlight_max) {
                self.logind.set(dev, percent_to_raw(value, max), self);
            }
            return;
        }
        self.send(&Request::SetBrightness {
            id: id.into(),
            value,
        });
        // Gekoppelt: Das Panel (und damit der Systemregler) zieht mit.
        if let Some(p) = panel.filter(|p| p.linked && m.linked && !state.demo) {
            if let (Some(dev), Some(max)) = (&p.backlight, p.backlight_max) {
                let g = Range::new(m.min, m.max).group_of(value);
                let target = Range::default().value_at(g);
                self.logind.set(dev, percent_to_raw(target, max), self);
            }
        }
    }
}

fn slider() -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    s.set_digits(0);
    s.set_draw_value(true);
    s.set_value_pos(gtk::PositionType::Right);
    s.set_hexpand(true);
    s.set_width_request(220);
    s.set_valign(gtk::Align::Center);
    s
}

/// Bestimmt, wann das Fenster neu aufgebaut werden muss.
fn layout_key(s: &State) -> String {
    s.monitors
        .iter()
        .map(|m| format!("{}:{}:{}", m.id, m.internal, m.contrast.is_some()))
        .chain(std::iter::once(format!("c{}", s.show_contrast)))
        .collect::<Vec<_>>()
        .join("|")
}

fn held(t: &Cell<Option<Instant>>) -> bool {
    t.get().is_some_and(|t| t.elapsed() < HOLD)
}

fn update_rows(r: &MonRows, m: &MonitorState, panel: bool) {
    r.group.set_title(&glib::markup_escape_text(&m.name));
    r.group.set_description(Some(&if m.internal {
        "Eingebautes Display · Systemregler".to_owned()
    } else {
        format!("Extern · {} · DDC/CI", m.port)
    }));
    r.brightness.set_sensitive(m.brightness.is_some());
    if let Some(b) = m.brightness {
        if !held(&r.last_brightness) {
            r.brightness.set_value(b as f64);
        }
    }
    if let (Some(s), Some(c)) = (&r.contrast, m.contrast) {
        if !held(&r.last_contrast) {
            s.set_value(c as f64);
        }
    }
    r.linked.set_active(m.linked);
    if !m.internal {
        r.linked.set_subtitle(if panel {
            "Folgt dem Helligkeitsregler des Systems"
        } else {
            "Kein eingebautes Display gefunden – nichts zum Folgen"
        });
    }
    if let Some((exp, min, max)) = &r.range {
        exp.set_subtitle(&format!(
            "{}–{} % · Helligkeit bei 0 % und 100 % des Systemreglers",
            m.min, m.max
        ));
        min.set_value(m.min as f64);
        max.set_value(m.max as f64);
    }
    if !r.name_dirty.get() && r.name.text() != m.name {
        r.name.set_text(&m.name);
    }
    r.reset_name.set_visible(m.custom_name);
}
