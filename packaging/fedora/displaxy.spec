# Bau: rpmbuild -bb --define "pkgver 0.1.5" packaging/fedora/displaxy.spec
#      (Quellarchiv displaxy-<version>.tar.gz in ~/rpmbuild/SOURCES)
%{!?pkgver:%global pkgver 0.1.5}
# Rust-Binärdateien sind bereits gestrippt.
%global debug_package %{nil}

Name:           displaxy
Version:        %{pkgver}
Release:        1%{?dist}
Summary:        Externe Monitore folgen dem Helligkeitsregler des Systems
License:        MIT
URL:            https://github.com/irondrax/Displaxy
Source0:        displaxy-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel
Requires:       gtk4
Requires:       libadwaita
Requires:       systemd-udev

%description
Displaxy steuert die Helligkeit mehrerer Monitore. Der normale Helligkeitsregler
von GNOME oder KDE regelt das eingebaute Display; gekoppelte externe Monitore
folgen per DDC/CI automatisch, jeweils innerhalb eines einstellbaren Bereichs.

%prep
%autosetup -n displaxy-%{version}

%build
cargo build --release --locked --features gui --bin displaxyd --bin displaxy-settings

%install
./packaging/linux/install-files.sh %{buildroot} %{_prefix}

%post
/bin/sh %{_datadir}/displaxy/post-install.sh || :

%files
%{_bindir}/displaxyd
%{_bindir}/displaxy-settings
%{_datadir}/applications/io.github.irondrax.Displaxy.desktop
%{_datadir}/icons/hicolor/*/apps/io.github.irondrax.Displaxy.png
%{_datadir}/displaxy/post-install.sh
%config(noreplace) %{_sysconfdir}/xdg/autostart/displaxyd.desktop
%{_prefix}/lib/udev/rules.d/60-displaxy-i2c.rules
%{_prefix}/lib/modules-load.d/displaxy.conf

%changelog
* Mon Dec 28 2026 Displaxy <noreply@github.com> - 0.1.5-1
- Neue Version, Änderungen nur in der Windows-Fassung

* Sat Dec 26 2026 Displaxy <noreply@github.com> - 0.1.4-1
- Grund und Abhilfe anzeigen, wenn ein externer Monitor nicht steuerbar ist

* Wed Dec 23 2026 Displaxy <noreply@github.com> - 0.1.3-1
- Externe Monitore nach dem Ruhezustand automatisch wiederfinden

* Thu Dec 17 2026 Displaxy <noreply@github.com> - 0.1.2-1
- Installer: Umlaute korrekt; Über-Dialog verlinkt GitHub

* Sun Dec 13 2026 Displaxy <noreply@github.com> - 0.1.1-1
- Gelbes Tray-Symbol (Windows)
- Erste Linux-Version
