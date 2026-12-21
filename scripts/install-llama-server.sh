#!/usr/bin/env bash
# Download llama.cpp's prebuilt Ubuntu x64 CPU build into DIR and print the
# path of its llama-server. The build is pinned, so evals compare like with
# like and a change in how upstream publishes cannot break them. To upgrade,
# take a build from https://github.com/ggml-org/llama.cpp/releases (they are
# pre-releases, tagged bNNNN) and change both lines below.
set -euo pipefail
tag=b13584
sha256=28f6ec11e4ff76b6e4ab9a75b87e80ae63fb87d6c851aafdea3a3e6a7d483e73

dir=${1:?usage: install-llama-server.sh DIR}
into="$dir/$tag"
archive="$into/llama.tar.gz"
mkdir -p "$into"
curl -fsSL --retry 3 -o "$archive" \
  "https://github.com/ggml-org/llama.cpp/releases/download/$tag/llama-$tag-bin-ubuntu-x64.tar.gz"
echo "$sha256  $archive" | sha256sum --check --quiet >&2
tar -xzf "$archive" -C "$into"
server=$(find "$into" -name llama-server -type f | head -1)
if [ -z "$server" ]; then
  echo "llama.cpp $tag has no llama-server" >&2
  exit 1
fi
echo "llama.cpp $tag" >&2
echo "$server"
