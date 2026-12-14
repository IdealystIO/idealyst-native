#!/bin/sh
# Start a local S3 store (RustFS, the S3 + CDN stand-in) and create the
# demo's bucket, readable by anyone, as a CDN would serve it. Safe to run
# again.
#
# RustFS, as `idealyst configure devcontainer --minio` generates: the
# minio/minio image left Docker Hub in 2026-09. Pinned, because a store's
# on-disk format is what an upgrade breaks.
set -e

NAME=idealyst-ota-rustfs
if ! docker ps --format '{{.Names}}' | grep -qx "$NAME"; then
  if docker ps -a --format '{{.Names}}' | grep -qx "$NAME"; then
    docker start "$NAME" >/dev/null
  else
    docker run -d --name "$NAME" -p 9000:9000 -p 9001:9001 \
      -e RUSTFS_ACCESS_KEY=otatest -e RUSTFS_SECRET_KEY=otatest-secret \
      -e RUSTFS_CONSOLE_ENABLE=true \
      rustfs/rustfs:1.0.7 >/dev/null
  fi
fi
until curl -sf http://localhost:9000/health/ready >/dev/null; do sleep 1; done

. "$(dirname "$0")/s3.env"
aws s3api head-bucket --bucket ota-demo 2>/dev/null || aws s3api create-bucket --bucket ota-demo >/dev/null
aws s3api put-bucket-policy --bucket ota-demo --policy \
  '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"AWS":["*"]},"Action":["s3:GetObject"],"Resource":["arn:aws:s3:::ota-demo/*"]}]}'
echo "RustFS is up: releases at http://localhost:9000/ota-demo/demo (console: http://localhost:9001/rustfs/console/, otatest / otatest-secret)"
