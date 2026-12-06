#!/bin/sh
# Build the lumeo_office wheel and the lumeo-office CLI for linux/x86_64 into wheels-amd64/.
#
# Paper's docx task images only build as linux/amd64 (their wheelhouse ships an x86_64-only
# lxml wheel), so the Lumeo docx treatment needs an x86_64 build. This reuses the aarch64
# bench's builder Dockerfile and build script unchanged (bench/agent-ab/docker/, read only)
# on the linux/amd64 variant of the same pinned base image: on Apple silicon Docker Desktop
# runs the build under Rosetta. Docker's legacy builder (no buildx here) ignores
# --platform when the multi-platform base is already local, so BASE names the amd64
# manifest of the same python:3.13-slim index (eb43ff12...) that Paper's tasks use.
# The amd64 builder image and its cargo caches have their own names, so the aarch64 outputs
# in bench/agent-ab/wheels/ and their caches are never touched.
#
#   sh build_lumeo_amd64.sh            build if the source stamp changed
#   REBUILD=1 sh build_lumeo_amd64.sh  build anyway
#
# Network: Docker Hub (base image), Debian apt, rustup, PyPI (maturin), crates.io.
set -eu
cd "$(dirname "$0")"
HERE=$(pwd)
REPO=$(cd ../.. && pwd)
AB="$REPO/bench/agent-ab/docker"
# Index sha256:eb43ff125d8d58d7449dcba7d336c23bcac412f526d861db493b9994d8010280 -> linux/amd64 manifest:
BASE=python:3.13-slim@sha256:af5bd286051a06b38587d30a8638958f4a2f38381aa80fe859c740af3411bd4d
IMG=agent-ab-builder-amd64:1
OUT="${LUMEO_WHEELS_OUT:-$HERE/wheels-amd64}"  # PowerPoint builds go to wheels-amd64-pptx (see make_lumeo_pptx_treatment.py)
REBUILD=${REBUILD:-0}

# Same source stamp as bench/agent-ab/setup.sh, plus the commit for humans.
STAMP=$( (cd "$REPO" \
          && git rev-parse HEAD:crates HEAD:vendor HEAD:Cargo.lock HEAD:Cargo.toml \
          && git diff HEAD -- crates vendor Cargo.toml Cargo.lock .cargo \
          && git ls-files --others --exclude-standard -- crates vendor) | shasum -a 256 | cut -c1-16)
COMMIT=$(git -C "$REPO" rev-parse HEAD)
DIRTY=$(git -C "$REPO" status --porcelain -- crates vendor Cargo.toml Cargo.lock .cargo | wc -l | tr -d ' ')

mkdir -p "$OUT"
if [ "$REBUILD" != 1 ] && [ -f "$OUT/STAMP" ] && grep -q "^source_stamp $STAMP\$" "$OUT/STAMP" \
   && ls "$OUT"/lumeo_office-*x86_64.whl >/dev/null 2>&1 && [ -x "$OUT/lumeo-office" ]; then
  echo "wheels-amd64 up to date (stamp $STAMP)"; cat "$OUT/STAMP"; exit 0
fi

t0=$(date +%s)
echo "== amd64 builder image $IMG"
docker build --platform linux/amd64 -t "$IMG" --build-arg BASE="$BASE" -f "$AB/builder.Dockerfile" "$AB"
arch=$(docker image inspect "$IMG" --format '{{.Architecture}}')
[ "$arch" = amd64 ] || { echo "builder image is $arch, not amd64" >&2; exit 1; }
t1=$(date +%s)
echo "== building for linux/x86_64 (commit $COMMIT, stamp $STAMP)"
rm -f "$OUT"/lumeo_office-*.whl "$OUT/lumeo-office" "$OUT/STAMP"
docker run --rm --platform linux/amd64 \
  -v "$REPO":/src:ro \
  -v "$OUT":/out \
  -v "$AB/build_lumeo.sh":/build_lumeo.sh:ro \
  -v agent-ab-amd64-cargo-registry:/usr/local/cargo/registry \
  -v agent-ab-amd64-cargo-target:/cache/target \
  "$IMG" sh /build_lumeo.sh
t2=$(date +%s)
{
  echo "commit $COMMIT"
  echo "source_stamp $STAMP"
  echo "uncommitted_source_files $DIRTY"
  echo "platform linux/amd64"
  echo "builder $IMG $(docker image inspect "$IMG" --format '{{.Id}}')"
  echo "built $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "builder_image_seconds $((t1 - t0))"
  echo "compile_seconds $((t2 - t1))"
  (cd "$OUT" && shasum -a 256 lumeo-office lumeo_office-*.whl)
} > "$OUT/STAMP"
cat "$OUT/STAMP"
