#!/bin/sh
# Makes the Flatpak repo that Tern is installed and updated from, out of a bundle that flatpak.sh
# made: flatpak-repo.sh BUNDLE SITE. SITE gets the repo in repo/, tern.flatpakrepo to add it, and
# io.github.rhgrieve.Tern.flatpakref to install Tern from it, which GNOME Software, Shelly and
# `flatpak install` take.
#
# The commit in the repo is the bundle's own, the one that was built and tried: it is only signed
# here. TERN_FLATPAK_SIGN names the signing key, which gpg finds in GNUPGHOME; TERN_FLATPAK_KEY and
# TERN_FLATPAK_URL are its public key and the repo's address, as for flatpak.sh.
set -eu
bundle=$1
site=$2
id=io.github.rhgrieve.Tern
sign=${TERN_FLATPAK_SIGN:?the signing key, as gpg names it}
key=${TERN_FLATPAK_KEY:-$(dirname "$0")/flatpak/tern.gpg}
url=${TERN_FLATPAK_URL:-https://rhgrieve.github.io/tern/repo/}

# A repo of its own each time: only the newest Tern is in it. What an update needs of the one
# before, the clients already have.
rm -rf "$site"
mkdir -p "$site"
ostree --repo="$site/repo" init --mode=archive-z2
flatpak build-import-bundle --gpg-sign="$sign" --update-appstream \
    "$site/repo" "$bundle"
flatpak build-update-repo --gpg-sign="$sign" --prune "$site/repo"

public=$(base64 -w0 "$key")
cat >"$site/tern.flatpakrepo" <<END
[Flatpak Repo]
Title=Tern
Url=$url
Homepage=https://github.com/rhgrieve/tern
Comment=Chats and channels from Microsoft Teams
GPGKey=$public
END
cat >"$site/$id.flatpakref" <<END
[Flatpak Ref]
Name=$id
Branch=stable
Title=Tern
Url=$url
SuggestRemoteName=tern
Homepage=https://github.com/rhgrieve/tern
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
GPGKey=$public
END
cat >"$site/index.html" <<END
<!doctype html>
<meta charset="utf-8">
<title>Tern</title>
<h1>Tern</h1>
<p>Install Tern with Flatpak, and it is updated with your other Flatpak apps:</p>
<pre>flatpak install --user ${url%repo/}$id.flatpakref</pre>
<p>Or open <a href="$id.flatpakref">$id.flatpakref</a> with your software centre.
See <a href="https://github.com/rhgrieve/tern">github.com/rhgrieve/tern</a>.</p>
END
echo "$site"
