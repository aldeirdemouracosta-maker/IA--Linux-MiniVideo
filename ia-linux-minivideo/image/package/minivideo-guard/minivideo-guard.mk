################################################################################
#
# minivideo-guard — Hardware Safety Guard em Rust (ia-linux-minivideo/guard-rs)
#
################################################################################

MINIVIDEO_GUARD_VERSION = 0.2.0
MINIVIDEO_GUARD_SITE = $(BR2_EXTERNAL_IA_MINIVIDEO_PATH)/../guard-rs
MINIVIDEO_GUARD_SITE_METHOD = local
# Nunca copia a saída de compilação local (target/).
MINIVIDEO_GUARD_OVERRIDE_SRCDIR_RSYNC_EXCLUSIONS = --exclude target
# Sem licença publicada (mesma situação do restante do MiniVideo).
MINIVIDEO_GUARD_LICENSE = PROPRIETARY

$(eval $(cargo-package))
