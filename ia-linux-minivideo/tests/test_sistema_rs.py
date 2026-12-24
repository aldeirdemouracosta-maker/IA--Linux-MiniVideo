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


# ---------- minivideo-agentes ----------

PEDIDOS = [
    "corte 00:00:15 até 00:00:30, retire os silêncios, coloque legendas e melhore para 1080p",
    "remova os silêncios da entrevista e limpe o áudio", "remova o ruído", "remova as pausas",
    "remova o carro do fundo", "troque o fundo por uma praia", "reduza o chiado", "câmera lenta 4x",
    "converta para 720p sem IA", "crie um vídeo de uma floresta", "detecte as cenas", "corte 00:00:30 até 00:00:10",
    "faça algo bonito", "corte o trecho final", "aumente a resolução", "suavize para 60 fps", "transcreva a fala",
    "normalize o volume", "corte 1:02–1:05.5 e deixe em 4K", "deixe em 2160p e em full hd", "converta para 100p",
]


@pytest.mark.parametrize("pedido", PEDIDOS)
def test_agentes_plano_igual(tmp_path, pedido):
    ws = str(tmp_path / "ws")
    r = rs("minivideo-agentes", "--workspace", ws, "plano", pedido)
    assert r == py("minivideo_agents.cli", "--workspace", ws, "plano", pedido)


def test_agentes_listas_iguais(tmp_path):
    ws = str(tmp_path / "ws")
    for args in (["dispositivos"], ["agentes"]):
        assert rs("minivideo-agentes", "--workspace", ws, *args) == py("minivideo_agents.cli", "--workspace", ws, *args)
    assert json.loads(rs("minivideo-agentes", "--workspace", ws, "agentes", "--json")[1]) == \
        json.loads(py("minivideo_agents.cli", "--workspace", ws, "agentes", "--json")[1])
    painel = rs("minivideo-agentes", "--workspace", ws, "painel")[1]
    assert "[OK] Cortador — corta trechos por tempo" in painel and "dispositivo: cpu (cpu)" in painel


def _video(caminho, segundos=4, audio=True):
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10"]
    if audio:
        cmd += ["-f", "lavfi", "-i", "sine=frequency=300:sample_rate=48000"]
    cmd += ["-t", str(segundos), "-c:v", "libx264", "-pix_fmt", "yuv420p"] + (["-c:a", "aac"] if audio else [])
    subprocess.run(cmd + [caminho], check=True)
    return caminho


def _sondar(caminho):
    from minivideo_agents.executor import probe
    return probe(caminho)


@pytest.mark.skipif(not __import__("shutil").which("ffmpeg"), reason="ffmpeg ausente")
def test_agentes_executar_corte_audio_escala_cenas(tmp_path):
    ws = str(tmp_path / "ws")
    os.makedirs(ws + "/Midia")
    src = _video(ws + "/Midia/in.mp4")
    pedido = "corte 00:00:01 até 00:00:03, limpe o áudio, detecte as cenas e converta para 180p sem IA"
    saidas = {}
    for nome, cmd in (("rs", rs), ("py", py)):
        out = f"{ws}/Saidas/{nome}.mp4"
        alvo = "minivideo-agentes" if nome == "rs" else "minivideo_agents.cli"
        codigo, texto, erro = cmd(alvo, "--workspace", ws, "executar", src, pedido, "-o", out, "--job-id", f"t-{nome}",
                                  "--confirmar")
        assert codigo == 0, erro
        assert f"Concluído: {out} (job t-{nome}; log em {ws}/Logs)" in texto
        saidas[nome] = _sondar(out)
        log = [json.loads(linha) for linha in open(f"{ws}/Logs/t-{nome}.agentes.jsonl")]
        assert log[0]["tipo"] == "inicio" and log[-1]["tipo"] == "fim" and log[-1]["ok"]
        assert [e["tipo"] for e in log if e["tipo"] in ("comando", "resultado")] and log[-1]["artefatos"]["cenas"]
        assert open(f"{ws}/Jobs/t-{nome}/cenas.csv").read().startswith("cena,inicio_s\n1,0.000\n")
    r, p = saidas["rs"], saidas["py"]
    assert abs(r["duracao"] - 2.0) < 0.3 and r["altura"] == p["altura"] == 180 and r["audio"]
    assert abs(r["duracao"] - p["duracao"]) < 0.05
    assert open(f"{ws}/Jobs/t-rs/cenas.csv").read() == open(f"{ws}/Jobs/t-py/cenas.csv").read()
    # os mesmos comandos, na mesma ordem
    cmds = {n: [e["cmd"] for e in map(json.loads, open(f"{ws}/Logs/t-{n}.agentes.jsonl")) if e["tipo"] == "comando"]
            for n in ("rs", "py")}
    assert [[a.replace("t-rs", "t-py").replace("/rs.mp4", "/py.mp4") for a in c] for c in cmds["rs"]] == cmds["py"]


@pytest.mark.skipif(not __import__("shutil").which("ffmpeg"), reason="ffmpeg ausente")
def test_agentes_executar_legendas_e_recusas(tmp_path):
    ws = str(tmp_path / "ws")
    os.makedirs(ws + "/Midia")
    os.makedirs(ws + "/Modelos/whisper")
    open(ws + "/Modelos/whisper/ggml-base.bin", "w").close()
    (tmp_path / "bin").mkdir()
    fake = tmp_path / "bin" / "whisper-cli"
    fake.write_text('#!/bin/sh\nwhile [ $# -gt 0 ]; do [ "$1" = "-of" ] && OF="$2"; shift; done\n'
                    'printf "1\\n00:00:00,000 --> 00:00:01,500\\nOlá mundo\\n" > "$OF.srt"\n')
    fake.chmod(0o755)
    env = {"PATH": f"{tmp_path / 'bin'}:{os.environ['PATH']}"}
    src = _video(ws + "/Midia/in.mp4", 2)
    codigo, texto, erro = rs("minivideo-agentes", "--workspace", ws, "executar", src, "coloque legendas", "-o",
                             ws + "/Saidas/leg.mp4", "--job-id", "t2", "--confirmar", env=env)
    assert codigo == 0, erro
    assert os.path.exists(ws + "/Jobs/t2/legenda.srt") and _sondar(ws + "/Saidas/leg.mp4")["video"]
    # vídeo mudo: a etapa de áudio é pulada com nota
    mudo = _video(ws + "/Midia/mudo.mp4", 2, audio=False)
    codigo, texto, _ = rs("minivideo-agentes", "--workspace", ws, "executar", mudo, "reduza o ruído", "-o",
                          ws + "/Saidas/o.mp4", "--job-id", "t4", "--confirmar")
    assert codigo == 0 and "nota: audio: vídeo sem trilha de áudio, etapa ignorada" in texto
    # etapa indisponível: nada roda
    codigo, texto, erro = rs("minivideo-agentes", "--workspace", ws, "executar", src, "crie um vídeo de gatos", "-o",
                             ws + "/Saidas/g.mp4", "--job-id", "t3", "--confirmar")
    assert codigo == 1 and "Falhou: etapa indisponível: gerador (job t3)" in erro
    assert "Bloqueado: Gerador de vídeo" in texto
    # sem --confirmar só explica
    codigo, texto, _ = rs("minivideo-agentes", "--workspace", ws, "executar", src, "reduza o ruído", "-o", ws + "/x.mp4")
    assert codigo == 0 and texto.endswith("Use --confirmar para executar.\n") and not os.path.exists(ws + "/x.mp4")
    # job_id inválido é recusado
    codigo, _, erro = rs("minivideo-agentes", "--workspace", ws, "executar", src, "reduza o ruído", "-o",
                         ws + "/y.mp4", "--job-id", "../fora", "--confirmar")
    assert codigo == 1 and "job_id" in erro


def test_agentes_limpar_igual(tmp_path):
    import time
    for nome, cmd, alvo in (("rs", rs, "minivideo-agentes"), ("py", py, "minivideo_agents.cli")):
        ws = str(tmp_path / nome)
        velho = os.path.join(ws, "Jobs", "esp-velho")
        os.makedirs(os.path.join(velho, "quadros"))
        for arq, dados in (("job.json", b"{}"), ("c1.mp4", b"x" * 2048), ("quadros/00001.png", b"p" * 1024),
                           ("cenas.csv", b"a,b")):
            with open(os.path.join(velho, arq), "wb") as fh:
                fh.write(dados)
        os.makedirs(os.path.join(ws, "Jobs", "esp-novo"))
        open(os.path.join(ws, "Jobs", "esp-novo", "c1.mp4"), "wb").close()
        antigo = time.time() - 10 * 86400
        for raiz, dirs, arquivos in os.walk(velho):
            for n in dirs + arquivos + [""]:
                os.utime(os.path.join(raiz, n), (antigo, antigo))
        a = cmd(alvo, "--workspace", ws, "limpar", "--dias", "7")
        assert "Nada foi apagado" in a[1] and os.path.exists(os.path.join(velho, "c1.mp4"))
        b = cmd(alvo, "--workspace", ws, "limpar", "--dias", "7", "--confirmar")
        assert sorted(os.listdir(velho)) == ["cenas.csv", "job.json"]
        assert os.path.exists(os.path.join(ws, "Jobs", "esp-novo", "c1.mp4"))
        if nome == "rs":
            saida_rs = (a, b)
        else:
            assert (a, b) == saida_rs


# ---------------- especialistas (fase 3c) ----------------

import http.server
import re
import shutil
import threading

needs_ffmpeg = pytest.mark.skipif(not shutil.which("ffmpeg"), reason="ffmpeg ausente")
RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

PEDIDOS_ESP = [
    "cena 1: 00:00:00 até 00:00:01.5 limpe o áudio; cena 2: 00:00:02 até 00:00:03.5 converta para 144p sem IA",
    "retire os silêncios e coloque legendas",
    "corte de 00:00:01 até 00:00:03 e faça câmera lenta",
    "00:00:00 a 00:00:02 interpole para 60 fps depois 00:00:02 a 00:00:04 aumente a resolução para 1080p",
    "gere um vídeo de um gato andando",
    "faça algo bonito",
    "detecte as cenas e normalize o áudio",
    "corte 00:00:03 até 00:00:01",
]


def sem_variaveis(texto):
    """Sem o que muda entre duas chamadas: id do job, RAM e disco livres, caminhos e tempos."""
    texto = re.sub(r"esp-\d{8}-\d{6}(-rep-\d{6})?", "JOB", texto)
    texto = re.sub(r"RAM disponível: [\d.]+ MiB · disco livre: [\d.]+", "RAM · disco", texto)
    texto = re.sub(r"(Concluído em) [\d.]+ s", r"\1 N s", texto)
    return texto


def normalizar_registro(o):
    """job.json/plano.json sem campos que dependem do momento e do caminho de saída."""
    variaveis = {"job_id", "criado_em", "ram_disponivel_mib", "disco_livre_mib", "versoes", "segundos", "saida", "job"}
    if isinstance(o, dict):
        return {k: normalizar_registro(v) for k, v in o.items() if k not in variaveis}
    if isinstance(o, list):
        return [normalizar_registro(x) for x in o]
    if isinstance(o, float) and o == int(o):
        return int(o)
    if isinstance(o, str):
        return re.sub(r"esp-\d{8}-\d{6}", "JOB", o)
    return o


def test_motores_iguais():
    assert rs("minivideo-agentes", "motores") == py("minivideo_agents.cli", "motores")


def test_schemas_embutidos_iguais_e_exportados(tmp_path):
    for nome in ("diretor", "editor", "fiscal", "continuista", "job"):
        a = os.path.join(RAIZ, "sistema-rs", "dados", "schemas", f"{nome}.schema.json")
        b = os.path.join(RAIZ, "src", "minivideo_especialistas", "schemas", f"{nome}.schema.json")
        assert open(a, "rb").read() == open(b, "rb").read(), nome
    codigo, out, _ = rs("minivideo-agentes", "--workspace", str(tmp_path / "ws"), "schemas", "--exportar", str(tmp_path / "s"))
    assert codigo == 0 and len(out.split()) == 5
    assert sorted(os.listdir(tmp_path / "s")) == sorted(f"{n}.schema.json" for n in
                                                        ("diretor", "editor", "fiscal", "continuista", "job"))


@needs_ffmpeg
@pytest.mark.parametrize("pedido", PEDIDOS_ESP)
def test_especialistas_planejar_igual(tmp_path, pedido):
    ws, v = str(tmp_path / "ws"), _video(str(tmp_path / "v.mp4"))
    args = ("--workspace", ws, "especialistas", "planejar", pedido, "--entrada", v, "--orquestrador", "regras")
    a, b = rs("minivideo-agentes", *args), py("minivideo_agents.cli", *args)
    assert a[0] == b[0] == 0, a[2] + b[2]
    assert sem_variaveis(a[1]) == sem_variaveis(b[1])
    a, b = rs("minivideo-agentes", *args, "--json"), py("minivideo_agents.cli", *args, "--json")
    ja, jb = json.loads(a[1]), json.loads(b[1])
    assert normalizar_registro(ja) == normalizar_registro(jb)
    assert set(ja["versoes"]) >= {"minivideo", "ffmpeg", "schemas_sha256"}
    assert ja["versoes"]["schemas_sha256"] == jb["versoes"]["schemas_sha256"]


def test_especialistas_planejar_sem_entrada_igual(tmp_path):
    ws = str(tmp_path / "ws")
    args = ("--workspace", ws, "especialistas", "planejar", "retire os silêncios", "--orquestrador", "regras")
    a, b = rs("minivideo-agentes", *args), py("minivideo_agents.cli", *args)
    assert a[0] == b[0] == 0 and sem_variaveis(a[1]) == sem_variaveis(b[1])


@needs_ffmpeg
def test_especialistas_editar_reproduzir_iguais(tmp_path):
    """Duas cenas: mesmo plano, mesmo job.json, mesmo vídeo; cada versão reproduz o job da outra."""
    ws, v = str(tmp_path / "ws"), _video(str(tmp_path / "v.mp4"))
    pedido = PEDIDOS_ESP[0]
    a = rs("minivideo-agentes", "--workspace", ws, "especialistas", "editar", v, pedido, "-o", str(tmp_path / "rs.mp4"),
           "--orquestrador", "regras", "--confirmar")
    b = py("minivideo_agents.cli", "--workspace", ws, "especialistas", "editar", v, pedido, "-o", str(tmp_path / "py.mp4"),
           "--orquestrador", "regras", "--confirmar")
    assert a[0] == b[0] == 0, a[2] + b[2]
    assert sem_variaveis(a[1]).replace("rs.mp4", "X") == sem_variaveis(b[1]).replace("py.mp4", "X")
    assert "CONTINUÍSTA — veredito: APROVADO" in a[1]
    reg = lambda saida: re.search(r"registro: (\S+)", saida).group(1)
    ja, jb = json.load(open(reg(a[1]))), json.load(open(reg(b[1])))
    assert normalizar_registro(ja) == normalizar_registro(jb)
    assert ja["resultado"]["saida_sha256"] == jb["resultado"]["saida_sha256"]
    r = rs("minivideo-agentes", "--workspace", ws, "especialistas", "reproduzir", reg(b[1]), "-o", str(tmp_path / "r1.mp4"),
           "--confirmar")
    assert r[0] == 0 and "sha256 da saída IGUAL ao job original" in r[1], r[2]
    r = py("minivideo_agents.cli", "--workspace", ws, "especialistas", "reproduzir", reg(a[1]), "-o", str(tmp_path / "r2.mp4"),
           "--confirmar")
    assert r[0] == 0 and "sha256 da saída IGUAL ao job original" in r[1], r[2]
    sem = rs("minivideo-agentes", "--workspace", ws, "especialistas", "reproduzir", reg(a[1]))
    assert sem[0] == 0 and sem[1].endswith("Use --confirmar para executar.\n")


@needs_ffmpeg
def test_especialistas_recusas_iguais(tmp_path):
    ws, v = str(tmp_path / "ws"), _video(str(tmp_path / "v.mp4"))
    vazio = str(tmp_path / "vazio")
    os.makedirs(vazio)
    # sem whisper no PATH: legendas viram objetivo rejeitado e o plano parcial é recusado
    env = {"PATH": vazio + os.pathsep + os.path.dirname(shutil.which("ffmpeg")) + os.pathsep + PASTA}
    args = ("--workspace", ws, "especialistas", "editar", v, "coloque legendas", "-o", str(tmp_path / "s.mp4"),
            "--orquestrador", "regras", "--confirmar")
    a, b = rs("minivideo-agentes", *args, env=env), py("minivideo_agents.cli", *args, env=env)
    assert a[0] == b[0] == 2 and "Recusado: plano parcial" in a[2]
    assert sem_variaveis(a[2]) == sem_variaveis(b[2])
    # registro antigo com a entrada alterada: não reproduz
    ok = rs("minivideo-agentes", "--workspace", ws, "especialistas", "editar", v, "limpe o áudio", "-o",
            str(tmp_path / "ok.mp4"), "--orquestrador", "regras", "--confirmar")
    assert ok[0] == 0, ok[2]
    caminho = re.search(r"registro: (\S+)", ok[1]).group(1)
    with open(v, "ab") as fh:
        fh.write(b"\0")
    a = rs("minivideo-agentes", "--workspace", ws, "especialistas", "reproduzir", caminho, "--confirmar")
    b = py("minivideo_agents.cli", "--workspace", ws, "especialistas", "reproduzir", caminho, "--confirmar")
    assert a[0] == b[0] == 2 and a[2] == b[2] == "Não é possível reproduzir: a entrada mudou desde o job original (sha256 diferente)\n"


@needs_ffmpeg
def test_especialistas_executar_plano_da_janela(tmp_path):
    """Tecla T: o plano mostrado (plano.json) é o que roda, com o mesmo job, e o estado vai para .ui-job.json."""
    ws, v = str(tmp_path / "ws"), _video(str(tmp_path / "v.mp4"))
    p = rs("minivideo-agentes", "--workspace", ws, "especialistas", "planejar", "limpe o áudio", "--entrada", v)
    plano = re.search(r"Plano completo \(JSON validado\): (\S+)", p[1]).group(1)
    job = json.load(open(plano))["job_id"]
    saida = str(tmp_path / "s.mp4")
    r = rs("minivideo-agentes", "--workspace", ws, "especialistas", "executar-plano", plano, "-o", saida, "--estado-ui")
    assert r[0] == 0, r[2]
    estado = json.load(open(os.path.join(ws, "Jobs", ".ui-job.json")))
    assert estado["executando"] is False and estado["msg"] == f"Continuísta: aprovado · concluído: {saida}"
    assert json.load(open(os.path.join(ws, "Jobs", job, "job.json")))["resultado"]["status"] == "concluido"


class _Llm(http.server.BaseHTTPRequestHandler):
    respostas = []

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        texto = _Llm.respostas.pop(0) if _Llm.respostas else "{}"
        corpo = json.dumps({"choices": [{"message": {"content": texto}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(corpo)))
        self.end_headers()
        self.wfile.write(corpo)

    def log_message(self, *a):
        pass


def test_especialistas_llm_local_e_fallback_iguais(tmp_path):
    srv = http.server.HTTPServer(("127.0.0.1", 0), _Llm)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        env = {"MINI_IA_VIDEOS_ORCHESTRATOR_URL": f"http://127.0.0.1:{srv.server_port}/v1",
               "MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT": "5"}
        ws = str(tmp_path / "ws")
        args = ("--workspace", ws, "especialistas", "planejar", "limpe o áudio", "--json")
        base = json.loads(rs("minivideo-agentes", *args, "--orquestrador", "regras")[1])
        d_llm = dict(base["diretor"], origem="llm")
        malicioso = json.dumps({"papel": "diretor", "versao": 1, "pedido": "x", "origem": "llm",
                                "cenas": [{"id": "c1", "descricao": "rm -rf /", "inicio_s": None, "fim_s": None,
                                           "objetivos": ["executar_shell"]}], "criterios": [], "avisos": []})
        saidas = []
        for f, nome in ((rs, "minivideo-agentes"), (py, "minivideo_agents.cli")):
            _Llm.respostas = ["```json\n" + json.dumps(d_llm) + "\n```", json.dumps(base["editor"])]
            ok = json.loads(f(nome, *args, "--orquestrador", "qwen", env=env)[1])
            _Llm.respostas = [malicioso, "isto não é JSON"]
            auto = json.loads(f(nome, *args, "--orquestrador", "auto", env=env)[1])
            _Llm.respostas = [malicioso]
            qwen = f(nome, *args, "--orquestrador", "qwen", env=env)
            saidas.append((ok, auto, qwen))
        (ok, auto, qwen), (ok_py, auto_py, qwen_py) = saidas
        assert ok["diretor"]["origem"] == "llm" and ok["editor"]["origem"] == "llm"
        assert [r["erro"] for r in ok["llm"]] == [None, None]
        assert auto["diretor"]["origem"] == "regras" and auto["llm"][0]["fallback"] == "regras"
        assert [r["erro"] for r in auto["llm"]] == [r["erro"] for r in auto_py["llm"]]
        for x, y in ((ok, ok_py), (auto, auto_py)):
            limpar = lambda reg: normalizar_registro({k: v for k, v in reg.items() if k != "llm"})
            assert limpar(x) == limpar(y)
        assert qwen[0] != 0 and qwen_py[0] != 0 and "executar_shell" in qwen[2]
        r = rs("minivideo-agentes", *args, "--orquestrador", "qwen",
               env={"MINI_IA_VIDEOS_ORCHESTRATOR_URL": "https://api.exemplo.com/v1"})
        assert r[0] != 0
    finally:
        srv.shutdown()


# ---------------- assistente de prompts (fase 3d) ----------------

CONVERSAS = [
    "um barco navegando no mar\n/pronto\n",
    "um cachorro correndo na praia ao pôr do sol, drone, 8 segundos\n2\nxyz\ndrone\npular\n3\n\n\n\n\n\n\n\n\n",
    "uma mulher\ndançando\nnuma festa\n/ficha\n/modelo ltx-2.3\n/modelo\n/novo\num carro antigo\n/pronto\n",
    "/pronto\nnao sei\num robô\n4\n1\n2\n3\n4\n5\n1\n2\n10 s\nchuva\n",
    "vídeo vertical para reels de um bolo de chocolate girando em volta, luz de estúdio, close\n\n\n\n\n\n\n\n\n",
    "um pássaro voando sobre a floresta\n1\n1\n1\n1\n1\n1\n1\n1\nabc\n12\nsangue\n",
    "crianças brincando perto do lago, câmera na mão, tom quente\n/ajuda\n/pronto\n",
]


def conversar(versao, entrada, *args, env=None):
    cmd = ([os.path.join(PASTA, "minivideo-prompts")] if versao == "rs" else
           [sys.executable, "-m", "minivideo_prompts.cli"])
    r = subprocess.run(cmd + ["conversar", *args], input=entrada, capture_output=True, text=True, timeout=60,
                       env={**os.environ, **(env or {})})
    return r.returncode, r.stdout, r.stderr


@pytest.mark.parametrize("entrada", CONVERSAS)
@pytest.mark.parametrize("modelo", ["wan2.2-ti2v-5b", "ltx-2.3"])
def test_prompts_conversa_igual(entrada, modelo):
    a = conversar("rs", entrada, "--modo", "regras", "--modelo", modelo)
    assert a == conversar("py", entrada, "--modo", "regras", "--modelo", modelo)
    assert a[0] == 0 and '"prompt":' in a[1]


def test_prompts_modelos_gerar_e_schemas_iguais(tmp_path):
    assert rs("minivideo-prompts", "modelos") == py("minivideo_prompts.cli", "modelos")
    ficha = tmp_path / "f.json"
    ficha.write_text(json.dumps({"assunto": "um gato", "acao": "pulando", "estilo": "animação 3D", "duracao_s": 7,
                                 "orientacao": "vertical 9:16", "evitar": "texto", "movimento": "panorâmica",
                                 "periodo": "noite", "luz": "neon", "tom": "frio"}))
    for m in ("wan2.2-ti2v-5b", "wan2.1-vace-1.3b", "ltx-2.3"):
        assert rs("minivideo-prompts", "gerar", str(ficha), "--modelo", m) == \
            py("minivideo_prompts.cli", "gerar", str(ficha), "--modelo", m)
    for nome in ("conversa", "prompt", "refino"):
        a = os.path.join(RAIZ, "sistema-rs", "dados", "schemas", f"{nome}.schema.json")
        b = os.path.join(RAIZ, "src", "minivideo_prompts", "schemas", f"{nome}.schema.json")
        assert open(a, "rb").read() == open(b, "rb").read(), nome


def test_prompts_salvar_valido_no_schema_python(tmp_path):
    from minivideo_especialistas import schema
    codigo, out, _ = conversar("rs", "um barco navegando no mar\n/pronto\n", "--modo", "regras", "--salvar", str(tmp_path))
    caminho = out.strip().splitlines()[-1].removeprefix("salvo: ")
    assert codigo == 0 and caminho.startswith(str(tmp_path / "prompts"))
    doc = json.load(open(caminho))
    schema.validate(doc, schema.load("prompt", os.path.join(RAIZ, "src", "minivideo_prompts", "schemas")))
    assert doc["origem"] == "regras" and isinstance(doc["parametros"]["duracao_s"], float)


def test_prompts_llm_local_e_fallback_iguais():
    srv = http.server.HTTPServer(("127.0.0.1", 0), _Llm)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        env = {"MINI_IA_VIDEOS_ORCHESTRATOR_URL": f"http://127.0.0.1:{srv.server_port}/v1",
               "MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT": "5"}
        boa = json.dumps({"ficha": {"assunto": "um farol", "acao": "girando a luz", "estilo": "realista",
                                    "angulo": "drone", "plano": "inventado"}, "pergunta": "E a luz?"})
        resultados = []
        for versao in ("rs", "py"):
            _Llm.respostas = [boa, "não é JSON", json.dumps({"ficha": {}, "pergunta": ""})]
            resultados.append(conversar(versao, "um farol à noite\nluar\n/pronto\n", "--modo", "auto", env=env))
        a, b = resultados
        assert a[0] == b[0] == 0, a[2] + b[2]
        assert a[1] == b[1]
        assert "assistente: E a luz?" in a[1] and "photorealistic" in a[1] and "aerial drone shot" in a[1]
        # modo qwen sem resposta válida: falha (não cai para as regras)
        _Llm.respostas = ["não é JSON"]
        assert conversar("rs", "um farol\n", "--modo", "qwen", env=env)[0] != 0
        # endereço não local: só regras, com aviso
        r = conversar("rs", "um barco no mar\n/pronto\n", env={"MINI_IA_VIDEOS_ORCHESTRATOR_URL": "https://api.exemplo.com/v1"})
        assert r[0] == 0 and "não é local" in r[2]
    finally:
        srv.shutdown()


def test_prompts_turno_da_janela(tmp_path):
    """Tecla C: uma fala por processo, estado em JSON; resultado/salvar/refinar."""
    estado = str(tmp_path / "estado.json")
    turno = lambda *a: json.loads(rs("minivideo-prompts", "--estado", estado, *a)[1])
    t = turno("turno")
    assert t["titulo"].endswith("motor: perguntas guiadas") and t["dialogo"][0]["papel"] == "assistente"
    assert json.loads(rs("minivideo-prompts", "--estado", estado, "resultado")[1])["aviso"] == "Descreva o vídeo primeiro."
    t = turno("turno", "--", "um cachorro correndo na praia")
    assert "assunto    um cachorro" in t["ficha"] and t["prompt"] and t["parametros"] == "1280*704 · 24 fps · 121 quadros"
    t = turno("turno", "--", "/pronto")
    assert t["dialogo"][-1]["texto"].startswith("Pronto!")
    t = turno("turno", "--", "/llm", "Nenhum .gguf em Modelos/llm")
    assert t["dialogo"][-2:] == [{"papel": "usuario", "texto": "/llm"}, {"papel": "assistente", "texto": "Nenhum .gguf em Modelos/llm"}]
    t = turno("resultado", "--refinar")
    assert t["aviso"].startswith("Não foi possível: refino exige o LLM local")
    t = turno("resultado", "--salvar", str(tmp_path / "proj"))
    assert t["salvo"].startswith(str(tmp_path / "proj" / "prompts")) and t["doc"]["formato"] == "minivideo-prompt/1"
