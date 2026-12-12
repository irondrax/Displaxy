# Displaxy

Schlanker Helligkeitsregler für mehrere Bildschirme unter Windows 10/11 – ähnlich wie Monitorian,
aber als einzelne native `.exe` (~0,5 MB) ohne .NET, mit wenigen MB Arbeitsspeicher und ohne
Polling im Leerlauf.

## Funktionen

- **Alle Bildschirme in einem Fenster**: Klick auf das Sonnen-Symbol im Infobereich öffnet die Regler.
  - Externe Monitore werden über **DDC/CI** gesteuert, der Laptop-Bildschirm über **WMI** (wie der Windows-Regler).
- **Koppeln** (Ketten-Symbol): Gekoppelte Bildschirme bewegen sich gemeinsam. Beim Koppeln rastet ein
  Bildschirm auf den aktuellen Gruppenwert ein.
- **Windows-Helligkeitsregler steuert alle**: Ist der Laptop-Bildschirm gekoppelt, folgen alle gekoppelten
  externen Monitore, sobald die Helligkeit über Windows geändert wird (Schnelleinstellungen, Fn-Tasten,
  adaptive Helligkeit …).
- **Eigener Bereich pro Bildschirm** (Symbol `|↔|`): Zwei Griffe unter dem Regler legen Min/Max fest.
  Die gemeinsame Gruppe (0–100 %) wird auf diesen Bereich abgebildet – z. B. Laptop 50 % → Monitor mit
  Bereich 20–60 % steht auf 40 %.
- **Kontrastregler** für externe Monitore (Tray-Menü → „Kontrastregler anzeigen“).
- **Umbenennen**: Doppelklick auf den Namen oder Rechtsklick → „Umbenennen …“.
- **Autostart**: Tray-Menü → „Beim Anmelden starten“.
- Monitore an-/abstecken und Standby werden automatisch erkannt.
- Helles/dunkles Design und Akzentfarbe folgen Windows.

## Bedienung

| Aktion | Wirkung |
| --- | --- |
| Linksklick auf Tray-Symbol | Regler öffnen/schließen |
| Rechtsklick auf Tray-Symbol | Menü (Autostart, Kontrast, Monitore neu erkennen, Beenden) |
| Regler ziehen / auf die Spur klicken | Helligkeit setzen |
| Mausrad über einem Regler | ±1 (mit Umschalt ±5) |
| Pfeiltasten, Bild↑/↓, Pos1/Ende | Helligkeit des gewählten Bildschirms; Tab wechselt den Bildschirm |
| Ketten-Symbol | Bildschirm koppeln/entkoppeln |
| `|↔|`-Symbol | Bereichsmodus: Griffe unter dem Regler ziehen |
| Rechtsklick auf eine Zeile | Umbenennen, Koppeln, Bereich anpassen/zurücksetzen |
| Esc oder Klick daneben | Schließen |

Einstellungen liegen in `%APPDATA%\Displaxy\config.json`.

## Ressourcenschonend

- Native Win32-Oberfläche, selbst gezeichnet mit GDI. Das Fenster wird beim Schließen zerstört.
- Keine Timer/Abfragen im Leerlauf: Änderungen kommen über Windows-Ereignisse
  (`WmiMonitorBrightnessEvent`, `WM_DISPLAYCHANGE`, Geräte-Benachrichtigungen).
- Jeder Monitor hat einen schlafenden Worker-Thread; beim Ziehen wird nur der jeweils neueste Wert
  gesendet („letzter Wert gewinnt“), damit die langsame DDC/CI-Leitung nicht verstopft.
- Im Leerlauf läuft der Prozess im Windows-Effizienzmodus (EcoQoS) und gibt Arbeitsspeicher zurück.

## Voraussetzungen

- Windows 10 (1903+) oder Windows 11.
- Für externe Monitore muss **DDC/CI** im Menü des Monitors aktiviert sein. Manche Docks/Adapter
  (v. a. USB-Grafik/DisplayLink) leiten DDC/CI nicht weiter.

## Bauen

```bash
cargo build --release
```

Die fertige Datei liegt unter `target/release/Displaxy.exe`. Jeder Push baut sie außerdem per
GitHub Actions (Artefakt „Displaxy“).

Von Linux aus (Cross-Compile):

```bash
rustup target add x86_64-pc-windows-gnu
```

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

Tests der plattformunabhängigen Logik (Bereichs-Abbildung, Koppel-Gruppe, Echo-Filter, Konfiguration):

```bash
cargo test
```

Vorschau der Oberfläche ohne Hardware-Zugriff (erfundene Bildschirme, nichts wird gespeichert):

```bash
Displaxy.exe --demo
```

## Aufbau

| Datei | Inhalt |
| --- | --- |
| `src/logic.rs` | Bereichs-Abbildung, Koppel-Gruppe, Echo-Filter (mit Tests) |
| `src/config.rs` | JSON-Einstellungen |
| `src/win/mod.rs` | App-Zustand, Hauptfenster, Tray-Menü, Ereignisse |
| `src/win/flyout.rs` | Regler-Fenster (Zeichnen, Maus/Tastatur, Umbenennen) |
| `src/win/monitors.rs` | Erkennung (DisplayConfig + DDC/CI-Handles) |
| `src/win/worker.rs` | DDC/CI-Worker-Threads |
| `src/win/wmi.rs` | Laptop-Bildschirm über WMI inkl. Ereignis-Listener |
| `src/win/tray.rs` | Tray-Icon (zur Laufzeit gezeichnet) |
| `src/win/autostart.rs` | Autostart-Eintrag in der Registry |
