#!/bin/bash
# Makes the pacman repository that install.sh sets up: a signed package list
# and the package's signature, published next to the package in every GitHub
# release.
#
#   PACMAN_SIGNING_KEY="$(cat key.asc)" packaging/arch/repository.sh <package.pkg.tar.zst> <out-dir>
set -euo pipefail

[[ $# -eq 2 && -f $1 ]] || { echo "usage: $0 <package.pkg.tar.zst> <out-dir>" >&2; exit 2; }
[[ -n ${PACMAN_SIGNING_KEY:-} ]] || { echo "Set PACMAN_SIGNING_KEY. See CONTRIBUTING.md." >&2; exit 1; }
installer=${INSTALLER:-$(dirname "$0")/../../install.sh}
package=$(basename "$1")
mkdir -p "$2"
out=$(realpath "$2")

work=$(mktemp -d)
trap 'gpgconf --homedir "$work/signer" --kill all; gpgconf --homedir "$work/user" --kill all; rm -rf "$work"' EXIT
mkdir -m 700 "$work/signer" "$work/user"
cp "$1" "$work/$package"

export GNUPGHOME=$work/signer
gpg --batch --quiet --import <<<"$PACMAN_SIGNING_KEY"
gpg --batch --detach-sign --no-armor "$work/$package"
repo-add --sign "$work/splitwire.db.tar.gz" "$work/$package"

# Installed copies only trust the key in install.sh.
export GNUPGHOME=$work/user
sed -n '/BEGIN PGP PUBLIC KEY/,/END PGP PUBLIC KEY/p' "$installer" | gpg --batch --quiet --import
for file in "$package" splitwire.db.tar.gz splitwire.files.tar.gz; do
  gpg --batch --verify "$work/$file.sig" "$work/$file" 2>/dev/null ||
    { echo "$file isn't signed with the key in install.sh" >&2; exit 1; }
done

# pacman asks for these names, which repo-add makes as links.
for name in splitwire.db splitwire.files; do
  cp -L "$work/$name" "$out/$name"
  cp -L "$work/$name.sig" "$out/$name.sig"
done
cp "$work/$package.sig" "$out/"
