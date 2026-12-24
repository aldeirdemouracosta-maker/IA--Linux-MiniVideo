################################################################################
#
# minivideo-sistema — auditoria, diagnóstico, disco de dados e Wi-Fi em Rust
# (ia-linux-minivideo/sistema-rs)
#
################################################################################

MINIVIDEO_SISTEMA_VERSION = 0.5.0
MINIVIDEO_SISTEMA_SITE = $(BR2_EXTERNAL_IA_MINIVIDEO_PATH)/../sistema-rs
MINIVIDEO_SISTEMA_SITE_METHOD = local
# Nunca copia a saída de compilação local (target/).
MINIVIDEO_SISTEMA_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = --exclude target
# Sem licença publicada (mesma situação do restante do MiniVideo).
MINIVIDEO_SISTEMA_LICENSE = PROPRIETARY

$(eval $(cargo-package))
