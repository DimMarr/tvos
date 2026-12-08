#!/bin/sh
# Configure output/<board>: external/configs/common.fragment, then
# tvos_<board>_defconfig, assembled into output/<board>/tvos.defconfig.
# `<board>-dev` (amd-dev, intel-dev) is the development variant: the same
# plus external/configs/dev.fragment (boot logs on screen and on the data
# partition, a root shell on the serial port), built in its own
# output/<board>-dev. `-live` after either (intel-live, intel-dev-live)
# adds external/configs/live.fragment: the root built into the kernel as
# an initramfs, and a tvos.iso that boots from Ventoy or a CD.
# TVOS_OUT overrides the output directory.
# TVOS_FRAGMENTS adds fragments of its own, last (space-separated paths,
# relative to the repository): CI sets external/configs/ccache.fragment.
#   tools/configure.sh <board>
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BOARD="$1"
VARIANT="${BOARD%-live}"
BASE="${VARIANT%-dev}"
OUT="${TVOS_OUT:-$ROOT/output/$BOARD}"
CONFIGS="$ROOT/external/configs"
DEFCONFIG="$CONFIGS/tvos_${BASE}_defconfig"
[ -f "$DEFCONFIG" ] || { echo "no board '$BASE' (external/configs/tvos_${BASE}_defconfig)"; exit 1; }
DEV=""
if [ "$VARIANT" != "$BASE" ]; then
    [ "$BASE" = qemu ] && { echo "qemu has no -dev variant: it already has a serial shell and shows everything there (just run-qemu)"; exit 1; }
    DEV="$CONFIGS/dev.fragment"
fi
if [ "$BOARD" != "$VARIANT" ]; then
    [ "$BASE" = qemu ] && { echo "qemu has no -live variant: only the UEFI boards (amd, intel) make an ISO"; exit 1; }
    DEV="$DEV $CONFIGS/live.fragment"
fi
EXTRA=""
for f in ${TVOS_FRAGMENTS:-}; do
    [ -f "$ROOT/$f" ] || { echo "no fragment '$f'"; exit 1; }
    EXTRA="$EXTRA $ROOT/$f"
done
mkdir -p "$OUT"
# shellcheck disable=SC2086
cat "$CONFIGS/common.fragment" "$DEFCONFIG" $DEV $EXTRA > "$OUT/tvos.defconfig"
exec make -C "$ROOT/buildroot" BR2_EXTERNAL="$ROOT/external" O="$OUT" BR2_DEFCONFIG="$OUT/tvos.defconfig" defconfig
