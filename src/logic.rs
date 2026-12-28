//! Plattformunabhängige Logik: Bereichs-Abbildung, Koppel-Gruppe und Echo-Filter.
//!
//! Die Koppel-Gruppe hat einen gemeinsamen Gruppenwert `g` im Bereich 0..=100.
//! Jeder gekoppelte Monitor mit Bereich `[min, max]` bekommt `min + g * (max - min) / 100`.

use std::time::{Duration, Instant};

/// Größter Helligkeits-/Kontrastwert in Prozent.
pub const MAX: u32 = 100;

/// Einstellbarer Bereich eines Monitors (in Prozent, `min <= max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub min: u32,
    pub max: u32,
}

impl Default for Range {
    fn default() -> Self {
        Range { min: 0, max: MAX }
    }
}

impl Range {
    /// Erzeugt einen gültigen Bereich (Werte werden geklemmt und ggf. vertauscht).
    pub fn new(a: u32, b: u32) -> Self {
        let a = a.min(MAX);
        let b = b.min(MAX);
        if a <= b {
            Range { min: a, max: b }
        } else {
            Range { min: b, max: a }
        }
    }

    /// Klemmt einen Wert in den Bereich.
    pub fn clamp(self, v: u32) -> u32 {
        v.clamp(self.min, self.max)
    }

    /// Gruppenwert (0..=100) → Monitorwert innerhalb des Bereichs.
    pub fn value_at(self, g: f64) -> u32 {
        let g = g.clamp(0.0, MAX as f64);
        let span = (self.max - self.min) as f64;
        let v = self.min as f64 + g * span / MAX as f64;
        self.clamp(v.round() as u32)
    }

    /// Monitorwert → Gruppenwert (0..=100). Werte außerhalb des Bereichs werden geklemmt.
    pub fn group_of(self, v: u32) -> f64 {
        let v = self.clamp(v);
        if self.max == self.min {
            // Ohne Spielraum lässt sich kein Gruppenwert ableiten – Mitte annehmen.
            return MAX as f64 / 2.0;
        }
        (v - self.min) as f64 * MAX as f64 / (self.max - self.min) as f64
    }
}

/// Rohwert eines Monitors (0..=raw_max) → Prozent.
/// Deckkraft der Software-Abdunklung: 100 % → 0, 0 % → 85 %, damit der Bildschirm nie
/// ganz schwarz wird.
pub fn dim_alpha(percent: u32) -> u8 {
    const DARKEST: u32 = 217; // 85 % von 255
    ((MAX - percent.min(MAX)) * DARKEST / MAX) as u8
}

/// Zusätzliche Software-Abdunklung (in Prozent Helligkeit) zu einer Beleuchtung, die selbst
/// nicht dunkel genug wird: obere Reglerhälfte keine, darunter gleichmäßig zunehmend.
pub fn assist_dim(percent: u32) -> u32 {
    (percent * 2).min(MAX)
}

pub fn raw_to_percent(raw: u32, raw_max: u32) -> u32 {
    if raw_max == 0 {
        return 0;
    }
    let raw = raw.min(raw_max) as u64;
    ((raw * MAX as u64 + raw_max as u64 / 2) / raw_max as u64) as u32
}

/// Prozent → Rohwert eines Monitors (0..=raw_max).
pub fn percent_to_raw(percent: u32, raw_max: u32) -> u32 {
    let p = percent.min(MAX) as u64;
    ((p * raw_max as u64 + MAX as u64 / 2) / MAX as u64) as u32
}

/// Ein Mitglied der Koppel-Gruppe für [`propagate`].
#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub linked: bool,
    pub range: Range,
    pub value: u32,
}

/// Ein Monitor (Index `source`) wurde auf `value` gestellt. Liefert den neuen Gruppenwert
/// und die Zielwerte aller *anderen* gekoppelten Monitore, deren Wert sich ändert.
/// Ist der Quell-Monitor nicht gekoppelt, passiert nichts.
pub fn propagate(
    members: &[Member],
    source: usize,
    value: u32,
) -> Option<(f64, Vec<(usize, u32)>)> {
    let src = members.get(source)?;
    if !src.linked {
        return None;
    }
    let g = src.range.group_of(value);
    let changes = members
        .iter()
        .enumerate()
        .filter(|(i, m)| *i != source && m.linked)
        .filter_map(|(i, m)| {
            let target = m.range.value_at(g);
            (target != m.value).then_some((i, target))
        })
        .collect();
    Some((g, changes))
}

/// Wartezeiten für erneute Suchen, wenn ein angeschlossener Monitor (z. B. nach dem
/// Ruhezustand) noch nicht auf DDC/CI antwortet. Nach dem letzten Versuch ist Schluss.
#[derive(Debug, Default)]
pub struct Retry {
    attempt: usize,
}

impl Retry {
    const DELAYS: [u64; 5] = [2, 4, 8, 15, 30];

    /// Wartezeit bis zum nächsten Versuch; `None`, wenn alle verbraucht sind.
    pub fn next_delay(&mut self) -> Option<Duration> {
        let secs = *Self::DELAYS.get(self.attempt)?;
        self.attempt += 1;
        Some(Duration::from_secs(secs))
    }

    /// Neuer Anlass (Aufwachen, Hotplug, Nutzer): wieder von vorn.
    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

/// Erkennt WMI-Helligkeitsereignisse, die durch eigene Setzvorgänge ausgelöst wurden.
#[derive(Debug, Default)]
pub struct EchoFilter {
    recent: Vec<(u32, Instant)>,
}

impl EchoFilter {
    /// Wie lange ein eigener Setzvorgang als mögliches Echo gilt.
    pub const WINDOW: Duration = Duration::from_millis(2000);

    /// Merkt sich einen eigenen Setzvorgang.
    pub fn record(&mut self, value: u32, now: Instant) {
        self.prune(now);
        self.recent.push((value, now));
        if self.recent.len() > 32 {
            self.recent.remove(0);
        }
    }

    /// `true`, wenn `value` sehr wahrscheinlich das Echo eines eigenen Setzvorgangs ist.
    /// Ein erkanntes Echo wird verbraucht.
    pub fn is_echo(&mut self, value: u32, now: Instant) -> bool {
        self.prune(now);
        if let Some(pos) = self.recent.iter().position(|(v, _)| *v == value) {
            // Ältere Einträge davor sind durch dieses Echo überholt.
            self.recent.drain(..=pos);
            true
        } else {
            false
        }
    }

    fn prune(&mut self, now: Instant) {
        self.recent
            .retain(|(_, t)| now.saturating_duration_since(*t) <= Self::WINDOW);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dim_alpha_never_reaches_black() {
        assert_eq!(dim_alpha(100), 0);
        assert_eq!(dim_alpha(200), 0);
        assert_eq!(dim_alpha(50), 108);
        assert_eq!(dim_alpha(0), 217);
    }

    #[test]
    fn assist_dim_only_in_lower_half() {
        assert_eq!(assist_dim(100), 100);
        assert_eq!(assist_dim(50), 100);
        assert_eq!(assist_dim(25), 50);
        assert_eq!(assist_dim(0), 0);
    }

    #[test]
    fn retry_is_bounded_and_resets() {
        let mut r = Retry::default();
        let all: Vec<u64> = std::iter::from_fn(|| r.next_delay())
            .map(|d| d.as_secs())
            .collect();
        assert_eq!(all, [2, 4, 8, 15, 30]);
        assert_eq!(r.next_delay(), None);
        r.reset();
        assert_eq!(r.next_delay(), Some(Duration::from_secs(2)));
    }

    #[test]
    fn range_new_orders_and_clamps() {
        assert_eq!(Range::new(80, 20), Range { min: 20, max: 80 });
        assert_eq!(Range::new(10, 250), Range { min: 10, max: 100 });
    }

    #[test]
    fn group_mapping_full_range_is_identity() {
        let r = Range::default();
        for v in 0..=100 {
            assert_eq!(r.value_at(r.group_of(v)), v);
            assert_eq!(r.value_at(v as f64), v);
        }
    }

    #[test]
    fn group_mapping_partial_range() {
        let r = Range::new(20, 60);
        assert_eq!(r.value_at(0.0), 20);
        assert_eq!(r.value_at(50.0), 40);
        assert_eq!(r.value_at(100.0), 60);
        assert_eq!(r.group_of(40), 50.0);
        // Außerhalb wird geklemmt.
        assert_eq!(r.group_of(5), 0.0);
        assert_eq!(r.group_of(90), 100.0);
        assert_eq!(r.value_at(-5.0), 20);
        assert_eq!(r.value_at(250.0), 60);
    }

    #[test]
    fn group_mapping_degenerate_range() {
        let r = Range::new(30, 30);
        assert_eq!(r.value_at(0.0), 30);
        assert_eq!(r.value_at(100.0), 30);
        assert_eq!(r.group_of(30), 50.0);
    }

    #[test]
    fn raw_percent_roundtrip() {
        assert_eq!(raw_to_percent(50, 100), 50);
        assert_eq!(raw_to_percent(127, 255), 50);
        assert_eq!(raw_to_percent(300, 255), 100);
        assert_eq!(raw_to_percent(5, 0), 0);
        assert_eq!(percent_to_raw(50, 255), 128);
        assert_eq!(percent_to_raw(100, 255), 255);
        assert_eq!(percent_to_raw(150, 100), 100);
        for p in 0..=100 {
            assert_eq!(raw_to_percent(percent_to_raw(p, 255), 255), p);
            assert_eq!(raw_to_percent(percent_to_raw(p, 100), 100), p);
        }
    }

    #[test]
    fn propagate_moves_linked_members_only() {
        let members = [
            Member {
                linked: true,
                range: Range::default(),
                value: 50,
            },
            Member {
                linked: true,
                range: Range::new(20, 60),
                value: 40,
            },
            Member {
                linked: false,
                range: Range::default(),
                value: 10,
            },
            Member {
                linked: true,
                range: Range::new(0, 50),
                value: 0,
            },
        ];
        let (g, changes) = propagate(&members, 0, 100).unwrap();
        assert_eq!(g, 100.0);
        assert_eq!(changes, vec![(1, 60), (3, 50)]);

        // Unveränderte Ziele werden nicht gemeldet.
        let (_, changes) = propagate(&members, 0, 50).unwrap();
        assert_eq!(changes, vec![(3, 25)]);

        // Nicht gekoppelte Quelle → nichts.
        assert!(propagate(&members, 2, 80).is_none());
        assert!(propagate(&members, 9, 80).is_none());
    }

    #[test]
    fn echo_filter() {
        let t0 = Instant::now();
        let mut f = EchoFilter::default();
        f.record(40, t0);
        f.record(42, t0);
        assert!(!f.is_echo(55, t0));
        assert!(f.is_echo(42, t0 + Duration::from_millis(100)));
        // 40 lag vor 42 und gilt damit als überholt.
        assert!(!f.is_echo(40, t0 + Duration::from_millis(100)));
        f.record(30, t0);
        assert!(!f.is_echo(30, t0 + EchoFilter::WINDOW + Duration::from_millis(1)));
    }
}
