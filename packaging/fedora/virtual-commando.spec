# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

Name:           virtual-commando
Version:        0.2.0
Release:        1%{?dist}
Summary:        Manage QEMU/KVM virtual machines through libvirt

# The second one is for libmks (Beta) and libdex, which are part of the app.
License:        GPL-3.0-or-later AND LGPL-2.1-or-later
URL:            https://github.com/Mr-Tinkerer/virtual-commando
Source:         %{name}-%{version}.tar.xz

BuildRequires:  blueprint-compiler >= 0.16
BuildRequires:  cargo >= 1.92
BuildRequires:  desktop-file-utils
BuildRequires:  gcc
BuildRequires:  gettext
BuildRequires:  libatomic
BuildRequires:  meson >= 1.7
BuildRequires:  rust >= 1.92
BuildRequires:  /usr/bin/appstreamcli
BuildRequires:  pkgconfig(gbm)
BuildRequires:  pkgconfig(gstreamer-1.0)
BuildRequires:  pkgconfig(gstreamer-app-1.0)
BuildRequires:  pkgconfig(gtk4) >= 4.20
BuildRequires:  pkgconfig(gtksourceview-5) >= 5.16
BuildRequires:  pkgconfig(libadwaita-1) >= 1.7
BuildRequires:  pkgconfig(libusb-1.0)
BuildRequires:  pkgconfig(libvirt) >= 11.3
BuildRequires:  pkgconfig(pixman-1)
BuildRequires:  pkgconfig(spice-client-glib-2.0) >= 0.42
BuildRequires:  pkgconfig(vte-2.91-gtk4)
Provides:       bundled(libdex) = 1.2.1
Provides:       bundled(libmks) = 1.0~alpha
Requires:       adwaita-icon-theme
Requires:       dconf
Requires:       hicolor-icon-theme
# Brings QEMU with SPICE, UEFI, swtpm and dnsmasq.
Requires:       libvirt-daemon-kvm
Recommends:     /usr/bin/pkexec
Recommends:     /usr/bin/qemu-img
Recommends:     /usr/bin/xmllint
Recommends:     libvirt-daemon-config-network
Recommends:     passt
Recommends:     virtiofsd

%description
Virtual Commando is a desktop app for managing QEMU/KVM virtual machines.

This is an early development version. It shows, starts and changes your
virtual machines and shows their screens, but cannot create them yet.

%prep
%autosetup

%build
export CARGO_NET_OFFLINE=true
# Exports RUSTFLAGS, which Cargo reads during the build step.
%{?set_build_flags}
%meson
%meson_build

%install
export CARGO_NET_OFFLINE=true
%{?set_build_flags}
%meson_install
# Add %%find_lang once po/LINGUAS lists a language. RPM rejects an empty list.

%check
export CARGO_NET_OFFLINE=true
%{?set_build_flags}
%meson_test

%files
%license LICENSE
%doc README.md
%{_bindir}/virtual-commando
%{_datadir}/applications/io.github.Mr_Tinkerer.VirtualCommando.desktop
%{_datadir}/dbus-1/services/io.github.Mr_Tinkerer.VirtualCommando.service
%{_datadir}/glib-2.0/schemas/io.github.Mr_Tinkerer.VirtualCommando.gschema.xml
%{_datadir}/icons/hicolor/scalable/apps/io.github.Mr_Tinkerer.VirtualCommando.svg
%{_datadir}/icons/hicolor/symbolic/apps/io.github.Mr_Tinkerer.VirtualCommando-symbolic.svg
%{_datadir}/metainfo/io.github.Mr_Tinkerer.VirtualCommando.metainfo.xml
%{_datadir}/mime/packages/io.github.Mr_Tinkerer.VirtualCommando.xml
%{_datadir}/polkit-1/actions/io.github.Mr_Tinkerer.VirtualCommando.policy
%{_datadir}/virtual-commando/
%{_libexecdir}/virtual-commando/

%changelog
* Fri Jan 01 2027 Virtual Commando contributors <noreply@github.com> - 0.2.0-1
- Manage virtual networks and storage pools
- Use several VMs at once, and show what other programs changed

* Thu Dec 31 2026 Virtual Commando contributors <noreply@github.com> - 0.1.1-1
- Fix 18 bugs of the first alpha release

* Sun Dec 27 2026 Virtual Commando contributors <noreply@github.com> - 0.1.0-1
- First alpha release
