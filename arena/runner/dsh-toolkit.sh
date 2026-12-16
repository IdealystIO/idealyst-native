#!/usr/bin/env bash
# Build the Linux Node + DeepSeek Harness (dsh) tree that the dsh arm mounts
# read-only at /opt/dsh. The runner image has no Node, and its firewall blocks
# npm, so the tree is installed once on the host in a throwaway Node container
# of the runner's Debian release and architecture. The versions default to the
# ones Lumicode runs dsh with. Prints the tree's path. The tree holds no
# credentials: the model key reaches the container only through the
# environment of the run that uses it.
set -euo pipefail

DSH_VERSION=${DSH_VERSION:-0.2.2-rc.5}
NODE_VERSION=${NODE_VERSION:-24.24.0}
out=${ARENA_DSH_TOOLKIT:-$HOME/.cache/arena/dsh-$DSH_VERSION-node$NODE_VERSION}

if [ -x "$out/bin/node" ] && [ -f "$out/lib/node_modules/@deepseek-ai/dsh/lib/bin.js" ]; then
  echo "$out"
  exit 0
fi
mkdir -p "$(dirname "$out")"
staging=$(mktemp -d "$out.XXXXXX")
trap 'rm -rf "$staging"' EXIT
docker run --rm -v "$staging:/out" "node:$NODE_VERSION-trixie-slim" sh -c \
  "npm install --global --no-fund --no-audit --prefix /out @deepseek-ai/dsh@$DSH_VERSION \
   && cp /usr/local/bin/node /out/bin/node" >&2
rm -rf "$out"
mv "$staging" "$out"
trap - EXIT
echo "$out"
