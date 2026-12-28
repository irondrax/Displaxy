# Displaxy

Schlanker Helligkeitsregler für mehrere Bildschirme unter **Windows 10/11** und **Linux**
(GNOME, KDE Plasma) – ähnlich wie Monitorian, nativ, mit wenigen MB Arbeitsspeicher und ohne
Polling im Leerlauf. Der normale Helligkeitsregler des Systems steuert gekoppelte externe
Monitore mit.

- [Windows](#installation) · [Linux](#linux)

## Installation

1. Auf der [Releases-Seite](https://github.com/irondrax/Displaxy/releases/latest) die Datei
   **`Displaxy-Setup-<Version>.exe`** herunterladen und ausführen.
2. Meldet Windows SmartScreen „Der Computer wurde durch Windows geschützt“ (das Setup ist nicht
   signiert): **Weitere Informationen → Trotzdem ausführen**.
3. Installiert wird nur für dein Benutzerkonto nach `%LOCALAPPDATA%\Programs\Displaxy` – ohne
   Administratorrechte. Wählbar: Startmenü-Eintrag (an), Desktop-Symbol (aus), Autostart (an).

- **Update**: neues Setup ausführen. Eine laufende Instanz wird sauber beendet, Einstellungen bleiben.
- **Deinstallation**: Einstellungen → Apps → Installierte Apps → Displaxy. Auf Wunsch werden auch die
  Einstellungen (`%APPDATA%\Displaxy`) gelöscht.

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
- **Elecrow 5″ „Display-C“ (DLH04950B)**: Displaxy regelt unter Windows die echte
  Hintergrundbeleuchtung über das USB-Kabel (Zusatz „USB“ im Fenster). Weil sie allein nicht sehr
  dunkel wird, kommt in der unteren Reglerhälfte eine Software-Abdunklung dazu.
- **Extra dunkel** (Windows, Rechtsklick auf einen Monitor im Fenster): dunkelt in der unteren
  Reglerhälfte zusätzlich per Software ab. Nur beim Elecrow-Display von Anfang an eingeschaltet.
- **Andere Monitore ohne DDC/CI** (z. B. viele kleine Touch-Displays) dunkelt Displaxy unter Windows per
  Software ab; sie tragen im Fenster den Zusatz „Software“. Grenzen: Das Bild wird nur dunkler, als
  es am Gerät eingestellt ist, es spart keinen Strom, der Mauszeiger bleibt hell, und über Programmen
  im exklusiven Vollbild wirkt es nicht. Bei duplizierter Anzeige gibt es diese Abdunklung nicht.

## Linux

Gebaut für **Fedora Workstation (GNOME)** und **CachyOS/Arch (KDE Plasma 6)**, unter Wayland und X11.

Prinzip: Der Desktop regelt das eingebaute Laptop-Display wie gewohnt (Schnelleinstellungen,
Helligkeits-Applet, Fn-Tasten). Der kleine Hintergrunddienst `displaxyd` bemerkt jede Änderung über
ein Kernel-Ereignis und zieht gekoppelte externe Monitore per **DDC/CI** nach – jeweils innerhalb
ihres Min/Max-Bereichs. Ein einziger Regler steuert so alle Bildschirme, ohne Desktop-Erweiterung.

### Installation

Auf der [Releases-Seite](https://github.com/irondrax/Displaxy/releases/latest) das passende Paket
herunterladen:

- **Fedora**: `displaxy-<Version>-1.fc<NN>.x86_64.rpm`

  ```bash
  sudo dnf install ./displaxy-*.rpm
  ```

- **CachyOS / Arch**: `displaxy-<Version>-1-x86_64.pkg.tar.zst`

  ```bash
  sudo pacman -U ./displaxy-*.pkg.tar.zst
  ```

Danach **einmal ab- und wieder anmelden** (Autostart des Dienstes, I²C-Zugriff). Das Paket richtet ein:
Kernelmodul `i2c-dev`, eine udev-Regel, die dem angemeldeten Nutzer die I²C-Busse der Grafikkarte
freigibt (kein Root, keine Gruppe nötig), den Autostart von `displaxyd` und „Displaxy“ im App-Menü.

### Einstellungen

„Displaxy“ aus dem App-Menü öffnet das Einstellungsfenster (es läuft nur, solange es offen ist):

- Helligkeit (und optional Kontrast) jedes Bildschirms; der Regler des eingebauten Displays wirkt
  über logind genauso wie der Systemregler.
- **An den Systemregler koppeln** – neue Monitore sind standardmäßig gekoppelt.
- **Bereich** (Minimum/Maximum) je externem Monitor: z. B. Systemregler 50 % → Monitor mit Bereich
  20–60 % steht auf 40 %.
- Umbenennen, „Beim Anmelden starten“, „Monitore neu erkennen“.
- **KDE Plasma**: Plasma 6 steuert externe Monitore selbst per DDC/CI und würde Displaxy
  dazwischenfunken. Der Schalter „Plasma-eigene Steuerung externer Monitore abschalten“ (bzw. das
  Banner) setzt `POWERDEVIL_NO_DDCUTIL=1` für PowerDevil und startet es neu; danach zeigt das
  Helligkeits-Applet nur noch das eingebaute Display, und Displaxy führt die externen Monitore nach.
  Rückgängig: Schalter wieder aus.

Einstellungen liegen in `~/.config/displaxy/config.json`.

### Fehlersuche

```bash
displaxyd --diagnose
```

zeigt Backlight, Anschlüsse, I²C-Busse und Zugriffsrechte sowie die DDC/CI-Antworten der Monitore.
Häufige Ursachen: DDC/CI im Monitor-Menü aus, nach der Installation noch nicht neu angemeldet,
USB-Grafik/DisplayLink (leitet kein DDC/CI weiter).

### Ressourcen

`displaxyd` ist ~0,6 MB groß, hängt nur an libc und braucht im Leerlauf rund 2,5 MB RAM bei 0 % CPU:
Ein Thread wartet mit `poll()` auf Kernel-uevents (Backlight, Bildschirm-Hotplug), pro externem Monitor
schläft ein DDC-Thread („letzter Wert gewinnt“).

### Bauen (Linux)

Benötigt Rust sowie die Entwicklerpakete von GTK 4 (≥ 4.12) und libadwaita (≥ 1.5):

```bash
cargo build --release --features gui --bin displaxyd --bin displaxy-settings
```

Ohne Hardware ausprobieren (simulierte Monitore):

```bash
target/release/displaxyd --demo
```

```bash
target/release/displaxy-settings
```

Pakete: `packaging/fedora/displaxy.spec` (rpmbuild) und `packaging/arch/PKGBUILD` (makepkg);
beide nutzen `packaging/linux/install-files.sh`. GitHub Actions baut sie bei jedem Push.

## Bauen (Windows)

```bash
cargo build --release
```

Die fertige Datei liegt unter `target/release/Displaxy.exe`.

Installer (braucht [NSIS 3](https://nsis.sourceforge.io/), unter Linux Paket `nsis`):

```bash
cd installer && makensis -DVERSION=0.1.5 displaxy.nsi
```

Ergebnis: `target/Displaxy-Setup-0.1.5.exe`. Icon und Installer-Bild erzeugt `tools/make_icon.py`.

GitHub Actions baut bei jedem Push Windows-Installer, `.rpm` und Arch-Paket (Artefakte). Wird ein
GitHub-Release `v<Version>` (passend zu `Cargo.toml`) veröffentlicht oder ein solches Tag gepusht,
hängt der Workflow alle drei Dateien automatisch an das Release an.

Von Linux aus (Cross-Compile):

```bash
rustup target add x86_64-pc-windows-gnu
```

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

Tests (Bereichs-Abbildung, Koppel-Gruppe, Konfiguration; unter Linux zusätzlich DDC/CI, EDID, sysfs):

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
| `src/slot.rs` | Auftragsplatz „letzter Wert gewinnt“ für Hardware-Threads |
| `src/win/mod.rs` | App-Zustand, Hauptfenster, Tray-Menü, Ereignisse |
| `src/win/flyout.rs` | Regler-Fenster (Zeichnen, Maus/Tastatur, Umbenennen) |
| `src/win/monitors.rs` | Erkennung (DisplayConfig + DDC/CI-Handles) |
| `src/win/dim.rs` | Software-Abdunklung für Monitore ohne DDC/CI |
| `src/win/usb.rs` | Beleuchtung über USB-HID (Elecrow DLH04950B) |
| `src/win/worker.rs` | DDC/CI-Worker-Threads |
| `src/win/wmi.rs` | Laptop-Bildschirm über WMI inkl. Ereignis-Listener |
| `src/win/tray.rs` | Tray-Icon (zur Laufzeit gezeichnet) |
| `src/win/autostart.rs` | Autostart-Eintrag in der Registry |
| `installer/displaxy.nsi` | Installer/Uninstaller (NSIS) |
| `src/linux/daemon.rs` | Linux-Dienst: Ereignisschleife, Kopplung, Socket, `--diagnose`/`--demo` |
| `src/linux/backlight.rs`, `uevent.rs` | Panel-Helligkeit (sysfs) und Kernel-Ereignisse (Netlink) |
| `src/linux/drm.rs`, `edid.rs`, `monitors.rs` | Anschlüsse, Monitornamen/IDs, Erkennung |
| `src/linux/ddc.rs`, `worker.rs` | DDC/CI über `/dev/i2c-N`, ein Thread je Monitor |
| `src/linux/ipc.rs` | Protokoll Dienst ↔ Fenster (JSON-Zeilen über Unix-Socket) |
| `src/linux/gui.rs`, `desktop.rs` | Einstellungsfenster (GTK4/libadwaita), Autostart, KDE-PowerDevil |
| `packaging/` | `.desktop`-Dateien, udev-Regel, RPM-Spec, PKGBUILD |
| `tools/make_icon.py` | erzeugt `res/displaxy.ico`, `res/installer-welcome.bmp` und `res/linux/*.png` |
