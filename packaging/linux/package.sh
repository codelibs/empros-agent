#!/bin/sh
# Builds the deb, rpm and tar.gz of a statically linked program into target/dist.
# Usage: package.sh <rust target> <deb arch: amd64|arm64> <name arch: x86_64|arm64>
# Needs GNU tar, nfpm, and the program built with: cargo build --release --target <rust target>
set -eu
cd "$(dirname "$0")/../.."
target=$1
ARCH=$2
name_arch=$3
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
export ARCH VERSION

dist=target/dist
rm -rf "$dist"
mkdir -p "$dist/stage"
cp "target/$target/release/empros-agent" "$dist/stage/"

nfpm package -f packaging/linux/nfpm.yaml -p deb -t "$dist/"
nfpm package -f packaging/linux/nfpm.yaml -p rpm -t "$dist/"

name=empros-agent-$VERSION-linux-$name_arch
mkdir "$dist/stage/$name"
cp "$dist/stage/empros-agent" README.md LICENSE dist/empros-agent.service dist/agent-fess.toml "$dist/stage/$name/"
cp dist/agent-linux.toml "$dist/stage/$name/agent.toml"
# Owned by root, not by whoever builds it.
tar --owner=0 --group=0 --numeric-owner -C "$dist/stage" -czf "$dist/$name.tar.gz" "$name"
rm -rf "$dist/stage"
