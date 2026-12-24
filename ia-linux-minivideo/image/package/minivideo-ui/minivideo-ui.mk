################################################################################
#
# minivideo-ui — janela de pastas em Rust (ia-linux-minivideo/ui-rs)
#
################################################################################

MINIVIDEO_UI_VERSION = 0.5.0
MINIVIDEO_UI_SITE = $(BR2_EXTERNAL_IA_MINIVIDEO_PATH)/../ui-rs
MINIVIDEO_UI_SITE_METHOD = local
# Nunca copia a saída de compilação local (target/).
MINIVIDEO_UI_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = --exclude target
# Sem licença publicada (mesma situação do restante do MiniVideo).
MINIVIDEO_UI_LICENSE = PROPRIETARY
# As telas T, C, U, M, A e D são o código Python de minivideo-tools.
MINIVIDEO_UI_DEPENDENCIES = minivideo-tools

$(eval $(cargo-package))
