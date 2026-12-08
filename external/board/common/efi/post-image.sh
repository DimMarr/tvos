#!/bin/sh
# UEFI boards (amd, intel): EFI system partition holding the kernel (EFI
# stub, built-in cmdline), squashfs root, ext4 data partition, assembled by
# genimage into disk.img. Live variants (configs/live.fragment) also get
# tvos.iso: the same kernel, with the root built in, as the EFI boot image
# of an ISO that Ventoy chainloads (and that boots from a CD), and no
# disk.img.
set -eu
BINARIES_DIR="${BINARIES_DIR:?}"
cp "$BINARIES_DIR/bzImage" "$BINARIES_DIR/tvos.efi"
if [ ! -f "$BINARIES_DIR/data.ext4" ]; then
    dd if=/dev/zero of="$BINARIES_DIR/data.ext4" bs=1M count=256 status=none
    "$HOST_DIR/sbin/mkfs.ext4" -q -L data -b 4096 -O verity,quota,project "$BINARIES_DIR/data.ext4"
fi

if grep -qx 'BR2_TARGET_ROOTFS_INITRAMFS=y' "${BR2_CONFIG:?}"; then
    iso="$BINARIES_DIR/iso"
    rm -rf "$iso" "$BINARIES_DIR/efiboot.img" "$BINARIES_DIR/tvos.iso"
    mkdir -p "$iso/EFI/BOOT"
    cp "$BINARIES_DIR/tvos.efi" "$iso/EFI/BOOT/BOOTX64.EFI"
    # El Torito EFI image: a FAT filesystem with the kernel as the default
    # boot path, sized to it with 4 MiB to spare.
    kib=$(( $(stat -c %s "$BINARIES_DIR/tvos.efi") / 1024 + 4096 ))
    "$HOST_DIR/sbin/mkfs.vfat" -C -n TVOS "$iso/efiboot.img" "$kib" >/dev/null
    MTOOLS_SKIP_CHECK=1 "$HOST_DIR/bin/mmd" -i "$iso/efiboot.img" ::/EFI ::/EFI/BOOT
    MTOOLS_SKIP_CHECK=1 "$HOST_DIR/bin/mcopy" -i "$iso/efiboot.img" \
        "$BINARIES_DIR/tvos.efi" ::/EFI/BOOT/BOOTX64.EFI
    # The EFI image is a file of the ISO, not a partition appended after
    # it: an image this large has no size in the boot catalog (16 bits of
    # sectors), and UEFI firmware (EDK2) then takes it to run to the end of
    # the ISO volume, which an appended partition is past. The tree keeps
    # a copy of the kernel at the default path for boot managers that look
    # there (Ventoy).
    "$HOST_DIR/bin/xorriso" -as mkisofs -quiet -o "$BINARIES_DIR/tvos.iso" \
        -V TVOS -R -J \
        -e efiboot.img -no-emul-boot \
        "$iso"
    rm -rf "$iso"
    # No disk.img: its root and data partitions would go unused, and this
    # kernel, the root inside, outgrows the EFI partition.
    exit 0
fi

# Post-image scripts run from Buildroot's top directory.
exec support/scripts/genimage.sh -c "$BR2_EXTERNAL_TVOS_PATH/board/common/efi/genimage.cfg"
