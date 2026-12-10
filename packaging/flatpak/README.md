# The Flatpak repo

Each release publishes a Flatpak repo at <https://rhgrieve.github.io/tern/>, so that Tern installed
with Flatpak is updated like any other Flatpak app: by `flatpak update`, GNOME Software, Shelly or
whatever else people use. The repo holds the release's own bundle, signed; nothing is built again.

- `flatpak.sh` signs the bundle and names the repo and its public key in it, on main only: a pull
  request has no key, and its bundle names no repo.
- `flatpak-repo.sh` makes the repo from a released bundle, with `tern.flatpakrepo` and
  `io.github.rhgrieve.Tern.flatpakref` beside it.
- The `pages` job of `release.yml` runs it and publishes the result. It checks, as a user's Flatpak
  would, that the repo's commit is the released one and is signed with `tern.gpg`.

Until `tern.gpg` is here, both workflows go on as before: an unsigned bundle, and no repo.

## Setting it up, once

1. Make a key that signs and nothing else, without a passphrase (the workflows cannot type one), in
   a keyring of its own:

   ```sh
   export GNUPGHOME=$(mktemp -d)
   gpg --batch --passphrase '' --quick-gen-key 'Tern Flatpak repo' ed25519 sign never
   ```

2. Put its public key here, and commit it:

   ```sh
   gpg --export 'Tern Flatpak repo' >packaging/flatpak/tern.gpg
   ```

3. Give the workflows its secret key, and keep a copy of your own somewhere safe: whoever has it can
   publish updates that every installed Tern takes.

   ```sh
   gpg --armor --export-secret-keys 'Tern Flatpak repo' | gh secret set FLATPAK_SIGNING_KEY
   gpg --armor --export-secret-keys 'Tern Flatpak repo' >tern-flatpak-secret.asc   # your copy
   rm -rf "$GNUPGHOME"
   ```

4. Publish Pages from workflows: *Settings → Pages → Source: GitHub Actions*, or

   ```sh
   gh api --method POST repos/rhgrieve/tern/pages -f build_type=workflow
   ```

5. Let tags deploy: *Settings → Environments → github-pages → Deployment branches and tags*, add the
   tag rule `v*`. Releases run from tags, which the environment refuses by default.

The first release after that publishes the repo. Bundles of earlier releases name no repo, so
whoever installed one installs Tern once more, from the repo or a new bundle, and is updated from
then on.

## Trying it

With a key of your own in `GNUPGHOME` and its public key in `test.gpg`:

```sh
export TERN_FLATPAK_SIGN=<its fingerprint> TERN_FLATPAK_KEY=test.gpg TERN_FLATPAK_URL=http://127.0.0.1:8765/repo/
packaging/flatpak.sh
packaging/flatpak-repo.sh dist/tern-*-x86_64.flatpak dist/site
(cd dist/site && python3 -m http.server 8765 --bind 127.0.0.1) &
FLATPAK_USER_DIR=$PWD/target/tmp/fp-try flatpak install --user --no-deps --no-related \
    http://127.0.0.1:8765/io.github.rhgrieve.Tern.flatpakref
```

Make another bundle, run `flatpak-repo.sh` again, restart the server, and `flatpak update` takes it.
Use a private `FLATPAK_USER_DIR` without links to your own runtimes, and `--no-deps`: an install
there must not change the Flatpak you use.
