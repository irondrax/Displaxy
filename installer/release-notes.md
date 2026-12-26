## Installation (Windows)

1. **`Displaxy-Setup-….exe`** unten bei „Assets“ herunterladen und ausführen.
2. Windows SmartScreen meldet evtl. „Der Computer wurde durch Windows geschützt“, weil das Setup nicht
   signiert ist: **Weitere Informationen → Trotzdem ausführen**.
3. Installiert wird nur für dein Benutzerkonto (`%LOCALAPPDATA%\Programs\Displaxy`), ohne Administratorrechte.
   Startmenü-Eintrag und Autostart sind voreingestellt.

Danach erscheint das Sonnen-Symbol im Infobereich der Taskleiste: Linksklick öffnet die Regler, Rechtsklick das Menü.

**Update:** einfach das neue Setup ausführen – eine laufende Instanz wird automatisch beendet, Einstellungen bleiben erhalten.
**Deinstallation:** Einstellungen → Apps → Installierte Apps → Displaxy.

## Installation (Linux)

- **Fedora Workstation**: `displaxy-…fc…x86_64.rpm` herunterladen, dann `sudo dnf install ./displaxy-*.rpm`
- **CachyOS / Arch**: `displaxy-…-x86_64.pkg.tar.zst` herunterladen, dann `sudo pacman -U ./displaxy-*.pkg.tar.zst`

Danach einmal ab- und wieder anmelden. Ab dann steuert der normale Helligkeitsregler von GNOME bzw. KDE
(und die Fn-Tasten) das Laptop-Display **und** alle gekoppelten externen Monitore. Einstellungen (Bereich,
Koppeln, Namen, Kontrast) über „Displaxy“ im App-Menü. Unter KDE Plasma dort einmal
„Plasma-eigene Steuerung externer Monitore abschalten“ bestätigen. Fehlersuche: `displaxyd --diagnose`.

## Funktionen

- Helligkeit aller Bildschirme in einem Fenster (extern über DDC/CI, Laptop-Bildschirm über Windows)
- Bildschirme koppeln – der Helligkeitsregler von Windows, GNOME oder KDE steuert dann alle gekoppelten Monitore mit
- Eigener Min/Max-Bereich pro Bildschirm
- Monitore ohne DDC/CI unter Windows per Software abdunkeln
- Kontrastregler, Umbenennen, Autostart, helles/dunkles Design
