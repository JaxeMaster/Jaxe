#!/usr/bin/env bash
# Builds Kerosene as a native mod: target/kerosene/, a folder for the mods folder.
#
#   ./build.sh          build
#   ./build.sh check    build, then run the port's own tests
#
# Needs git, make and g++ 13 or newer (C++17). KEROSENE_SRC=<folder> takes the Kerosene source from a local clone.
set -euo pipefail
cd "$(dirname "$0")"

commit=b811081d50ae3c2062f5ef79d50c26043cdca6e1 # 0.15.0-alpha
url=${KEROSENE_SRC:-https://github.com/ACDevkit/Kerosene}
src=$PWD/target/src
out=$PWD/target/kerosene
sdk=$(cd ../../crates/jaxe-mod/include && pwd)

if [ ! -d "$src/.git" ]; then
    mkdir -p target
    git clone --quiet --no-checkout "$url" "$src"
fi
git -C "$src" cat-file -e "$commit^{commit}" 2>/dev/null || git -C "$src" fetch --quiet origin
git -C "$src" checkout --quiet --force --detach "$commit"
git -C "$src" clean -fdq -e jaxe
git -C "$src" apply "$PWD/kerosene.patch"
mkdir -p "$src/jaxe"
find "$src/jaxe" -mindepth 1 -maxdepth 1 ! -name out -exec rm -rf {} +
cp -r port/. "$src/jaxe/"

make -C "$src/jaxe" -j"$(nproc)" JAXE_SDK="$sdk" all

# A build that is used as the mod itself has the player's settings and saved things in Kerosene/: only what it came with is replaced.
mkdir -p "$out/Kerosene"
find "$out" -mindepth 1 -maxdepth 1 ! -name Kerosene -exec rm -rf {} +
mkdir -p "$out/licenses"
cp "$src/jaxe/out/kerosene/libkerosene.so" "$src/jaxe/out/kerosene/mod.toml" "$out/"
cp -r "$src/data/." "$out/Kerosene/"
sed '/^## Build/,$d' README.md > "$out/README.md"
cp "$src/LICENSE" "$out/licenses/Kerosene-LICENSE.txt"
cp "$src/release/THIRD-PARTY.txt" "$out/licenses/"
cp "$src/sdk/vicehook/LICENSE" "$out/licenses/ViceHook-LICENSE.txt"
cp "$src/sdk/vicehook/NOTICE.md" "$out/licenses/ViceHook-NOTICE.md"
sed -n '/^This software is available under 2 licenses/,/^\*\//p' port/third_party/stb_truetype.h > "$out/licenses/stb_truetype-LICENSE.txt"

if [ "${1:-}" = check ]; then
    rm -rf "$src/jaxe/out/kerosene/Kerosene"
    cp -r "$src/data" "$src/jaxe/out/kerosene/Kerosene"
    make -C "$src/jaxe" JAXE_SDK="$sdk" check
fi
echo "Built $out"
