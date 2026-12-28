# Packs the program that build-linux.sh has built. rpm finds the libraries it needs by itself.
Name:           titip
Version:        %{v}
Release:        1
Summary:        Clipboard and files between your own devices
License:        LicenseRef-Proprietary
URL:            https://arasyi.github.io/titip/
# The clipboard goes over X11, also in Wayland sessions.
Requires:       xorg-x11-server-Xwayland
Recommends:     xdg-desktop-portal
%global debug_package %{nil}
%global _build_id_links none

%description
Copy on one device, paste on the others. Also sends and browses files, and controls slides and music.

%install
install -Dm755 %{root}/desktop/target/release/titip %{buildroot}/usr/bin/titip
install -Dm644 %{root}/packaging/id.titip.Titip.desktop %{buildroot}/usr/share/applications/id.titip.Titip.desktop
install -Dm644 %{root}/packaging/titip.png %{buildroot}/usr/share/icons/hicolor/256x256/apps/id.titip.Titip.png

%files
/usr/bin/titip
/usr/share/applications/id.titip.Titip.desktop
/usr/share/icons/hicolor/256x256/apps/id.titip.Titip.png
