//! Das Regler-Fenster („Flyout“) über dem Tray: selbst gezeichnet mit GDI, DPI-skaliert.
//!
//! Pro Bildschirm: Name, Symbole für Koppeln (Kette) und Bereich (|↔|), Helligkeitsregler mit
//! Wert und optional ein Kontrastregler. Das Fenster wird beim Schließen zerstört, damit im
//! Leerlauf keine GDI-Ressourcen belegt bleiben.

use super::util::*;
use super::{hinstance, with_app, App};
use crate::logic::Range;
use std::collections::HashSet;
use std::sync::Once;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_ANY};
use windows::Win32::UI::Controls::{EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("DisplaxyFlyout");

// Maße in DIP (96 DPI).
const WIDTH: i32 = 360;
const PAD: i32 = 14;
const NAME_H: i32 = 26;
const SLIDER_H: i32 = 38;
const CONTRAST_H: i32 = 30;
const ROW_GAP: i32 = 8;
const ICON: i32 = 28;
const VALUE_W: i32 = 36;
const GLYPH_W: i32 = 26;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// Farben passend zum Windows-Design (hell/dunkel + Akzentfarbe).
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: COLORREF,
    pub text: COLORREF,
    pub dim: COLORREF,
    pub track: COLORREF,
    pub track_dim: COLORREF,
    pub hover: COLORREF,
    pub accent: COLORREF,
    pub thumb_border: COLORREF,
    pub edit_bg: COLORREF,
    pub border: COLORREF,
}

impl Default for Palette {
    fn default() -> Self {
        Palette::current()
    }
}

impl Palette {
    pub fn current() -> Palette {
        let light = system_uses_light_theme();
        // AccentPalette: 8 Farben (RGBA): Light3, Light2, Light1, Base, Dark1, Dark2, Dark3, –
        let accent = reg_binary(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent",
            "AccentPalette",
            RRF_RT_ANY,
        )
        .filter(|b| b.len() >= 32)
        .map(|b| {
            let i = if light { 4 * 4 } else { 4 };
            rgb(b[i], b[i + 1], b[i + 2])
        })
        .unwrap_or(if light {
            rgb(0x00, 0x5F, 0xB8)
        } else {
            rgb(0x4C, 0xC2, 0xFF)
        });
        if light {
            Palette {
                bg: rgb(0xF3, 0xF3, 0xF3),
                text: rgb(0x1A, 0x1A, 0x1A),
                dim: rgb(0x60, 0x60, 0x60),
                track: rgb(0x8A, 0x8A, 0x8A),
                track_dim: rgb(0xD6, 0xD6, 0xD6),
                hover: rgb(0xE4, 0xE4, 0xE4),
                accent,
                thumb_border: rgb(0xFF, 0xFF, 0xFF),
                edit_bg: rgb(0xFF, 0xFF, 0xFF),
                border: rgb(0xD0, 0xD0, 0xD0),
            }
        } else {
            Palette {
                bg: rgb(0x20, 0x20, 0x20),
                text: rgb(0xFF, 0xFF, 0xFF),
                dim: rgb(0xA0, 0xA0, 0xA0),
                track: rgb(0x9A, 0x9A, 0x9A),
                track_dim: rgb(0x45, 0x45, 0x45),
                hover: rgb(0x33, 0x33, 0x33),
                accent,
                thumb_border: rgb(0xE8, 0xE8, 0xE8),
                edit_bg: rgb(0x2C, 0x2C, 0x2C),
                border: rgb(0x3A, 0x3A, 0x3A),
            }
        }
    }
}

struct Fonts {
    name: HFONT,
    value: HFONT,
    small: HFONT,
}

impl Fonts {
    fn new(dpi: u32) -> Fonts {
        let make = |px: i32, weight: i32| unsafe {
            CreateFontW(
                -scale(px, dpi),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32,
                w!("Segoe UI"),
            )
        };
        Fonts {
            name: make(14, 400),
            value: make(14, 600),
            small: make(12, 400),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.name.into());
            let _ = DeleteObject(self.value.into());
            let _ = DeleteObject(self.small.into());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Brightness,
    Contrast,
    RangeMin,
    RangeMax,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Link(usize),
    Range(usize),
    Name(usize),
    Slider(usize, Part),
    Row(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

/// Zustand der Oberfläche (lebt im App-Zustand; GDI-Objekte nur solange das Flyout offen ist).
pub struct Ui {
    pub pal: Palette,
    dpi: u32,
    fonts: Option<Fonts>,
    edit_brush: HBRUSH,
    work: RECT,
    edge: Edge,
    drag: Option<(String, Part)>,
    hover: Option<Hit>,
    tracking: bool,
    wheel_acc: i32,
    range_mode: HashSet<String>,
    focus: Option<String>,
    editing: Option<(String, HWND)>,
}

impl Default for Ui {
    fn default() -> Self {
        Ui {
            pal: Palette::current(),
            dpi: 96,
            fonts: None,
            edit_brush: HBRUSH::default(),
            work: RECT::default(),
            edge: Edge::Bottom,
            drag: None,
            hover: None,
            tracking: false,
            wheel_acc: 0,
            range_mode: HashSet::new(),
            focus: None,
            editing: None,
        }
    }
}

impl Ui {
    /// Wird gerade ein Regler gezogen?
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn s(&self, v: i32) -> i32 {
        scale(v, self.dpi)
    }

    pub fn recreate_brush(&mut self) {
        unsafe {
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
                self.edit_brush = CreateSolidBrush(self.pal.edit_bg);
            }
        }
    }

    fn create_gdi(&mut self) {
        self.free_gdi();
        self.fonts = Some(Fonts::new(self.dpi));
        self.edit_brush = unsafe { CreateSolidBrush(self.pal.edit_bg) };
    }

    fn free_gdi(&mut self) {
        self.fonts = None;
        if !self.edit_brush.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.edit_brush.into());
            }
            self.edit_brush = HBRUSH::default();
        }
    }
}

/// Ein waagerechter Regler.
#[derive(Clone, Copy)]
struct Track {
    x0: i32,
    x1: i32,
    cy: i32,
    hit: RECT,
}

impl Track {
    fn x_of(&self, v: u32) -> i32 {
        self.x0 + ((self.x1 - self.x0) as i64 * v.min(100) as i64 / 100) as i32
    }

    fn v_of(&self, x: i32) -> u32 {
        let span = (self.x1 - self.x0).max(1) as f64;
        (((x - self.x0) as f64 * 100.0 / span).round()).clamp(0.0, 100.0) as u32
    }
}

struct Row {
    mon: usize,
    area: RECT,
    name: RECT,
    link: RECT,
    range: RECT,
    bright: Track,
    contrast: Option<Track>,
}

fn contains(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

/// Berechnet die Zeilen und die Fensterhöhe.
fn layout(a: &App) -> (Vec<Row>, i32, i32) {
    let ui = &a.ui;
    let s = |v| ui.s(v);
    let w = s(WIDTH);
    let mut y = s(PAD) - s(4);
    let mut rows = Vec::new();
    for i in a.visible() {
        let top = y;
        let name = rect(s(PAD), y, w - s(PAD) - 2 * s(ICON) - s(6), y + s(NAME_H));
        let range = rect(w - s(PAD) - s(ICON), y, w - s(PAD), y + s(NAME_H));
        let link = rect(
            range.left - s(ICON) - s(2),
            y,
            range.left - s(2),
            y + s(NAME_H),
        );
        y += s(NAME_H);
        let x0 = s(PAD) + s(GLYPH_W) + s(6);
        let x1 = w - s(PAD) - s(VALUE_W) - s(14);
        let bright = Track {
            x0,
            x1,
            cy: y + s(SLIDER_H) / 2,
            hit: rect(s(PAD), y, w - s(PAD), y + s(SLIDER_H)),
        };
        y += s(SLIDER_H);
        let contrast = (a.cfg.show_contrast && a.monitors[i].contrast.is_some()).then(|| {
            let t = Track {
                x0,
                x1,
                cy: y + s(CONTRAST_H) / 2,
                hit: rect(s(PAD), y, w - s(PAD), y + s(CONTRAST_H)),
            };
            y += s(CONTRAST_H);
            t
        });
        rows.push(Row {
            mon: i,
            area: rect(0, top, w, y),
            name,
            link,
            range,
            bright,
            contrast,
        });
        y += s(ROW_GAP);
    }
    let h = if rows.is_empty() {
        s(84)
    } else {
        y - s(ROW_GAP) + s(PAD) - s(2)
    };
    (rows, w, h)
}

fn hit_test(a: &App, rows: &[Row], p: POINT) -> Option<Hit> {
    let ui = &a.ui;
    for r in rows {
        if !contains(&r.area, p) {
            continue;
        }
        if contains(&r.link, p) {
            return Some(Hit::Link(r.mon));
        }
        if contains(&r.range, p) {
            return Some(Hit::Range(r.mon));
        }
        if contains(&r.name, p) {
            return Some(Hit::Name(r.mon));
        }
        if contains(&r.bright.hit, p) {
            if ui.range_mode.contains(&a.monitors[r.mon].id) && p.y >= r.bright.cy - ui.s(2) {
                let range = a.range(r.mon);
                let (xmin, xmax) = (r.bright.x_of(range.min), r.bright.x_of(range.max));
                let (dmin, dmax) = ((p.x - xmin).abs(), (p.x - xmax).abs());
                let grab = ui.s(9);
                if dmin <= grab || dmax <= grab {
                    let part = if dmin < dmax || (dmin == dmax && p.x < xmin) {
                        Part::RangeMin
                    } else {
                        Part::RangeMax
                    };
                    return Some(Hit::Slider(r.mon, part));
                }
            }
            return Some(Hit::Slider(r.mon, Part::Brightness));
        }
        if let Some(t) = &r.contrast {
            if contains(&t.hit, p) {
                return Some(Hit::Slider(r.mon, Part::Contrast));
            }
        }
        return Some(Hit::Row(r.mon));
    }
    None
}

fn track_of(rows: &[Row], mon: usize, part: Part) -> Option<Track> {
    let r = rows.iter().find(|r| r.mon == mon)?;
    match part {
        Part::Contrast => r.contrast,
        _ => Some(r.bright),
    }
}

/// Wert eines Reglers übernehmen.
fn apply(a: &mut App, mon: usize, part: Part, v: u32) {
    match part {
        Part::Brightness => a.set_brightness(mon, v),
        Part::Contrast => a.set_contrast(mon, v),
        Part::RangeMin => {
            let r = a.range(mon);
            a.set_range(mon, Range::new(v.min(r.max), r.max));
        }
        Part::RangeMax => {
            let r = a.range(mon);
            a.set_range(mon, Range::new(r.min, v.max(r.min)));
        }
    }
}

// ───────────────────────────── Zeichnen ─────────────────────────────

struct Painter {
    dc: HDC,
}

impl Painter {
    fn fill(&self, r: RECT, c: COLORREF) {
        unsafe {
            let b = CreateSolidBrush(c);
            FillRect(self.dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }

    fn round(&self, r: RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
        unsafe {
            let brush = CreateSolidBrush(fill);
            let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(fill));
            let ob = SelectObject(self.dc, brush.into());
            let op = SelectObject(self.dc, pen.into());
            let _ = RoundRect(self.dc, r.left, r.top, r.right, r.bottom, radius, radius);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
        }
    }

    /// Umriss-Formen mit dem Stift `c`/`width`, ohne Füllung.
    fn with_pen(&self, c: COLORREF, width: i32, f: impl FnOnce(HDC)) {
        unsafe {
            let pen = CreatePen(PS_SOLID, width.max(1), c);
            let op = SelectObject(self.dc, pen.into());
            let ob = SelectObject(self.dc, GetStockObject(NULL_BRUSH));
            f(self.dc);
            SelectObject(self.dc, op);
            SelectObject(self.dc, ob);
            let _ = DeleteObject(pen.into());
        }
    }

    fn line(&self, x0: i32, y0: i32, x1: i32, y1: i32, c: COLORREF, width: i32) {
        self.with_pen(c, width, |dc| unsafe {
            let _ = MoveToEx(dc, x0, y0, None);
            let _ = LineTo(dc, x1, y1);
        });
    }

    fn polygon(&self, pts: &[POINT], c: COLORREF) {
        unsafe {
            let brush = CreateSolidBrush(c);
            let pen = CreatePen(PS_SOLID, 1, c);
            let ob = SelectObject(self.dc, brush.into());
            let op = SelectObject(self.dc, pen.into());
            let _ = Polygon(self.dc, pts);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
        }
    }

    fn text(&self, s: &str, mut r: RECT, font: HFONT, c: COLORREF, flags: DRAW_TEXT_FORMAT) {
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let of = SelectObject(self.dc, font.into());
            SetTextColor(self.dc, c);
            DrawTextW(
                self.dc,
                &mut buf,
                &mut r,
                flags | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(self.dc, of);
        }
    }
}

/// Ketten-Symbol: geschlossen (gekoppelt) oder offen.
fn draw_link(p: &Painter, ui: &Ui, r: RECT, linked: bool, c: COLORREF) {
    let s = |v| ui.s(v);
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let pw = s(2).max(1);
    let gap = if linked { 0 } else { s(2) };
    p.with_pen(c, pw, |dc| unsafe {
        let _ = RoundRect(
            dc,
            cx - s(8) - gap,
            cy - s(4),
            cx + s(1) - gap,
            cy + s(4),
            s(7),
            s(7),
        );
        let _ = RoundRect(
            dc,
            cx - s(1) + gap,
            cy - s(4),
            cx + s(8) + gap,
            cy + s(4),
            s(7),
            s(7),
        );
    });
    if linked {
        p.line(cx - s(3), cy, cx + s(3), cy, c, pw);
    }
}

/// Bereichs-Symbol: |↔|
fn draw_range_icon(p: &Painter, ui: &Ui, r: RECT, c: COLORREF) {
    let s = |v| ui.s(v);
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let pw = s(2).max(1);
    p.line(cx - s(7), cy - s(5), cx - s(7), cy + s(5), c, pw);
    p.line(cx + s(7), cy - s(5), cx + s(7), cy + s(5), c, pw);
    p.line(cx - s(4), cy, cx + s(4), cy, c, pw.max(1) / 2 + 1);
    p.polygon(
        &[
            POINT {
                x: cx - s(5),
                y: cy,
            },
            POINT {
                x: cx - s(2),
                y: cy - s(3),
            },
            POINT {
                x: cx - s(2),
                y: cy + s(3),
            },
        ],
        c,
    );
    p.polygon(
        &[
            POINT {
                x: cx + s(5),
                y: cy,
            },
            POINT {
                x: cx + s(2),
                y: cy - s(3),
            },
            POINT {
                x: cx + s(2),
                y: cy + s(3),
            },
        ],
        c,
    );
}

fn draw_sun(p: &Painter, ui: &Ui, cx: i32, cy: i32, c: COLORREF) {
    let s = |v| ui.s(v);
    p.round(
        rect(cx - s(3), cy - s(3), cx + s(4), cy + s(4)),
        s(7),
        c,
        None,
    );
    for k in 0..8 {
        let a = k as f64 * std::f64::consts::FRAC_PI_4;
        let (dx, dy) = (a.cos(), a.sin());
        let (r0, r1) = (s(6) as f64, s(8) as f64);
        p.line(
            cx + (dx * r0).round() as i32,
            cy + (dy * r0).round() as i32,
            cx + (dx * r1).round() as i32,
            cy + (dy * r1).round() as i32,
            c,
            1,
        );
    }
}

fn draw_contrast_glyph(p: &Painter, ui: &Ui, cx: i32, cy: i32, c: COLORREF) {
    let s = |v| ui.s(v);
    let (l, t, r, b) = (cx - s(6), cy - s(6), cx + s(6), cy + s(6));
    p.with_pen(c, 1, |dc| unsafe {
        let _ = Ellipse(dc, l, t, r, b);
    });
    unsafe {
        let brush = CreateSolidBrush(c);
        let pen = CreatePen(PS_SOLID, 1, c);
        let ob = SelectObject(p.dc, brush.into());
        let op = SelectObject(p.dc, pen.into());
        // Linke Hälfte gefüllt (gegen den Uhrzeigersinn von oben nach unten).
        let _ = Pie(p.dc, l, t, r, b, cx, t, cx, b);
        SelectObject(p.dc, ob);
        SelectObject(p.dc, op);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_slider(
    p: &Painter,
    ui: &Ui,
    t: &Track,
    v: u32,
    range: Option<Range>,
    show_handles: bool,
    small: bool,
) {
    let s = |x| ui.s(x);
    let pal = &ui.pal;
    let th = s(4).max(2);
    let (top, bot) = (t.cy - th / 2, t.cy - th / 2 + th);
    p.round(rect(t.x0, top, t.x1, bot), th, pal.track_dim, None);
    let r = range.unwrap_or_default();
    p.round(
        rect(t.x_of(r.min), top, t.x_of(r.max), bot),
        th,
        pal.track,
        None,
    );
    let xv = t.x_of(v);
    p.round(
        rect(t.x0, top, xv.max(t.x0 + th), bot),
        th,
        pal.accent,
        None,
    );
    if show_handles {
        for x in [t.x_of(r.min), t.x_of(r.max)] {
            p.polygon(
                &[
                    POINT { x, y: t.cy + s(5) },
                    POINT {
                        x: x - s(6),
                        y: t.cy + s(13),
                    },
                    POINT {
                        x: x + s(6),
                        y: t.cy + s(13),
                    },
                ],
                pal.text,
            );
        }
    }
    let (tw, tht) = if small { (s(8), s(16)) } else { (s(10), s(22)) };
    p.round(
        rect(
            xv - tw / 2,
            t.cy - tht / 2,
            xv - tw / 2 + tw,
            t.cy - tht / 2 + tht,
        ),
        s(5),
        pal.accent,
        Some(pal.thumb_border),
    );
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w.max(1), h.max(1));
        let old = SelectObject(mem, bmp.into());
        SetBkMode(mem, TRANSPARENT);

        with_app(|a| draw(a, &Painter { dc: mem }, rc));

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn draw(a: &App, p: &Painter, rc: RECT) {
    let ui = &a.ui;
    let pal = &ui.pal;
    let Some(fonts) = ui.fonts.as_ref() else {
        return;
    };
    let s = |v| ui.s(v);
    p.fill(rc, pal.bg);
    let (rows, w, _) = layout(a);

    if rows.is_empty() {
        let msg = if a.monitors.is_empty() {
            "Suche Bildschirme …"
        } else {
            "Keine steuerbaren Bildschirme gefunden."
        };
        p.text(
            msg,
            rect(s(PAD), s(14), w - s(PAD), s(42)),
            fonts.name,
            pal.text,
            DT_LEFT | DT_VCENTER,
        );
        p.text(
            "Externe Monitore: DDC/CI im Monitormenü aktivieren.",
            rect(s(PAD), s(42), w - s(PAD), s(66)),
            fonts.small,
            pal.dim,
            DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
        );
        return;
    }

    for r in &rows {
        let m = &a.monitors[r.mon];
        let editing = ui.editing.as_ref().is_some_and(|(id, _)| *id == m.id);
        if !editing {
            p.text(
                &a.name(r.mon),
                r.name,
                fonts.name,
                pal.text,
                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
            );
        }

        let linked = a.linked(r.mon);
        let range = a.range(r.mon);
        let range_mode = ui.range_mode.contains(&m.id);
        for (hit, icon_rect) in [(Hit::Link(r.mon), r.link), (Hit::Range(r.mon), r.range)] {
            if ui.hover == Some(hit) {
                let ir = rect(
                    icon_rect.left + s(2),
                    icon_rect.top + s(1),
                    icon_rect.right - s(2),
                    icon_rect.bottom - s(1),
                );
                p.round(ir, s(8), pal.hover, None);
            }
        }
        draw_link(
            p,
            ui,
            r.link,
            linked,
            if linked { pal.accent } else { pal.dim },
        );
        let range_color = if range_mode {
            pal.accent
        } else if range != Range::default() {
            pal.text
        } else {
            pal.dim
        };
        draw_range_icon(p, ui, r.range, range_color);

        // Helligkeit
        draw_sun(p, ui, s(PAD) + s(GLYPH_W) / 2 - s(2), r.bright.cy, pal.dim);
        draw_slider(
            p,
            ui,
            &r.bright,
            m.brightness,
            Some(range),
            range_mode,
            false,
        );
        let value_rect = |t: &Track| rect(t.x1 + s(10), t.cy - s(12), w - s(PAD), t.cy + s(12));
        let (label, color) = match &ui.drag {
            Some((id, Part::RangeMin)) if *id == m.id => (range.min, pal.accent),
            Some((id, Part::RangeMax)) if *id == m.id => (range.max, pal.accent),
            _ => (m.brightness, pal.text),
        };
        p.text(
            &label.to_string(),
            value_rect(&r.bright),
            fonts.value,
            color,
            DT_RIGHT | DT_VCENTER,
        );

        // Kontrast
        if let (Some(t), Some(c)) = (&r.contrast, m.contrast) {
            draw_contrast_glyph(p, ui, s(PAD) + s(GLYPH_W) / 2 - s(2), t.cy, pal.dim);
            draw_slider(p, ui, t, c, None, false, true);
            p.text(
                &c.to_string(),
                value_rect(t),
                fonts.small,
                pal.dim,
                DT_RIGHT | DT_VCENTER,
            );
        }
    }
}

// ───────────────────────────── Fenster ─────────────────────────────

pub fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS | CS_DROPSHADOW,
            lpfnWndProc: Some(proc),
            hInstance: hinstance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Position des Flyouts im Arbeitsbereich (Windows-11-typisch an der Taskleisten-Ecke).
fn place(ui: &Ui, w: i32, h: i32) -> (i32, i32) {
    let m = ui.s(12);
    let wk = ui.work;
    let (x, y) = match ui.edge {
        Edge::Bottom | Edge::Right => (wk.right - w - m, wk.bottom - h - m),
        Edge::Top => (wk.right - w - m, wk.top + m),
        Edge::Left => (wk.left + m, wk.bottom - h - m),
    };
    (
        x.max(wk.left).min(wk.right - w),
        y.max(wk.top).min((wk.bottom - h).max(wk.top)),
    )
}

/// Öffnet das Flyout am Tray (nicht aufrufen, während der App-Zustand ausgeliehen ist).
pub fn open() {
    unsafe {
        let tray_rect = with_app(|a| a.tray.as_ref().and_then(|t| t.rect())).flatten();
        let anchor = match tray_rect {
            Some(r) => POINT {
                x: (r.left + r.right) / 2,
                y: (r.top + r.bottom) / 2,
            },
            None => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                p
            }
        };
        let hmon = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(hmon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let (wk, mo) = (mi.rcWork, mi.rcMonitor);
        let edge = if wk.bottom < mo.bottom {
            Edge::Bottom
        } else if wk.top > mo.top {
            Edge::Top
        } else if wk.left > mo.left {
            Edge::Left
        } else if wk.right < mo.right {
            Edge::Right
        } else {
            Edge::Bottom
        };

        let Some((x, y, w, h)) = with_app(|a| {
            a.ui.dpi = dx.max(96);
            a.ui.work = wk;
            a.ui.edge = edge;
            a.ui.pal = Palette::current();
            a.ui.drag = None;
            a.ui.hover = None;
            a.ui.tracking = false;
            a.ui.wheel_acc = 0;
            let (_, w, h) = layout(a);
            let (x, y) = place(&a.ui, w, h);
            (x, y, w, h)
        }) else {
            return;
        };

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Displaxy"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinstance()),
            None,
        ) else {
            return;
        };
        let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border = with_app(|a| {
            a.flyout = Some(hwnd);
            a.ui.create_gdi();
            a.refresh_values();
            a.ui.pal.border
        })
        .unwrap_or_default();
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<COLORREF>() as u32,
        );
        set_efficiency_mode(false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Größe/Position nach Änderungen neu setzen.
fn relayout(hwnd: HWND) {
    let Some((x, y, w, h)) = with_app(|a| {
        let (_, w, h) = layout(a);
        let (x, y) = place(&a.ui, w, h);
        (x, y, w, h)
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn point(lp: LPARAM) -> POINT {
    POINT {
        x: loword_i(lp.0),
        y: hiword_i(lp.0),
    }
}

/// Folgeaktionen, die außerhalb des App-Zustands ausgeführt werden müssen
/// (sie lösen synchron weitere Fenster-Nachrichten aus).
enum Fx {
    None,
    Capture,
    Release,
    Close,
    FocusSelf,
    Rename(String),
    Menu(String, POINT),
}

fn run_fx(hwnd: HWND, fx: Fx) {
    unsafe {
        match fx {
            Fx::None => {}
            Fx::Capture => {
                SetCapture(hwnd);
            }
            Fx::Release => {
                let _ = ReleaseCapture();
            }
            Fx::Close => {
                let _ = DestroyWindow(hwnd);
            }
            Fx::FocusSelf => {
                let _ = SetFocus(Some(hwnd));
            }
            Fx::Rename(id) => start_rename(hwnd, &id),
            Fx::Menu(id, pt) => row_menu(hwnd, &id, pt),
        }
    }
}

fn on_button_down(a: &mut App, p: POINT, double: bool) -> Fx {
    if a.ui.editing.is_some() {
        // Klick neben das Eingabefeld übernimmt den neuen Namen (über WM_KILLFOCUS).
        return Fx::FocusSelf;
    }
    let (rows, _, _) = layout(a);
    let Some(hit) = hit_test(a, &rows, p) else {
        return Fx::None;
    };
    match hit {
        Hit::Link(m) => {
            a.toggle_link(m);
            Fx::None
        }
        Hit::Range(m) => {
            let id = a.monitors[m].id.clone();
            if !a.ui.range_mode.remove(&id) {
                a.ui.range_mode.insert(id);
            }
            a.invalidate();
            Fx::None
        }
        Hit::Name(m) | Hit::Row(m) => {
            a.ui.focus = Some(a.monitors[m].id.clone());
            if double && matches!(hit, Hit::Name(_)) {
                Fx::Rename(a.monitors[m].id.clone())
            } else {
                Fx::None
            }
        }
        Hit::Slider(m, part) => {
            let id = a.monitors[m].id.clone();
            a.ui.focus = Some(id.clone());
            a.ui.drag = Some((id, part));
            if let Some(t) = track_of(&rows, m, part) {
                apply(a, m, part, t.v_of(p.x));
            }
            a.invalidate();
            Fx::Capture
        }
    }
}

fn on_mouse_move(a: &mut App, hwnd: HWND, p: POINT) {
    let (rows, _, _) = layout(a);
    if let Some((id, part)) = a.ui.drag.clone() {
        if let Some(m) = a.index_of(&id) {
            if let Some(t) = track_of(&rows, m, part) {
                apply(a, m, part, t.v_of(p.x));
            }
        }
        return;
    }
    let hit = hit_test(a, &rows, p).filter(|h| matches!(h, Hit::Link(_) | Hit::Range(_)));
    if hit != a.ui.hover {
        a.ui.hover = hit;
        a.invalidate();
    }
    if !a.ui.tracking {
        a.ui.tracking = true;
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
    }
}

fn on_wheel(a: &mut App, p: POINT, delta: i32, shift: bool) {
    let (rows, _, _) = layout(a);
    let Some(row) = rows.iter().find(|r| contains(&r.area, p)) else {
        return;
    };
    let part = match &row.contrast {
        Some(t) if contains(&t.hit, p) => Part::Contrast,
        _ => Part::Brightness,
    };
    a.ui.wheel_acc += delta;
    let notches = a.ui.wheel_acc / WHEEL_DELTA as i32;
    if notches == 0 {
        return;
    }
    a.ui.wheel_acc -= notches * WHEEL_DELTA as i32;
    step(a, row.mon, part, notches * if shift { 5 } else { 1 });
    a.schedule_save();
}

fn step(a: &mut App, mon: usize, part: Part, delta: i32) {
    let cur = match part {
        Part::Contrast => a.monitors[mon].contrast.unwrap_or(0),
        _ => a.monitors[mon].brightness,
    };
    let v = (cur as i32 + delta).clamp(0, 100) as u32;
    apply(a, mon, part, v);
}

fn on_key(a: &mut App, vk: u16) -> Fx {
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    let vis = a.visible();
    if vis.is_empty() {
        return if vk == VK_ESCAPE.0 {
            Fx::Close
        } else {
            Fx::None
        };
    }
    let pos =
        a.ui.focus
            .as_ref()
            .and_then(|id| vis.iter().position(|&i| a.monitors[i].id == *id))
            .unwrap_or(0);
    let mon = vis[pos];
    let small = if shift { 5 } else { 1 };
    match vk {
        k if k == VK_ESCAPE.0 => return Fx::Close,
        k if k == VK_TAB.0 => {
            let next = if shift {
                (pos + vis.len() - 1) % vis.len()
            } else {
                (pos + 1) % vis.len()
            };
            a.ui.focus = Some(a.monitors[vis[next]].id.clone());
        }
        k if k == VK_RIGHT.0 || k == VK_UP.0 => step(a, mon, Part::Brightness, small),
        k if k == VK_LEFT.0 || k == VK_DOWN.0 => step(a, mon, Part::Brightness, -small),
        k if k == VK_PRIOR.0 => step(a, mon, Part::Brightness, 10),
        k if k == VK_NEXT.0 => step(a, mon, Part::Brightness, -10),
        k if k == VK_HOME.0 => step(a, mon, Part::Brightness, -100),
        k if k == VK_END.0 => step(a, mon, Part::Brightness, 100),
        k if k == VK_RETURN.0 => return Fx::Rename(a.monitors[mon].id.clone()),
        _ => return Fx::None,
    }
    a.schedule_save();
    Fx::None
}

const MENU_RENAME: usize = 1;
const MENU_RESET_NAME: usize = 2;
const MENU_LINK: usize = 3;
const MENU_RANGE: usize = 4;
const MENU_RESET_RANGE: usize = 5;

fn row_menu(hwnd: HWND, id: &str, pt: POINT) {
    let Some(Some((linked, range_mode, custom, full))) = with_app(|a| {
        let i = a.index_of(id)?;
        let custom = a.cfg.monitors.get(id).is_some_and(|s| s.name.is_some());
        Some((
            a.linked(i),
            a.ui.range_mode.contains(id),
            custom,
            a.range(i) == Range::default(),
        ))
    }) else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let flag =
            |on: bool, f: MENU_ITEM_FLAGS| MF_STRING | if on { f } else { MENU_ITEM_FLAGS(0) };
        let _ = AppendMenuW(menu, MF_STRING, MENU_RENAME, w!("Umbenennen …"));
        let _ = AppendMenuW(
            menu,
            flag(!custom, MF_GRAYED),
            MENU_RESET_NAME,
            w!("Ursprünglichen Namen verwenden"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, flag(linked, MF_CHECKED), MENU_LINK, w!("Koppeln"));
        let _ = AppendMenuW(
            menu,
            flag(range_mode, MF_CHECKED),
            MENU_RANGE,
            w!("Bereich anpassen"),
        );
        let _ = AppendMenuW(
            menu,
            flag(full, MF_GRAYED),
            MENU_RESET_RANGE,
            w!("Bereich zurücksetzen (0–100)"),
        );
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match cmd.0 as usize {
            MENU_RENAME => start_rename(hwnd, id),
            MENU_RESET_NAME => {
                with_app(|a| a.rename(id, None));
            }
            MENU_LINK => {
                with_app(|a| a.index_of(id).map(|i| a.toggle_link(i)));
            }
            MENU_RANGE => {
                with_app(|a| {
                    if !a.ui.range_mode.remove(id) {
                        a.ui.range_mode.insert(id.to_owned());
                    }
                    a.invalidate();
                });
            }
            MENU_RESET_RANGE => {
                with_app(|a| a.index_of(id).map(|i| a.set_range(i, Range::default())));
            }
            _ => {}
        }
    }
}

// ───────────────────────────── Umbenennen ─────────────────────────────

fn start_rename(hwnd: HWND, id: &str) {
    let Some(Some((r, name, font))) = with_app(|a| {
        if a.ui.editing.is_some() {
            return None;
        }
        let i = a.index_of(id)?;
        let (rows, _, _) = layout(a);
        let row = rows.iter().find(|r| r.mon == i)?;
        let font = a.ui.fonts.as_ref()?.name;
        Some((row.name, a.name(i), font))
    }) else {
        return;
    };
    unsafe {
        let text = wide(&name);
        let pad = (r.bottom - r.top) / 6;
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(text.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            r.left - 2,
            r.top + pad,
            r.right - r.left,
            r.bottom - r.top - 2 * pad,
            Some(hwnd),
            None,
            Some(hinstance()),
            None,
        ) else {
            return;
        };
        SendMessageW(
            edit,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        with_app(|a| {
            a.ui.editing = Some((id.to_owned(), edit));
            a.invalidate();
        });
        let _ = SetFocus(Some(edit));
    }
}

fn window_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

fn finish_rename(commit: bool) {
    let Some(Some((id, edit))) = with_app(|a| a.ui.editing.take()) else {
        return;
    };
    if commit {
        let text = window_text(edit);
        with_app(|a| a.rename(&id, Some(text)));
    }
    unsafe {
        let _ = DestroyWindow(edit);
    }
    with_app(|a| a.invalidate());
}

extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        let parent = GetParent(hwnd).unwrap_or_default();
        match msg {
            WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 || wp.0 as u16 == VK_ESCAPE.0 => {
                let commit = wp.0 as u16 == VK_RETURN.0;
                let _ = PostMessageW(
                    Some(parent),
                    WM_APP_EDIT_DONE,
                    WPARAM(commit as usize),
                    LPARAM(0),
                );
                return LRESULT(0);
            }
            // Enter/Esc nicht als Zeichen verarbeiten (sonst Warnton).
            WM_CHAR if wp.0 == 0x0D || wp.0 == 0x1B => return LRESULT(0),
            WM_KILLFOCUS => {
                let _ = PostMessageW(Some(parent), WM_APP_EDIT_DONE, WPARAM(1), LPARAM(0));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

// ───────────────────────────── Fensterprozedur ─────────────────────────────

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                paint(hwnd);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let p = point(lp);
                let fx =
                    with_app(|a| on_button_down(a, p, msg == WM_LBUTTONDBLCLK)).unwrap_or(Fx::None);
                run_fx(hwnd, fx);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let p = point(lp);
                with_app(|a| on_mouse_move(a, hwnd, p));
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let dragging = with_app(|a| {
                    let d = a.ui.drag.take().is_some();
                    if d {
                        a.schedule_save();
                        a.invalidate();
                    }
                    d
                });
                if dragging == Some(true) {
                    run_fx(hwnd, Fx::Release);
                }
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                with_app(|a| {
                    if a.ui.drag.take().is_some() {
                        a.schedule_save();
                        a.invalidate();
                    }
                });
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                with_app(|a| {
                    a.ui.tracking = false;
                    if a.ui.hover.take().is_some() {
                        a.invalidate();
                    }
                });
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let p = point(lp);
                let id = with_app(|a| {
                    let (rows, _, _) = layout(a);
                    let r = rows.iter().find(|r| contains(&r.area, p))?;
                    Some(a.monitors[r.mon].id.clone())
                })
                .flatten();
                if let Some(id) = id {
                    let mut sp = p;
                    let _ = ClientToScreen(hwnd, &mut sp);
                    run_fx(hwnd, Fx::Menu(id, sp));
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let mut p = point(lp);
                let _ = ScreenToClient(hwnd, &mut p);
                let delta = hiword_i(wp.0 as isize);
                let shift = (wp.0 & 0x0004) != 0; // MK_SHIFT
                with_app(|a| on_wheel(a, p, delta, shift));
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let fx = with_app(|a| on_key(a, wp.0 as u16)).unwrap_or(Fx::None);
                run_fx(hwnd, fx);
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    let _ = PostMessageW(Some(hwnd), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            WM_APP_CLOSE => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_APP_RELAYOUT => {
                relayout(hwnd);
                return LRESULT(0);
            }
            WM_APP_EDIT_DONE => {
                finish_rename(wp.0 != 0);
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as *mut std::ffi::c_void);
                if let Some((pal, brush)) = with_app(|a| (a.ui.pal, a.ui.edit_brush)) {
                    SetTextColor(hdc, pal.text);
                    SetBkColor(hdc, pal.edit_bg);
                    return LRESULT(brush.0 as isize);
                }
            }
            WM_DPICHANGED => {
                let dpi = GetDpiForWindow(hwnd);
                with_app(|a| {
                    a.ui.dpi = dpi.max(96);
                    a.ui.create_gdi();
                });
                relayout(hwnd);
                return LRESULT(0);
            }
            WM_DESTROY => {
                // Laufende Umbenennung übernehmen.
                let editing = with_app(|a| a.ui.editing.take()).flatten();
                if let Some((id, edit)) = editing {
                    let text = window_text(edit);
                    with_app(|a| a.rename(&id, Some(text)));
                }
                with_app(|a| {
                    if a.flyout == Some(hwnd) {
                        a.flyout = None;
                    }
                    a.ui.drag = None;
                    a.ui.hover = None;
                    a.ui.free_gdi();
                    a.last_close = Some(std::time::Instant::now());
                    a.schedule_save();
                });
                set_efficiency_mode(true);
                trim_working_set();
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
