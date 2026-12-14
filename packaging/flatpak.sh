#!/bin/sh
# Makes dist/tern-VERSION-x86_64.flatpak from what archive.sh put together. The programs are taken as
# they are, so this needs flatpak, the runtime below and `appstreamcli compose`, but no builder.
# TERN_FLATPAK_SIGN is the key to sign with, which gpg finds in GNUPGHOME; TERN_FLATPAK_KEY and
# TERN_FLATPAK_URL change the repo's public key and address, for trying it out.
set -eu
cd "$(dirname "$0")/.."
id=io.github.rhgrieve.Tern
runtime=org.gnome.Platform
branch=51
from=$(ls -dt dist/tern-*-x86_64 | head -n 1)
work=dist/flatpak
rm -rf "$work"
mkdir -p "$work"

flatpak build-init "$work/app" "$id" "$runtime" "$runtime" "$branch"
files=$work/app/files
mkdir -p "$files/bin" "$files/share/applications" "$files/share/metainfo" "$files/share/licenses/$id" \
    "$files/share/icons/hicolor/scalable/apps" "$files/share/dbus-1/services"
cp "$from"/bin/* "$files/bin/"
cp "$from/share/desktop/$id.desktop" "$from/share/desktop/$id.Chat.desktop" "$files/share/applications/"
cp "$from/share/desktop/$id.svg" "$files/share/icons/hicolor/scalable/apps/"
cp "$from/share/desktop/$id.metainfo.xml" "$files/share/metainfo/"
cp "$from"/LICENSE* "$files/share/licenses/$id/"
sed 's|^Exec=.*/tern |Exec=/app/bin/tern |' "$from/share/dbus/$id.service" >"$files/share/dbus-1/services/$id.service"
# What GNOME Software, Shelly and `flatpak info` know of Tern (its name, icon, and version from the
# metainfo's releases) is this catalog, which the repo's appstream branch is made from. Icons in
# PNG, for software centres that read no other.
png=
appstreamcli compose --help | grep -q -- --image-format && png=--image-format=png
appstreamcli compose $png --components="$id" --prefix=/ --origin="$id" --result-root="$files" \
    --data-dir="$files/share/app-info/xmls" --icons-dir="$files/share/app-info/icons/flatpak" \
    "$files" >/dev/null
test -f "$files/share/app-info/xmls/$id.xml.gz"
test -f "$files/share/app-info/icons/flatpak/128x128/$id.png"

# Every feature works here as it does in the other two. The network, a window, sound for calls,
# the keyring (by a portal), and of the desktop: notifications, the tray, whether anybody is there,
# and whether the computer locks, sleeps or goes online. No files: those are picked by the user.
# What only the computer has, Tern starts there (org.freedesktop.Flatpak, by flatpak-spawn --host):
# the editor, the browser for meetings, the ringtone's sound theme and player, and what keeps the
# computer awake in a call. That lets Tern run anything the user can, as the other two do.
flatpak build-finish "$work/app" \
    --command=tern \
    --share=network --share=ipc --socket=wayland --socket=fallback-x11 --device=dri \
    --socket=pulseaudio \
    --talk-name=org.freedesktop.Flatpak \
    --talk-name=org.freedesktop.Notifications \
    --talk-name=org.kde.StatusNotifierWatcher \
    --talk-name=org.gnome.Mutter.IdleMonitor \
    --system-talk-name=org.freedesktop.login1 \
    --system-talk-name=org.freedesktop.NetworkManager
name=$(basename "$from").flatpak
# Installed from this file, Tern is updated from the repo that each release publishes (see
# flatpak-repo.sh): the file names it and its public key, and is signed with that key. Without the
# signing key, as in a pull request, it names no repo: nothing unsigned is ever taken as an update.
key=${TERN_FLATPAK_KEY:-packaging/flatpak/tern.gpg}
url=${TERN_FLATPAK_URL:-https://rhgrieve.github.io/tern/repo/}
sign=${TERN_FLATPAK_SIGN:-}
set -- --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
if [ -n "$sign" ] && [ -s "$key" ]; then
    signing=--gpg-sign=$sign
    set -- "$@" "$signing" --repo-url="$url" --gpg-keys="$key"
else
    signing=
    echo "flatpak.sh: not signed, so the bundle names no repo to update from" >&2
fi
# shellcheck disable=SC2086 # One word or none.
flatpak build-export $signing --disable-sandbox "$work/repo" "$work/app" stable
flatpak build-bundle "$@" "$work/repo" "dist/$name" "$id" stable
cd dist
sha256sum "$name" >"$name.sha256"
echo "dist/$name"
