"""Decisões do Safety Guard: limites configuráveis + histerese.

A avaliação é feita pelo binário Rust ``minivideo-guard avaliar``.
Recebe uma ``Reading`` e devolve um nível. Não executa nada: quem age é
``actions.py``. Sensores indisponíveis nunca disparam limite numérico.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Dict, List, Optional

from . import _rust
from .sensors import Reading

LEVELS = ("normal", "atencao", "reduzir", "pausar", "critico")
NORMAL, ATENCAO, REDUZIR, PAUSAR, CRITICO = range(5)


def load_config(path: Optional[str] = None) -> Dict:
    """Configuração padrão (definida no binário Rust), juntada ao JSON em ``path`` e validada."""
    return _rust.chamar(["config", "--arquivo", path] if path else ["default-config"])


def validate_config(cfg: Dict) -> Dict:
    """Valida ``cfg`` (junto aos padrões) e devolve a versão completa. Inválida → ValueError."""
    return _rust.chamar(["config", "--stdin"], entrada=cfg)


@dataclass
class Decision:
    level: int
    previous: int
    reasons: List[str] = field(default_factory=list)

    @property
    def name(self) -> str:
        return LEVELS[self.level]

    @property
    def changed(self) -> bool:
        return self.level != self.previous

    def to_dict(self) -> dict:
        return {"nivel": self.name, "anterior": LEVELS[self.previous], "motivos": list(self.reasons)}


class GuardPolicy:
    """Limites e histerese avaliados pelo binário Rust; o estado entre amostras fica aqui."""

    def __init__(self, config: Optional[Dict] = None):
        self.config = validate_config(config) if config else load_config()
        self.metric_levels: Dict[str, int] = {}
        self.level = NORMAL
        self._below_count = 0

    def evaluate(self, reading: Reading) -> Decision:
        estado = {"nivel": self.level, "niveis_metrica": dict(self.metric_levels), "abaixo": self._below_count}
        r = _rust.chamar(["avaliar"], entrada={"config": self.config, "estado": estado,
                                               "leitura": {"metrics": dict(reading.metrics)}})
        e = r["estado"]
        self.level = int(e["nivel"])
        self.metric_levels = {k: int(v) for k, v in e["niveis_metrica"].items()}
        self._below_count = int(e["abaixo"])
        d = r["decisao"]
        return Decision(int(d["nivel_num"]), int(d["anterior_num"]), list(d["motivos"]))
