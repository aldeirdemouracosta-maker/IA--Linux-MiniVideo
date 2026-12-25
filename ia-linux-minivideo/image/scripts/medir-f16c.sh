#!/bin/bash
# medir-f16c.sh — compara as duas variantes de CPU do ISO (padrão = corei7-avx, ivybridge = F16C)
# com as mesmas versões do whisper.cpp e do llama.cpp que vão no ISO, num Linux comum
# (ex.: o Ubuntu do pendrive, no próprio Xeon). Não baixa modelos: passe os arquivos.
#
#   medir-f16c.sh --whisper ggml-base.bin --gguf Qwen3-0.6B-Q8_0.gguf [--pasta DIR] [--threads N]
#
# Precisa de: gcc, g++, cmake, make, curl, tar. Opcional: libopenblas-dev (mede também a padrão
# com OpenBLAS, como no ISO). Baixa só o código-fonte (~60 MB) do GitHub.
# Compila como o Buildroot: GGML_NATIVE=OFF e as instruções vindas só do -march.
set -euo pipefail

WHISPER_VER=1.9.6      # image/package/whisper-cpp/whisper-cpp.mk
LLAMA_VER=b8117        # pacote llama-cpp do Buildroot 2026.08
PASTA="${TMPDIR:-/tmp}/medir-f16c"
THREADS=$(nproc)
WMODEL=""; GGUF=""
while [ $# -gt 0 ]; do
    case "$1" in
        --whisper) shift; WMODEL="$(realpath "$1")" ;;
        --gguf) shift; GGUF="$(realpath "$1")" ;;
        --pasta) shift; PASTA="$1" ;;
        --threads) shift; THREADS="$1" ;;
        -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
        *) echo "medir-f16c: opção desconhecida: $1" >&2; exit 2 ;;
    esac
    shift
done
[ -n "$WMODEL$GGUF" ] || { echo "medir-f16c: passe --whisper MODELO.bin e/ou --gguf MODELO.gguf" >&2; exit 2; }
grep -qw f16c /proc/cpuinfo || { echo "medir-f16c: esta CPU não tem F16C (Xeon E5 v1?): use a variante padrão" >&2; exit 1; }

mkdir -p "$PASTA"; cd "$PASTA"
[ -d "whisper.cpp-$WHISPER_VER" ] || curl -fsSL "https://github.com/ggml-org/whisper.cpp/archive/refs/tags/v$WHISPER_VER.tar.gz" | tar xz
[ -d "llama.cpp-$LLAMA_VER" ] || curl -fsSL "https://github.com/ggml-org/llama.cpp/archive/refs/tags/$LLAMA_VER.tar.gz" | tar xz

compilar() {  # compilar FONTE -march SAIDA [cmake...]
    local src=$1 arch=$2 out=$3; shift 3
    [ -d "$out/bin" ] && return 0
    echo "compilando $out (-march=$arch)..."
    SOURCE_DATE_EPOCH=1 cmake -S "$src" -B "$out" -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DGGML_VULKAN=OFF \
        -DCMAKE_C_FLAGS="-march=$arch -O2" -DCMAKE_CXX_FLAGS="-march=$arch -O2" -DBUILD_SHARED_LIBS=OFF "$@" > "$out.log" 2>&1
    cmake --build "$out" -j"$(nproc)" >> "$out.log" 2>&1
}

echo "CPU: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2-) · threads: $THREADS"
if [ -n "$WMODEL" ]; then
    W="-DWHISPER_BUILD_EXAMPLES=ON -DWHISPER_SDL2=OFF -DWHISPER_CURL=OFF -DWHISPER_BUILD_TESTS=OFF"
    compilar "whisper.cpp-$WHISPER_VER" corei7-avx w-padrao $W
    compilar "whisper.cpp-$WHISPER_VER" ivybridge w-ivybridge $W
    WAV="whisper.cpp-$WHISPER_VER/samples/jfk.wav"
    echo; echo "== whisper.cpp $WHISPER_VER ($(basename "$WMODEL"), jfk.wav, 3 rodadas, ms; menor é melhor)"
    for v in padrao ivybridge; do
        t=""
        for i in 1 2 3; do
            t="$t $(./w-$v/bin/whisper-cli -m "$WMODEL" -f "$WAV" -t "$THREADS" -nt 2>&1 | sed -n 's/.*total time = *\([0-9.]*\) ms.*/\1/p')"
        done
        echo "  $v:$t"
    done
fi
if [ -n "$GGUF" ]; then
    L="-DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_TOOLS=ON -DLLAMA_BUILD_SERVER=OFF -DLLAMA_CURL=OFF"
    compilar "llama.cpp-$LLAMA_VER" corei7-avx l-padrao $L
    compilar "llama.cpp-$LLAMA_VER" ivybridge l-ivybridge $L
    variantes="padrao ivybridge"
    if [ -e /usr/include/x86_64-linux-gnu/cblas.h ] || [ -e /usr/include/cblas.h ]; then
        compilar "llama.cpp-$LLAMA_VER" corei7-avx l-padrao-openblas $L -DGGML_BLAS=ON -DGGML_BLAS_VENDOR=OpenBLAS
        variantes="padrao-openblas $variantes"
    fi
    echo; echo "== llama.cpp $LLAMA_VER ($(basename "$GGUF"), tokens/s; maior é melhor)"
    for v in $variantes; do
        echo "  $v:"
        # a padrão do ISO usa OpenBLAS compilado para Sandy Bridge
        OPENBLAS_CORETYPE=Sandybridge ./l-$v/bin/llama-bench -m "$GGUF" -t "$THREADS" -p 512 -n 64 -r 3 -o md 2>/dev/null \
            | grep -E "pp512|tg64" | awk -F'|' '{gsub(/ /,"",$7); print "    " $7 ": " $8}'
    done
fi
