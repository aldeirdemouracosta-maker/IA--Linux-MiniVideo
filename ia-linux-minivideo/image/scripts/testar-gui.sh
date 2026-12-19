#!/bin/bash
# testar-gui.sh <dir-images> <iso> <dir-saida> — teste da interface gráfica clique a clique.
# Dá boot no ISO com a linha da entrada "1. Interface" + minivideo.teste.gui=1: dentro do ISO, o
# /usr/libexec/minivideo/teste-gui aperta as teclas e o menu (xdotool) e escreve no serial; aqui,
# cada "GUI-FOTO <nome>" vira uma captura da tela da VM (<dir-saida>/gui-NN-<nome>.png).
# Dois discos vazios (1 GiB e 9 GiB) servem para os erros de propósito (preparar disco recusado).
# Sai com 0 só se o ISO escrever "GUI-FIM OK". Requer qemu-system-x86_64, python3 e ImageMagick.
set -u
IMG="$1"; ISO="$2"; OUT="$3"
mkdir -p "$OUT"
LOG="$OUT/gui-serial.log"; : > "$LOG"
TMP=$(mktemp -d)
trap 'kill "$QPID" 2>/dev/null || true; rm -rf "$TMP"' EXIT
truncate -s 1G "$TMP/pequeno.img"
truncate -s 9G "$TMP/grande.img"
ACCEL=""; [ -w /dev/kvm ] && ACCEL="-enable-kvm"

# shellcheck disable=SC2086
qemu-system-x86_64 $ACCEL -m "${MEM:-6G}" -smp 2 -cpu "${QEMU_CPU:-SandyBridge}" -vga std -display none \
    -kernel "$IMG/bzImage" -initrd "$IMG/initrd-live.img" -cdrom "$ISO" \
    -drive file="$TMP/pequeno.img",if=none,id=d0,format=raw -device ide-hd,drive=d0,bus=ide.0 \
    -drive file="$TMP/grande.img",if=none,id=d1,format=raw -device ide-hd,drive=d1,bus=ide.1 \
    -append "console=tty1 console=ttyS0,115200 loglevel=4 minivideo.modo=grafico minivideo.teste.gui=1 minivideo.teste.gui.discos=sda,sdb" \
    -serial "file:$LOG" -monitor "unix:$TMP/mon,server,nowait" &
QPID=$!

monitor() { python3 -c 'import socket,sys,time
s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall((sys.argv[2]+"\n").encode()); time.sleep(1.5)' "$TMP/mon" "$1"; }

n=0; inicio=$(date +%s)
while kill -0 "$QPID" 2>/dev/null; do
    mapfile -t fotos < <(grep -a -o "GUI-FOTO [a-z0-9-]*" "$LOG")
    while [ "$n" -lt "${#fotos[@]}" ]; do
        nome=${fotos[$n]#GUI-FOTO }; n=$((n + 1))
        arq="$OUT/gui-$(printf %02d "$n")-$nome"
        monitor "screendump $arq.ppm" && convert "$arq.ppm" "$arq.png" && rm -f "$arq.ppm"
    done
    grep -a -q "GUI-FIM" "$LOG" && break
    [ $(( $(date +%s) - inicio )) -gt "${TEMPO:-2400}" ] && { echo "testar-gui: tempo esgotado" >&2; break; }
    sleep 0.5
done
tr -d '\r' < "$LOG" | grep -a -o "GUI[:-].*" | grep -v "^GUI-FOTO"
grep -a -q "GUI-FIM OK" "$LOG"
