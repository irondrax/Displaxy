//! Zeichnen mit Kantenglättung über GDI+ (Bestandteil von Windows).
//!
//! GDI+ läuft nur, solange das Flyout offen ist (`Gdiplus`). Lässt es sich nicht starten,
//! zeichnet `Painter` dieselben Formen ungeglättet mit GDI.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;

/// Laufende GDI+-Sitzung; `Drop` beendet sie.
pub struct Gdiplus(usize);

impl Gdiplus {
    pub fn start() -> Option<Gdiplus> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0usize;
        let st = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
        (st == Ok).then_some(Gdiplus(token))
    }
}

impl Drop for Gdiplus {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.0) };
    }
}

fn argb(c: COLORREF) -> u32 {
    let v = c.0;
    0xFF00_0000 | (v & 0xFF) << 16 | (v & 0xFF00) | (v >> 16 & 0xFF)
}

fn px(v: f32) -> i32 {
    v.round() as i32
}

/// Rechteck mit Bruchteilen von Pixeln.
#[derive(Clone, Copy)]
pub struct RectF32 {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl RectF32 {
    /// Rechteck um einen Mittelpunkt.
    pub fn around(cx: f32, cy: f32, rx: f32, ry: f32) -> RectF32 {
        RectF32 {
            l: cx - rx,
            t: cy - ry,
            r: cx + rx,
            b: cy + ry,
        }
    }

    fn inset(self, d: f32) -> RectF32 {
        RectF32 {
            l: self.l + d,
            t: self.t + d,
            r: self.r - d,
            b: self.b - d,
        }
    }

    fn w(&self) -> f32 {
        self.r - self.l
    }

    fn h(&self) -> f32 {
        self.b - self.t
    }
}

impl From<RECT> for RectF32 {
    fn from(r: RECT) -> RectF32 {
        RectF32 {
            l: r.left as f32,
            t: r.top as f32,
            r: r.right as f32,
            b: r.bottom as f32,
        }
    }
}

pub struct Painter {
    dc: HDC,
    /// GDI+-Zeichenfläche; null = Rückfall auf GDI.
    g: *mut GpGraphics,
}

impl Drop for Painter {
    fn drop(&mut self) {
        if !self.g.is_null() {
            unsafe { GdipDeleteGraphics(self.g) };
        }
    }
}

impl Painter {
    /// `dc` muss den `Painter` überleben, ebenso die GDI+-Sitzung.
    pub fn new(dc: HDC, gdiplus: Option<&Gdiplus>) -> Painter {
        let mut g = std::ptr::null_mut();
        unsafe {
            if gdiplus.is_some() && GdipCreateFromHDC(dc, &mut g) == Ok {
                GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
                // Ganze Koordinaten liegen auf Pixelkanten → gerade Kanten bleiben scharf.
                GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
                GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
            } else {
                g = std::ptr::null_mut();
            }
        }
        Painter { dc, g }
    }

    pub fn fill(&self, r: RECT, c: COLORREF) {
        unsafe {
            let b = CreateSolidBrush(c);
            FillRect(self.dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }

    fn with_brush(&self, c: COLORREF, f: impl FnOnce(*mut GpBrush)) {
        let mut b: *mut GpSolidFill = std::ptr::null_mut();
        unsafe {
            if GdipCreateSolidFill(argb(c), &mut b) == Ok {
                f(b.cast());
                GdipDeleteBrush(b.cast());
            }
        }
    }

    fn with_pen(&self, c: COLORREF, width: f32, f: impl FnOnce(*mut GpPen)) {
        let mut p: *mut GpPen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(argb(c), width, UnitPixel, &mut p) == Ok {
                GdipSetPenLineCap197819(p, LineCapRound, LineCapRound, DashCapRound);
                GdipSetPenLineJoin(p, LineJoinRound);
                f(p);
                GdipDeletePen(p);
            }
        }
    }

    /// GDI-Rückfall: zeichnet `f` mit Füllung (oder ohne) und Stift.
    fn gdi(&self, fill: Option<COLORREF>, pen: COLORREF, width: i32, f: impl FnOnce(HDC)) {
        unsafe {
            let brush = fill.map(|c| CreateSolidBrush(c));
            let pen = CreatePen(PS_SOLID, width.max(1), pen);
            let ob = match brush {
                Some(b) => SelectObject(self.dc, b.into()),
                None => SelectObject(self.dc, GetStockObject(NULL_BRUSH)),
            };
            let op = SelectObject(self.dc, pen.into());
            f(self.dc);
            SelectObject(self.dc, ob);
            SelectObject(self.dc, op);
            if let Some(b) = brush {
                let _ = DeleteObject(b.into());
            }
            let _ = DeleteObject(pen.into());
        }
    }

    /// Abgerundetes Rechteck als Pfad; `d` ist der Durchmesser der Ecken.
    fn with_path(r: RectF32, d: f32, f: impl FnOnce(*mut GpPath)) {
        let (w, h) = (r.w(), r.h());
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let d = d.min(w).min(h);
        let mut p: *mut GpPath = std::ptr::null_mut();
        unsafe {
            if GdipCreatePath(FillModeAlternate, &mut p) != Ok {
                return;
            }
            GdipAddPathArc(p, r.l, r.t, d, d, 180.0, 90.0);
            GdipAddPathArc(p, r.r - d, r.t, d, d, 270.0, 90.0);
            GdipAddPathArc(p, r.r - d, r.b - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p, r.l, r.b - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p);
            f(p);
            GdipDeletePath(p);
        }
    }

    /// Gefülltes, abgerundetes Rechteck; `border` = Farbe und Stärke des Rands (innen liegend).
    pub fn round(
        &self,
        r: impl Into<RectF32>,
        d: f32,
        fill: COLORREF,
        border: Option<(COLORREF, f32)>,
    ) {
        let r = r.into();
        if self.g.is_null() {
            let (pen, w) = border.unwrap_or((fill, 1.0));
            self.gdi(Some(fill), pen, px(w), |dc| unsafe {
                let _ = RoundRect(dc, px(r.l), px(r.t), px(r.r), px(r.b), px(d), px(d));
            });
            return;
        }
        // Mit Rand: außen die Randfarbe, innen die Füllung – ohne durchscheinende Kanten.
        let outer = border.map_or(fill, |b| b.0);
        Self::with_path(r, d, |p| {
            self.with_brush(outer, |b| unsafe {
                GdipFillPath(self.g, b, p);
            });
        });
        if let Some((_, w)) = border {
            Self::with_path(r.inset(w), (d - 2.0 * w).max(1.0), |p| {
                self.with_brush(fill, |b| unsafe {
                    GdipFillPath(self.g, b, p);
                });
            });
        }
    }

    /// Umriss eines abgerundeten Rechtecks (Strichmitte auf `r`).
    pub fn round_outline(&self, r: RectF32, d: f32, c: COLORREF, width: f32) {
        if self.g.is_null() {
            self.gdi(None, c, px(width), |dc| unsafe {
                let _ = RoundRect(dc, px(r.l), px(r.t), px(r.r), px(r.b), px(d), px(d));
            });
            return;
        }
        Self::with_path(r, d, |p| {
            self.with_pen(c, width, |pen| unsafe {
                GdipDrawPath(self.g, pen, p);
            });
        });
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: COLORREF, width: f32) {
        if self.g.is_null() {
            self.gdi(None, c, px(width), |dc| unsafe {
                let _ = MoveToEx(dc, px(x0), px(y0), None);
                let _ = LineTo(dc, px(x1), px(y1));
            });
            return;
        }
        self.with_pen(c, width, |pen| unsafe {
            GdipDrawLine(self.g, pen, x0, y0, x1, y1);
        });
    }

    pub fn polygon(&self, pts: &[(f32, f32)], c: COLORREF) {
        if self.g.is_null() {
            let pts: Vec<POINT> = pts
                .iter()
                .map(|&(x, y)| POINT { x: px(x), y: px(y) })
                .collect();
            self.gdi(Some(c), c, 1, |dc| unsafe {
                let _ = Polygon(dc, &pts);
            });
            return;
        }
        let pts: Vec<PointF> = pts.iter().map(|&(x, y)| PointF { X: x, Y: y }).collect();
        self.with_brush(c, |b| unsafe {
            GdipFillPolygon(self.g, b, pts.as_ptr(), pts.len() as i32, FillModeAlternate);
        });
    }

    /// Kreis, dessen linke Hälfte gefüllt ist (Kontrast-Symbol).
    pub fn half_circle(&self, cx: f32, cy: f32, radius: f32, c: COLORREF, width: f32) {
        let r = RectF32::around(cx, cy, radius, radius);
        if self.g.is_null() {
            let (l, t, rr, b) = (px(r.l), px(r.t), px(r.r), px(r.b));
            self.gdi(None, c, px(width), |dc| unsafe {
                let _ = Ellipse(dc, l, t, rr, b);
            });
            self.gdi(Some(c), c, 1, |dc| unsafe {
                let _ = Pie(dc, l, t, rr, b, px(cx), t, px(cx), b);
            });
            return;
        }
        self.with_pen(c, width, |pen| unsafe {
            GdipDrawEllipse(self.g, pen, r.l, r.t, r.w(), r.h());
        });
        self.with_brush(c, |b| unsafe {
            GdipFillPie(self.g, b, r.l, r.t, r.w(), r.h(), 90.0, 180.0);
        });
    }

    /// Einzeiliger Text, senkrecht mittig, zu lang → „…“.
    pub fn text(&self, s: &str, mut r: RECT, font: HFONT, c: COLORREF, right: bool) {
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let of = SelectObject(self.dc, font.into());
            if !self.text_smooth(&buf, r, c, right) {
                SetTextColor(self.dc, c);
                let align = if right { DT_RIGHT } else { DT_LEFT };
                DrawTextW(
                    self.dc,
                    &mut buf,
                    &mut r,
                    align | DT_VCENTER | DT_END_ELLIPSIS | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            SelectObject(self.dc, of);
        }
    }

    /// Text mit der im DC gewählten Schrift über GDI+; `false`, wenn das nicht geht.
    unsafe fn text_smooth(&self, s: &[u16], r: RECT, c: COLORREF, right: bool) -> bool {
        if self.g.is_null() {
            return false;
        }
        let mut font: *mut GpFont = std::ptr::null_mut();
        if GdipCreateFontFromDC(self.dc, &mut font) != Ok {
            return false;
        }
        let mut generic: *mut GpStringFormat = std::ptr::null_mut();
        let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
        let mut done = false;
        // Die Vorlage gehört GDI+ → nur die Kopie verändern und freigeben.
        if GdipStringFormatGetGenericTypographic(&mut generic) == Ok
            && GdipCloneStringFormat(generic, &mut fmt) == Ok
        {
            let flags = StringFormatFlagsNoWrap.0 | StringFormatFlagsNoClip.0;
            GdipSetStringFormatFlags(fmt, flags);
            GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter);
            GdipSetStringFormatLineAlign(fmt, StringAlignmentCenter);
            if right {
                GdipSetStringFormatAlign(fmt, StringAlignmentFar);
            }
            let area = RectF {
                X: r.left as f32,
                Y: r.top as f32,
                Width: (r.right - r.left) as f32,
                Height: (r.bottom - r.top) as f32,
            };
            self.with_brush(c, |b| {
                let text = PCWSTR(s.as_ptr());
                done = GdipDrawString(self.g, text, s.len() as i32, font, &area, fmt, b) == Ok;
            });
            GdipDeleteStringFormat(fmt);
        }
        GdipDeleteFont(font);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
    };

    /// Zeichnet weiß auf schwarz und liefert die Anzahl der Zwischentöne.
    fn soft_pixels(f: impl FnOnce(&Painter)) -> usize {
        const N: i32 = 64;
        let gp = Gdiplus::start().expect("GDI+");
        unsafe {
            let dc = CreateCompatibleDC(None);
            let screen = GetDC(None);
            let bmp = CreateCompatibleBitmap(screen, N, N);
            ReleaseDC(None, screen);
            let old = SelectObject(dc, bmp.into());
            {
                let p = Painter::new(dc, Some(&gp));
                assert!(!p.g.is_null());
                let r = RECT {
                    left: 0,
                    top: 0,
                    right: N,
                    bottom: N,
                };
                p.fill(r, COLORREF(0));
                f(&p);
            }
            let mut soft = 0;
            for y in 0..N {
                for x in 0..N {
                    let g = GetPixel(dc, x, y).0 >> 8 & 0xFF;
                    soft += usize::from(g > 0x10 && g < 0xF0);
                }
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            soft
        }
    }

    const WHITE: COLORREF = COLORREF(0xFFFFFF);

    #[test]
    #[cfg_attr(target_env = "gnu", ignore = "Wine glättet GDI+ nicht")]
    fn shapes_and_text_are_antialiased() {
        let area = RectF32::around(32.0, 32.0, 20.0, 20.0);
        assert!(soft_pixels(|p| p.round(area, 40.0, WHITE, None)) > 20);
        assert!(soft_pixels(|p| p.line(5.0, 8.0, 60.0, 50.0, WHITE, 2.0)) > 20);
        // Gerade Kanten auf ganzen Pixeln bleiben scharf (nur die Ecken sind weich).
        assert!(soft_pixels(|p| p.round(area, 4.0, WHITE, None)) <= 16);
        let text = |p: &Painter| unsafe {
            let font = CreateFontW(
                -20,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32,
                windows::core::w!("Segoe UI"),
            );
            let r = RECT {
                left: 0,
                top: 10,
                right: 64,
                bottom: 50,
            };
            p.text("Sos", r, font, WHITE, false);
            let _ = DeleteObject(font.into());
        };
        assert!(soft_pixels(text) > 20);
    }

    #[test]
    fn repeated_use_leaks_no_objects() {
        let count = || unsafe {
            GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS)
                + GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS)
        };
        let run = || {
            soft_pixels(|p| {
                let area = RectF32::around(32.0, 32.0, 20.0, 20.0);
                p.round(area, 9.0, WHITE, Some((COLORREF(0), 1.0)));
                p.half_circle(32.0, 32.0, 9.0, WHITE, 1.0);
            });
        };
        run();
        let before = count();
        (0..50).for_each(|_| run());
        // Andere Tests laufen parallel → kleiner Spielraum.
        assert!(count() <= before + 10);
    }
}
