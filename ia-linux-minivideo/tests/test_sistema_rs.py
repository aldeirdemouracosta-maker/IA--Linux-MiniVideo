"""As ferramentas de sistema em Rust (sistema-rs) dão a mesma saída que as versões Python.

Só comandos que não alteram nada: auditoria, diagnóstico sem testes, lista de discos
(com um lsblk falso) e estado do Wi-Fi. As recusas de "preparar" (que apaga o disco)
ficam nos testes unitários do crate, com um executor falso.
"""

import json
import os
import subprocess
import sys

import pytest
from test_disco import LSBLK

PASTA = os.environ.get("MINIVIDEO_SISTEMA_DIR", "")
pytestmark = pytest.mark.skipif(not os.access(os.path.join(PASTA, "minivideo-audit"), os.X_OK),
                                reason="sistema-rs não compilado (sem cargo)")


def estavel(texto):
    """Sem as linhas que mudam entre duas chamadas: data, memória livre e espaço livre."""
    return [l for l in texto.splitlines()
            if not l.startswith(("IA-Linux MiniVideo —", "Mem:", "Swap:", "Disco /", "RAM:"))]


def rs(nome, *args, env=None):
    r = subprocess.run([os.path.join(PASTA, nome), *args], capture_output=True, text=True, timeout=120, check=False,
                       env={**os.environ, **(env or {})})
    return r.returncode, r.stdout, r.stderr


def py(modulo, *args, env=None):
    codigo = f"import sys; from {modulo} import main; sys.exit(main({list(args)!r}))"
    r = subprocess.run([sys.executable, "-c", codigo], capture_output=True, text=True, timeout=120, check=False,
                       env={**os.environ, **(env or {})})
    return r.returncode, r.stdout, r.stderr


def test_audit_texto_e_json_iguais(tmp_path):
    (tmp_path / "w").mkdir()
    (tmp_path / "w" / "ggml-small.bin").write_bytes(b"x" * 10)
    (tmp_path / "w" / "vazio.gguf").write_bytes(b"")
    a = ["--models-dir", str(tmp_path), "--models-dir", str(tmp_path / "nao-existe")]
    assert estavel(rs("minivideo-audit", *a)[1]) == estavel(py("minivideo_audit.audit", *a)[1])
    j_rs = json.loads(rs("minivideo-audit", "--json", *a)[1])
    j_py = json.loads(py("minivideo_audit.audit", "--json", *a)[1])
    for d in (j_rs, j_py):
        d.pop("gerado_em")
        d["memoria"].pop("disponivel_gib")
        for disco in d["disco"]:  # o espaço livre muda entre uma chamada e outra
            disco.pop("livre_gib")
    assert j_rs == j_py
    out = tmp_path / "a.json"
    assert rs("minivideo-audit", "-o", str(out))[0] == 0 and "perfil" in json.loads(out.read_text())
    assert rs("minivideo-audit", "--nao-existe")[0] == 2


def test_diagnostico_relatorio_igual(tmp_path):
    env = {"MINIVIDEO_HOME": str(tmp_path / "home")}
    codigo, saida, _ = rs("minivideo-diagnostico", "--relatorio", "--sem-testes", "--workspace", str(tmp_path / "ws"),
                          env=env)
    assert codigo == 0 and "Relatório:" in saida and "Testes com falha: nenhum" in saida
    logs = tmp_path / "ws" / "Logs"
    txt = next(logs.glob("diagnostico-*.txt")).read_text()
    assert "RESUMO DOS TESTES" in txt and "== auditoria" in txt
    assert json.loads(next(logs.glob("diagnostico-*.json")).read_text())["formato"] == "minivideo-diagnostico/1"
    a = ["--sem-testes", "--workspace", str(tmp_path / "ws")]
    assert estavel(rs("minivideo-diagnostico", *a, env=env)[1]) == \
        estavel(py("minivideo_diagnostico.relatorio", *a, env=env)[1])


def test_lista_de_discos_igual(tmp_path):
    (tmp_path / "lsblk.json").write_text(json.dumps(LSBLK))
    lsblk = tmp_path / "lsblk"
    lsblk.write_text(f"#!/bin/sh\ncat {tmp_path}/lsblk.json\n")
    lsblk.chmod(0o755)
    env = {"PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}"}
    codigo, saida, _ = rs("minivideo-preparar-disco", "listar", env=env)
    assert codigo == 0 and saida == py("minivideo_disco.preparar", "listar", env=env)[1]
    assert "sda" in saida and "PODE PREPARAR" in saida and "deu boot" in saida
    assert rs("minivideo-preparar-disco")[0] == 2  # sem comando: erro de uso, nada roda


def test_wifi_estado_igual(tmp_path):
    a = ["--workspace", str(tmp_path), "estado"]
    assert rs("minivideo-wifi", *a)[1] == py("minivideo_rede.wifi", *a)[1]
    (tmp_path / "Ferramentas" / "_rede").mkdir(parents=True)
    (tmp_path / "Ferramentas" / "_rede" / "wifi.conf").write_text("x")
    assert "Rede guardada: sim" in rs("minivideo-wifi", *a)[1]
    assert rs("minivideo-wifi", "--workspace", str(tmp_path), "esquecer")[1] == "Rede esquecida.\n"
    assert not (tmp_path / "Ferramentas" / "_rede" / "wifi.conf").exists()
