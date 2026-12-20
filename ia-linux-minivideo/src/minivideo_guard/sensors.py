"""Coleta de sensores de GPU — somente leitura, sem root.

A leitura é feita pelo binário Rust ``minivideo-guard`` (guard-rs/);
este módulo mantém a API Python. Nada aqui escreve em sysfs, altera clocks,
voltagens, curva de ventoinha ou firmware. Sensor que não existe ou não
pode ser lido vira ``None`` (indisponível) — nunca um valor inventado.
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import Dict, List, Optional

from . import _rust

# Métricas conhecidas. Toda leitura traz todas as chaves; None = indisponível.
METRICS = (
    "temp_edge_c",
    "temp_hotspot_c",
    "temp_mem_c",
    "load_pct",
    "vram_used_mib",
    "vram_total_mib",
    "power_w",
    "power_cap_w",
    "fan_rpm",
    "fan_pct",
    "sclk_mhz",
    "mclk_mhz",
    "temp_cpu_c",       # CPU (coretemp/k10temp), a mais quente entre núcleos e soquetes
    "temp_cpu_crit_c",  # limite informado pelo próprio processador
)

@dataclass
class GpuDevice:
    id: str  # ex.: "amdgpu:card0", "nvidia:0"
    backend: str
    vendor: str
    pci_device: Optional[str] = None
    pci_slot: Optional[str] = None
    driver: Optional[str] = None
    name: Optional[str] = None
    path: Optional[str] = None  # diretório sysfs do dispositivo


@dataclass
class Reading:
    device_id: str
    backend: str
    timestamp: float
    metrics: Dict[str, Optional[float]]
    errors: List[str] = field(default_factory=list)

    @property
    def unavailable(self) -> List[str]:
        return [k for k in METRICS if self.metrics.get(k) is None]

    def to_dict(self) -> dict:
        return {
            "device_id": self.device_id,
            "backend": self.backend,
            "timestamp": self.timestamp,
            "metrics": dict(self.metrics),
            "unavailable": self.unavailable,
            "errors": list(self.errors),
        }


def empty_metrics() -> Dict[str, Optional[float]]:
    return {k: None for k in METRICS}


class SensorBackend:
    name = "base"

    def discover(self) -> List[GpuDevice]:
        raise NotImplementedError

    def read(self, device: GpuDevice) -> Reading:
        raise NotImplementedError


def _device(d: dict) -> GpuDevice:
    return GpuDevice(**{k: d.get(k) for k in ("id", "backend", "vendor", "pci_device", "pci_slot", "driver",
                                              "name", "path")})


def _reading(d: dict) -> Reading:
    m = empty_metrics()
    m.update({k: d["metrics"].get(k) for k in METRICS})
    return Reading(d["device_id"], d["backend"], d["timestamp"], m, list(d.get("errors", [])))


class _RustBackend(SensorBackend):
    """Descoberta e leitura feitas pelo binário Rust ``minivideo-guard``."""

    def _args(self) -> List[str]:
        return ["--backend", self.name]

    def discover(self) -> List[GpuDevice]:
        return [_device(d) for d in _rust.chamar(["detect", "--json"] + self._args()) or []]

    def read(self, device: GpuDevice) -> Reading:
        dados = _rust.chamar(["sample", "--json", "--device", device.id] + self._args()) or []
        if not dados:
            return Reading(device.id, self.name, time.time(), empty_metrics(),
                           [f"dispositivo {device.id} não respondeu"])
        return _reading(dados[0])


class AmdgpuSysfsBackend(_RustBackend):
    """Lê /sys/class/drm/cardN/device e seu hwmon (driver amdgpu), via Rust.

    Testado com árvore sysfs simulada no layout da Polaris (RX 580);
    validação física na RX 580 depende de rodar ``minivideo-guard detect``
    na máquina alvo.
    """

    name = "amdgpu"

    def __init__(self, sysfs_root: str = "/sys"):
        self.sysfs_root = sysfs_root

    def _args(self) -> List[str]:
        return ["--backend", self.name, "--sysfs-root", self.sysfs_root]


class NvidiaSmiBackend(_RustBackend):
    """NVIDIA via ``nvidia-smi`` (somente consulta), feito pelo binário Rust.

    NÃO validado em hardware NVIDIA. ``nvidia-smi`` não expõe hotspot: fica indisponível.
    """

    name = "nvidia"


def all_backends(sysfs_root: str = "/sys") -> List[SensorBackend]:
    return [AmdgpuSysfsBackend(sysfs_root), NvidiaSmiBackend()]


def discover_all(sysfs_root: str = "/sys") -> List[tuple]:
    """Lista (backend, dispositivo) — cada GPU é tratada como dispositivo independente."""
    found = []
    for backend in all_backends(sysfs_root):
        for dev in backend.discover():
            found.append((backend, dev))
    return found
