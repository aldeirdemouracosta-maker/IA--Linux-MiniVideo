#!/bin/sh
# testar-ventoy.sh <iso> [log] — instala o Ventoy de verdade numa imagem de disco,
# copia o ISO para a partição exFAT (como o usuário faz com o pendrive) e dá boot
# por UEFI no QEMU. Confere que o sistema subiu a partir do arquivo .iso.
# Requer root (sudo) para loop device e montagem exFAT; só mexe na imagem criada aqui.
set -eu
ISO="$1"
LOG="${2:-./ventoy.log}"
VERSAO=1.1.19
SHA256=7eaa775fc5ecaef75ee81b5f0e98c976560db8e1d4032190ea8d70144da1e4a9
AQUI=$(cd "$(dirname "$0")" && pwd)
TMP=$(mktemp -d "$(dirname "$LOG")/ventoy.XXXXXX")
TMP=$(cd "$TMP" && pwd)
L=""
limpar() {
    mountpoint -q "$TMP/p1" && sudo umount "$TMP/p1"
    [ -n "$L" ] && sudo losetup -d "$L"
    rm -rf "$TMP"
}
trap limpar EXIT

curl -sSL --retry 3 -o "$TMP/ventoy.tar.gz" \
    "https://downloads.sourceforge.net/project/ventoy/v$VERSAO/ventoy-$VERSAO-linux.tar.gz"
echo "$SHA256  $TMP/ventoy.tar.gz" | sha256sum -c -
tar xzf "$TMP/ventoy.tar.gz" -C "$TMP"

truncate -s $(( $(stat -c %s "$ISO") + 512 * 1024 * 1024 )) "$TMP/pendrive.img"
L=$(sudo losetup -f --show -P "$TMP/pendrive.img")
( cd "$TMP/ventoy-$VERSAO" && printf 'y\ny\n' | sudo sh Ventoy2Disk.sh -i "$L" )
mkdir "$TMP/p1"
sudo mount "${L}p1" "$TMP/p1"
sudo mkdir "$TMP/p1/ventoy"
sudo cp "$ISO" "$TMP/p1/minivideo.iso"
# sem menus do Ventoy: entra direto no ISO (o menu do próprio ISO continua)
echo '{"control":[{"VTOY_DEFAULT_IMAGE":"/minivideo.iso"},{"VTOY_MENU_TIMEOUT":"3"},{"VTOY_SECONDARY_BOOT_MENU":"0"}]}' \
    | sudo tee "$TMP/p1/ventoy/ventoy.json" > /dev/null
sudo umount "$TMP/p1"
sudo losetup -d "$L"
L=""

MARCA_FINAL="minivideo-live: raiz" ESPERA_GRUB="${ESPERA_GRUB:-240}" ESPERA_KERNEL="${ESPERA_KERNEL:-600}" \
    "$AQUI/testar-uefi.sh" "$TMP/pendrive.img" disco "$LOG"
grep -a "minivideo-live: sistema encontrado" "$LOG"
grep -a -q "minivideo-live: sistema encontrado em .*(arquivo minivideo.iso)" "$LOG"
