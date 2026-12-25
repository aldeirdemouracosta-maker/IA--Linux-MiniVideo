#!/bin/sh
# post-build do IA-Linux MiniVideo: remove o que não é vídeo/IA e confere a imagem.
set -eu
TARGET_DIR="$1"

# O ISO é dedicado a vídeo: nenhum serviço da base IA Linux Minimal (ai-core,
# ia-shell) deve estar presente — o defconfig não seleciona esses pacotes. Nem Python:
# desde a fase 4 tudo o que o MiniVideo roda é Rust (ou C/C++ das ferramentas).
# Sobras de pacotes de compilação sem o interpretador (xcbgen do xcb-proto, gi/overrides do
# gobject-introspection; run 51629451162): nada no ISO as usa.
rm -rf "${TARGET_DIR}"/usr/lib/python3.*
for f in usr/bin/ai-core usr/bin/ia-shell usr/bin/python3 usr/bin/minivideo-ui-py; do
    if [ -e "${TARGET_DIR}/${f}" ]; then
        echo "post-build: ${f} não deveria estar no ISO de vídeo" >&2
        exit 1
    fi
done

for f in usr/bin/minivideo-ui usr/bin/minivideo-modelos usr/bin/llama-bench usr/bin/minivideo-agentes usr/bin/minivideo-guard usr/bin/minivideo-audit \
         usr/bin/ffmpeg usr/bin/ffprobe usr/bin/mpv usr/bin/auto-editor usr/bin/rife-ncnn-vulkan usr/bin/realesrgan-ncnn-vulkan \
         usr/bin/whisper-cli usr/bin/llama-server etc/init.d/S30minivideo usr/bin/minivideo-sessao \
         usr/bin/minivideo-prompts usr/bin/minivideo-atualizar usr/bin/minivideo-diagnostico \
         usr/bin/minivideo-preparar-disco usr/bin/minivideo-wifi usr/sbin/wpa_supplicant usr/sbin/iw usr/bin/openssl \
         usr/bin/Xorg usr/bin/xinit usr/bin/fluxbox usr/bin/startfluxbox usr/bin/pcmanfm usr/bin/xterm \
         usr/libexec/minivideo/sessao-grafica etc/minivideo/fluxbox/startup etc/minivideo/fluxbox/overlay \
         usr/bin/xdotool usr/libexec/minivideo/teste-gui etc/init.d/S99testegui; do
    if [ ! -e "${TARGET_DIR}/${f}" ]; then
        echo "post-build: faltando ${f} no rootfs" >&2
        exit 1
    fi
done
# O pacote do Xorg instala /etc/init.d/S40xorg, que sobe um "Xorg :0 vt01" vazio no boot:
# ele ocupa o display e a tela (preta), e a sessão da entrada "Interface" falhava com
# "Server is already active for display 0" (run 36102231453). Quem inicia o X é a minivideo-sessao.
rm -f "${TARGET_DIR}/etc/init.d/S40xorg"
# Drivers do Xorg precisam de ligação preguiçosa: usam símbolos de módulos carregados
# depois (fbdevhw, glamoregl). Com BIND_NOW (RELRO completo) o Xorg diz "no screens found".
for so in "${TARGET_DIR}"/usr/lib/xorg/modules/drivers/*_drv.so; do
    [ -e "$so" ] || continue
    if readelf -d "$so" | grep -qE 'BIND_NOW|FLAGS.*NOW'; then
        echo "post-build: ${so#"${TARGET_DIR}"} ligado com -z now (use BR2_RELRO_PARTIAL)" >&2
        exit 1
    fi
done
# O xterm só usa UTF-8 se o Xlib aceitar o locale: C.UTF-8 aponta para en_US.UTF-8
X11L="${TARGET_DIR}/usr/share/X11/locale"
if [ -d "$X11L" ]; then
    test -f "$X11L/en_US.UTF-8/XLC_LOCALE" && grep -q "^en_US.UTF-8/XLC_LOCALE" "$X11L/locale.dir" \
        && grep -qE "^C.UTF-8[[:space:]]+en_US.UTF-8" "$X11L/locale.alias" || {
        echo "post-build: locale X11 en_US.UTF-8 ou locale.alias ausente (BR2_ENABLE_LOCALE_WHITELIST): acentos quebram no xterm" >&2
        exit 1
    }
fi
# O Fluxbox termina o rótulo no primeiro ")": "(Arquivos (PCManFM))" aparece cortado
if grep -nE '^[[:space:]]*\[[a-z]+\][[:space:]]*\([^)]*\(' "${TARGET_DIR}/etc/minivideo/fluxbox/menu" >&2; then
    echo "post-build: rótulo do menu do Fluxbox com parênteses dentro (acima)" >&2
    exit 1
fi

# Modelos pequenos embutidos (RIFE v4.6, Real-ESRGAN) — o binário do Real-ESRGAN
# exige "models" no caminho.
test -f "${TARGET_DIR}/usr/share/minivideo/modelos/rife/rife-v4.6/flownet.param"
ls "${TARGET_DIR}"/usr/share/minivideo/modelos/realesrgan/models/*.param >/dev/null

mkdir -p "${TARGET_DIR}/data"

# Variante de CPU no arquivo de versão: a tecla U escolhe o ISO novo da mesma variante
ARCH=$(sed -n 's/^BR2_GCC_TARGET_ARCH="\(.*\)"/\1/p' "${BR2_CONFIG}")
sed -i '/^CPU=/d' "${TARGET_DIR}/etc/minivideo-release"
echo "CPU=\"${ARCH}\"" >> "${TARGET_DIR}/etc/minivideo-release"
# Instruções de CPU do ggml (whisper.cpp, llama.cpp), conferidas no código de máquina:
# - nenhuma variante pode ter FMA ou AVX2 (o Xeon E5 v1/v2 não tem: seria SIGILL);
# - a padrão (corei7-avx) não pode ter F16C (o E5 v1 não tem);
# - a ivybridge tem que ter F16C: é o ganho dela (fase 5: números medidos em docs/F16C.md).
OD=$(ls "${HOST_DIR}"/bin/*-buildroot-linux-*-objdump 2>/dev/null | head -1)
OD=${OD:-objdump}
GGML_CPU=0
for f in "${TARGET_DIR}"/usr/lib/libggml*.so* "${TARGET_DIR}"/usr/lib/libwhisper*.so* "${TARGET_DIR}"/usr/lib/libllama*.so* \
         "${TARGET_DIR}"/usr/bin/whisper-cli "${TARGET_DIR}"/usr/bin/llama-server; do
    [ -f "$f" ] && [ ! -L "$f" ] || continue
    d=$("$OD" -d --no-show-raw-insn "$f")
    f16c=$(printf '%s\n' "$d" | grep -cE '\svcvt(ph2ps|ps2ph)\s' || true)
    fma=$(printf '%s\n' "$d" | grep -cE '\svfn?m(add|sub)[a-z0-9]*\s' || true)
    avx2=$(printf '%s\n' "$d" | grep -E '\s(vpbroadcast[bwdq]|vperm[dq]|vperm2i128|vinserti128|vextracti128|vpgather[a-z]*|vpmaskmov[dq]|vps[lr]lv[dq]|vpsravd)\s|\svp[a-z0-9]+\s.*%ymm' \
        | grep -cvE '\s(vptest|vpermil[a-z]*|vperm2f128)\s' || true)
    echo "post-build: ${f#"${TARGET_DIR}"}: F16C=${f16c} FMA=${fma} AVX2=${avx2}"
    if [ "$fma" -gt 0 ] || [ "$avx2" -gt 0 ]; then
        echo "post-build: ${f#"${TARGET_DIR}"} usa FMA/AVX2, que o Xeon E5 v1/v2 não tem" >&2
        exit 1
    fi
    if [ "$ARCH" = corei7-avx ] && [ "$f16c" -gt 0 ]; then
        echo "post-build: ${f#"${TARGET_DIR}"} usa F16C na variante padrão (o Xeon E5 v1 não tem)" >&2
        exit 1
    fi
    case "$f" in
        */libggml-cpu*)
            GGML_CPU=$((GGML_CPU + 1))
            if [ "$ARCH" = ivybridge ] && [ "$f16c" -eq 0 ]; then
                echo "post-build: ${f#"${TARGET_DIR}"} sem F16C na variante ivybridge (o ganho da variante sumiu)" >&2
                exit 1
            fi ;;
    esac
done
# whisper.cpp (libggml-cpu.so.1) e llama.cpp (libggml-cpu.so.0) têm cada um o seu
if [ "$GGML_CPU" -eq 0 ]; then
    echo "post-build: nenhum libggml-cpu para conferir" >&2
    exit 1
fi
echo "post-build: rootfs do IA-Linux MiniVideo conferido"
