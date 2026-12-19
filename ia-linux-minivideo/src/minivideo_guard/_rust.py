"""Ponte para o binário ``minivideo-guard`` (Rust), que faz a leitura dos
sensores e as decisões do Safety Guard.

Ordem de busca: ``$MINIVIDEO_GUARD_BIN`` → ``minivideo-guard`` no PATH →
``guard-rs/target/release/minivideo-guard`` (desenvolvimento).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from typing import Any, List, Optional

_DEV = os.path.normpath(os.path.join(os.path.dirname(__file__), "..", "..", "guard-rs", "target", "release",
                                     "minivideo-guard"))


class GuardIndisponivel(RuntimeError):
    """O binário do Safety Guard não foi encontrado ou falhou."""


def binario() -> str:
    env = os.environ.get("MINIVIDEO_GUARD_BIN")
    if env:
        return env
    achado = shutil.which("minivideo-guard")
    if achado:
        return achado
    if os.access(_DEV, os.X_OK):
        return _DEV
    raise GuardIndisponivel("binário minivideo-guard não encontrado (compile guard-rs com 'cargo build --release')")


def chamar(args: List[str], entrada: Optional[Any] = None, timeout: float = 30.0) -> Any:
    """Roda o binário e devolve o JSON da saída. Erro do binário vira ValueError (config inválida etc.)."""
    try:
        out = subprocess.run([binario()] + args, input=None if entrada is None else json.dumps(entrada),
                             capture_output=True, text=True, timeout=timeout, check=False)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise GuardIndisponivel(f"minivideo-guard falhou: {exc}") from exc
    if out.returncode == 2:
        msg = out.stderr.strip().splitlines()
        raise ValueError(msg[0].removeprefix("minivideo-guard: ") if msg else "minivideo-guard recusou a entrada")
    if out.returncode not in (0, 1):
        raise GuardIndisponivel(f"minivideo-guard saiu com {out.returncode}: {out.stderr.strip()}")
    return json.loads(out.stdout) if out.stdout.strip() else None
