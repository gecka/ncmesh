#!/usr/bin/env bash
set -euo pipefail
out=$1
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out/deb" "$out/root" "$out/initrd/bin" "$out/initrd/mod" "$out/initrd/proc" "$out/initrd/sys" "$out/initrd/dev" "$out/initrd/state"
ver=$(apt-cache depends linux-image-virtual | grep -o 'linux-image-[0-9][^ ]*' | head -1 | sed 's/^linux-image-//')
echo "guest kernel: $ver"
(cd "$out/deb" && apt-get download "linux-image-$ver" "linux-modules-$ver")
for deb in "$out"/deb/*.deb; do dpkg-deb -x "$deb" "$out/root"; done
cp "$out/root/boot/vmlinuz-$ver" "$out/vmlinuz"
if [ ! -d "$out/root/lib/modules/$ver" ]; then
  mkdir -p "$out/root/lib"
  ln -s ../usr/lib/modules "$out/root/lib/modules"
fi
depmod -b "$out/root" "$ver"
: > "$out/initrd/modules.list"
for want in virtio_pci virtio_net virtio_blk ext4; do
  deps=$(modprobe -d "$out/root" -S "$ver" --show-depends "$want" 2>&1) || { echo "module $want: $deps"; continue; }
  echo "module $want:"
  echo "$deps" | sed 's/^/    /'
  echo "$deps" | awk '$1 == "insmod" { print $2 }' | while read -r path; do
    name=$(basename "$path")
    plain=${name%.zst}
    if ! grep -qx "/mod/$plain" "$out/initrd/modules.list"; then
      case "$name" in
        *.zst) zstd -q -d -f "$path" -o "$out/initrd/mod/$plain" ;;
        *) cp "$path" "$out/initrd/mod/$plain" ;;
      esac
      echo "/mod/$plain" >> "$out/initrd/modules.list"
    fi
  done
done
cp "$(command -v busybox)" "$out/initrd/bin/busybox"
cp "$here/init" "$out/initrd/init"
chmod +x "$out/initrd/init"
(cd "$out/initrd" && find . | cpio -o -H newc --quiet | gzip -1) > "$out/initrd.img"
ls -l "$out/vmlinuz" "$out/initrd.img"
cat "$out/initrd/modules.list"
