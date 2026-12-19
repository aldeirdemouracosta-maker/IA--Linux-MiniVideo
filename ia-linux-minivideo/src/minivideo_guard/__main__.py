"""``python -m minivideo_guard`` repassa para o binário Rust ``minivideo-guard``."""

import os
import sys

from ._rust import GuardIndisponivel, binario

try:
    exe = binario()
except GuardIndisponivel as exc:
    print(exc, file=sys.stderr)
    sys.exit(2)
os.execv(exe, [exe] + sys.argv[1:])
