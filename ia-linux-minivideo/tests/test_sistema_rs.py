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


# ---------- minivideo-modelos ----------

def _modelos(tmp_path):
    m = tmp_path / "ws" / "Modelos"
    for rel, dados in [("downloads/Qwen3-1.7B-Q8_0.gguf", b"GGUF" + b"\0" * 64),
                       ("ggml-small.bin", b"lmgg" + b"\0" * 1024),
                       ("llm/quebrado.gguf", b"<!DOCTYPE html>"),
                       ("rife/x/flownet.param", b"7767517\n1 2\n"),
                       (".oculta/Qwen3-0.6B.gguf", b"GGUF" + b"\0" * 64)]:
        (m / rel).parent.mkdir(parents=True, exist_ok=True)
        (m / rel).write_bytes(dados)
    return str(tmp_path / "ws")


@pytest.mark.parametrize("args", [["catalogo"], ["inventario"], ["inventario", "--json"], ["organizar"],
                                  ["instrucoes", "whisper-small"], ["instrucoes", "qwen3-1.7b"],
                                  ["instrucoes", "rife-v4.6"], ["instrucoes", "wan2.2-ti2v-5b"],
                                  ["instrucoes", "inexistente"]])
def test_modelos_igual(tmp_path, args):
    ws = _modelos(tmp_path)
    r = rs("minivideo-modelos", "--workspace", ws, *args)
    p = py("minivideo_modelos.cli", "--workspace", ws, *args)
    assert r[0] == p[0]
    if "--json" in args:
        assert json.loads(r[1]) == json.loads(p[1])
    else:
        assert r[1] == p[1] and r[2] == p[2]


def test_modelos_catalogo_json_e_organizar_aplicado(tmp_path):
    ws = _modelos(tmp_path)
    assert json.loads(rs("minivideo-modelos", "--workspace", ws, "catalogo", "--json")[1]) == \
        json.loads(py("minivideo_modelos.cli", "--workspace", ws, "catalogo", "--json")[1])
    ws2 = _modelos(tmp_path / "b")
    assert rs("minivideo-modelos", "--workspace", ws, "organizar", "--aplicar")[1] == \
        py("minivideo_modelos.cli", "--workspace", ws2, "organizar", "--aplicar")[1]
    assert sorted(os.listdir(os.path.join(ws, "Modelos", "llm"))) == ["Qwen3-1.7B-Q8_0.gguf", "quebrado.gguf"]


def test_modelos_verificar_igual_ao_python(tmp_path):
    ws, ws2 = _modelos(tmp_path), _modelos(tmp_path / "b")
    a = rs("minivideo-modelos", "--workspace", ws, "verificar")[1]
    assert a == py("minivideo_modelos.cli", "--workspace", ws2, "verificar")[1]
    assert "(calculado)" in a and "(cache)" in rs("minivideo-modelos", "--workspace", ws, "verificar")[1]
    # o cache gravado pelo Rust é lido pelo Python (mesmo arquivo Modelos/.inventario.json)
    assert "(calculado)" not in py("minivideo_modelos.cli", "--workspace", ws, "verificar")[1]


def test_modelos_recomendar_e_painel(tmp_path):
    ws = _modelos(tmp_path)
    assert rs("minivideo-modelos", "--workspace", ws, "recomendar")[1] == \
        py("minivideo_modelos.cli", "--workspace", ws, "recomendar")[1]
    painel = rs("minivideo-modelos", "--workspace", ws, "painel")[1]
    assert painel.startswith("Recomendados para esta máquina:") and "Em Modelos/:" in painel
    assert " *qwen3-1.7b" in painel and "  rife-v4.6" in painel


def test_modelos_calibrar_igual(tmp_path):
    gguf = tmp_path / "m.gguf"
    gguf.write_bytes(b"GGUF" + b"\0" * 32)
    linhas = [{"n_threads": t, "n_gpu_layers": g, "n_prompt": 256 if p else 0, "n_gen": 0 if p else 64,
               "avg_ts": (50.0 + g + t) if p else (5.0 + g / 10 + (1 if t == 6 else 0))}
              for t in (6, 12) for g in (0, 99) for p in (True, False)]
    bench = tmp_path / "llama-bench"
    bench.write_text("#!/bin/sh\ncat <<'EOF'\n" + json.dumps(linhas) + "\nEOF\n")
    bench.chmod(0o755)
    a = ["--workspace", str(tmp_path / "ws"), "calibrar", str(gguf), "--llama-bench", str(bench)]
    r, p = rs("minivideo-modelos", *a, "--saida", str(tmp_path / "r.json")), \
        py("minivideo_modelos.cli", *a, "--saida", str(tmp_path / "p.json"))
    assert r[0] == p[0] == 0
    assert r[1].split(" (")[0] == p[1].split(" (")[0]  # o tempo medido difere
    assert json.loads((tmp_path / "r.json").read_text())["melhor"] == json.loads((tmp_path / "p.json").read_text())["melhor"]


@pytest.mark.skipif(not __import__("shutil").which("curl"), reason="sem curl")
def test_modelos_baixar_com_servidor_local(tmp_path):
    import hashlib
    import http.server
    import threading

    q4, q8 = b"GGUF" + b"4" * 300, b"GGUF" + b"8" * 600
    rotas = {"/api/models/Qwen/Qwen3-1.7B-GGUF/tree/main": json.dumps([
        {"type": "file", "path": "README.md", "size": 10},
        {"type": "file", "path": "Qwen3-1.7B-Q8_0.gguf", "size": 1,
         "lfs": {"oid": hashlib.sha256(q8).hexdigest(), "size": len(q8)}},
        {"type": "file", "path": "Qwen3-1.7B-Q4_K_M.gguf", "size": 1,
         "lfs": {"oid": hashlib.sha256(q4).hexdigest(), "size": len(q4)}},
    ]).encode(), "/Qwen/Qwen3-1.7B-GGUF/resolve/main/Qwen3-1.7B-Q4_K_M.gguf": q4}

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            corpo = rotas.get(self.path)
            self.send_response(200 if corpo is not None else 404)
            self.send_header("Content-Length", str(len(corpo or b"")))
            self.end_headers()
            self.wfile.write(corpo or b"")

        def log_message(self, *a):
            pass

    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    env = {"MINIVIDEO_HTTP_LOCAL": "1", "MINIVIDEO_HF_HOST": f"http://127.0.0.1:{httpd.server_address[1]}"}
    ws = str(tmp_path / "ws")
    llm = os.path.join(ws, "Modelos", "llm")
    try:
        codigo, saida, _ = rs("minivideo-modelos", "--workspace", ws, "baixar", "qwen3-1.7b", env=env)
        assert codigo == 0 and "Qwen3-1.7B-Q4_K_M.gguf (0 MiB) · sha256 " in saida and "Nada foi baixado" in saida
        assert not os.path.exists(llm) or os.listdir(llm) == []
        codigo, saida, _ = rs("minivideo-modelos", "--workspace", ws, "baixar", "qwen3-1.7b", "--confirmar", env=env)
        assert codigo == 0 and "Baixado e conferido" in saida
        assert open(os.path.join(llm, "Qwen3-1.7B-Q4_K_M.gguf"), "rb").read() == q4
        codigo, _, erro = rs("minivideo-modelos", "--workspace", ws, "baixar", "qwen3-1.7b", "--confirmar", env=env)
        assert codigo == 2 and "já existe" in erro
        os.unlink(os.path.join(llm, "Qwen3-1.7B-Q4_K_M.gguf"))
        rotas["/Qwen/Qwen3-1.7B-GGUF/resolve/main/Qwen3-1.7B-Q4_K_M.gguf"] = b"GGUF" + b"x" * 300  # adulterado
        codigo, _, erro = rs("minivideo-modelos", "--workspace", ws, "baixar", "qwen3-1.7b", "--confirmar", env=env)
        assert codigo == 2 and "sha256 não confere" in erro
        assert os.listdir(llm) == []  # nada parcial fica para trás
        assert "CUDA" in rs("minivideo-modelos", "--workspace", ws, "baixar", "wan2.2-ti2v-5b", env=env)[2]
        assert "já vem no ISO" in rs("minivideo-modelos", "--workspace", ws, "baixar", "rife-v4.6", env=env)[2]
        # sem MINIVIDEO_HTTP_LOCAL, http é recusado
        sem = {"MINIVIDEO_HF_HOST": env["MINIVIDEO_HF_HOST"]}
        assert "só HTTPS" in rs("minivideo-modelos", "--workspace", ws, "baixar", "qwen3-1.7b", env=sem)[2]
    finally:
        httpd.shutdown()


def test_catalogo_do_rust_e_o_mesmo_do_python():
    raiz = os.path.join(os.path.dirname(__file__), "..")
    a = open(os.path.join(raiz, "sistema-rs", "dados", "catalogo.json"), "rb").read()
    b = open(os.path.join(raiz, "src", "minivideo_modelos", "catalogo.json"), "rb").read()
    assert a == b, "atualize as duas cópias do catálogo juntas"
