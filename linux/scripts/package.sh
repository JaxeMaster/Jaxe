#!/usr/bin/env bash
# Builds the release archive: scripts/package.sh VERSION NOTES.md BENCH_SAVE OUT_DIR
#
# The program has to start on other PCs than this one. It is built for any AVX2 processor (.cargo/config.toml builds
# for the local one) and linked against the C library of Debian 12, which newer systems stay compatible with. The
# paths of this PC are kept out of it.
set -euo pipefail
[[ $# == 4 && $1 =~ ^[0-9]+(\.[0-9]+){1,3}$ && -d $3 ]] || { sed -n 2p "$0"; exit 2; }
version=$1 notes=$(realpath "$2") save=$(realpath "$3") out=$(realpath "$4")
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-$PWD/target}/package
libc=$target/libc
cargo_home=${CARGO_HOME:-$HOME/.cargo}

# shortcut: Debian takes a file out of its pool when it updates the package, then use the new name and sum from its
# Packages list.
if [[ ! -e $libc/link/libc.so ]]; then
    rm -rf "$libc"
    mkdir -p "$libc/link"
    while read -r sum deb; do
        curl -fsSL -o "$libc/$deb" "https://deb.debian.org/debian/pool/main/g/glibc/$deb"
        (cd "$libc" && sha256sum -c <<<"$sum  $deb")
        ar p "$libc/$deb" data.tar.xz | tar -xJ --no-same-owner -C "$libc"
    done <<'EOF'
ba4f88f73dbc3ae9055f3c20f4523bfdbaf1ad13ff95e258924f77d20b4fbedf libc6_2.36-9+deb12u14_amd64.deb
0218fc2befcd784c1b0c6292c0a137ce89fad054efaa579ad083bee0f2c01aae libc6-dev_2.36-9+deb12u14_amd64.deb
EOF
    lib=$libc/lib/x86_64-linux-gnu usr=$libc/usr/lib/x86_64-linux-gnu
    ln -s "$lib/libm.so.6" "$libc/link/libm.so"
    cp "$usr"/lib{pthread,dl,rt,util}.a "$libc/link/"
    echo "GROUP ( $lib/libc.so.6 $usr/libc_nonshared.a AS_NEEDED ( $lib/ld-linux-x86-64.so.2 ) )" >"$libc/link/libc.so"
fi

export RUSTFLAGS="-C target-cpu=x86-64-v3 -L native=$libc/link --remap-path-prefix=$cargo_home=cargo --remap-path-prefix=$PWD=jaxe"
export CFLAGS="-ffile-prefix-map=$cargo_home=cargo -ffile-prefix-map=$PWD=jaxe"
export CXXFLAGS=$CFLAGS
CARGO_TARGET_DIR=$target cargo build --release --locked -p jaxe

rm -rf "$target/stage"
stage=$target/stage/jaxe
mkdir -p "$stage/bench"
strip --strip-debug -o "$stage/jaxe" "$target/release/jaxe"
cp README.md KEYBINDS.txt LICENSE AUTHORS.md THIRD-PARTY.md config.example.toml config/mouse-tune.txt "$stage/"
cp -r udev "$stage/udev"
cp -r "$save" "$stage/bench/save"
cp "$notes" "$stage/RELEASE.md"
echo "$version" >"$stage/version.txt"

needs=$(objdump -T "$stage/jaxe" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)
[[ $(printf '%s\n' "$needs" GLIBC_2.36 | sort -V | tail -1) == GLIBC_2.36 ]] || { echo "needs $needs" >&2; exit 1; }
if grep -raq -e "$HOME" -e "$PWD" "$stage"; then echo "a path of this PC is in the package" >&2; exit 1; fi

# The user name of this PC stays out of the archive.
archive=jaxe-linux-v$version.tar.xz
XZ_OPT=-T0 tar -C "$target/stage" --sort=name --owner=0 --group=0 --numeric-owner -cJf "$out/$archive" jaxe
(cd "$out" && sha256sum "$archive" | tee SHA256SUMS.txt)
