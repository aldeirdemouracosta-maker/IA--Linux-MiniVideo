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
# T, C, U, M e A abrem o código Python (minivideo-tools); D chama minivideo-sistema.
MINIVIDEO_UI_DEPENDENCIES = minivideo-tools minivideo-sistema

$(eval $(cargo-package))
