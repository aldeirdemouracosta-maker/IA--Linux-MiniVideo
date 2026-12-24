"""minivideo-atualizar em Rust × Python, contra o mesmo servidor local (GitHub, GitLab, Codeberg, HF).

O Python é rodado pela mesma linha de comando, só com o Cliente liberado para http://127.0.0.1
(o equivalente a MINIVIDEO_HTTP_LOCAL=1 do Rust) e as fontes lidas de MINIVIDEO_FONTES.
"""

import hashlib
import json
import os
import shutil
import subprocess
import sys

import pytest

from test_atualizacoes import SCRIPT_V2, SCRIPT_V3, SIGILL, Servidor, _zip, item_binario

RAIZ = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

PY = """
import os, sys
from minivideo_atualizacoes import cli, forjas, indice
_init = forjas.Cliente.__init__
forjas.Cliente.__init__ = lambda self, timeout=10, permitir_http_local=False: _init(self, timeout, True)
if os.environ.get("MINIVIDEO_FONTES"):
    indice.PACOTE = os.path.dirname(os.environ["MINIVIDEO_FONTES"])
sys.exit(cli.main(sys.argv[1:]))
"""


@pytest.fixture
def srv():
    s = Servidor()
    yield s
    s.httpd.shutdown()


def _env(tmp, fontes, extra=None):
    pasta = os.path.join(tmp, "fontes")
    os.makedirs(pasta, exist_ok=True)
    caminho = os.path.join(pasta, "fontes.json")
    with open(caminho, "w", encoding="utf-8") as fh:
        json.dump({"itens": fontes}, fh)
    env = {**os.environ, "MINIVIDEO_FONTES": caminho, "MINIVIDEO_HTTP_LOCAL": "1", "PYTHONPATH": os.path.join(RAIZ, "src")}
    env.update(extra or {})
    return env


def rs(ws, env, *args):
    r = subprocess.run(["minivideo-atualizar", "--workspace", ws, *args], capture_output=True, text=True, env=env, timeout=120)
    return r.returncode, r.stdout, r.stderr


def py(ws, env, *args):
    r = subprocess.run([sys.executable, "-c", PY, "--workspace", ws, *args], capture_output=True, text=True, env=env, timeout=120)
    return r.returncode, r.stdout, r.stderr


def indice(ws):
    with open(os.path.join(ws, "Ferramentas", "_atualizacoes", "indice.json"), encoding="utf-8") as fh:
        doc = json.load(fh)
    doc.pop("consultado_em")
    return doc


def sem_data(texto):
    return texto.split("\n", 1)[1] if texto.startswith("Consultado em") else texto


def historico(ws):
    with open(os.path.join(ws, "Ferramentas", "_atualizacoes", "historico.jsonl"), encoding="utf-8") as fh:
        return [{k: v for k, v in json.loads(l).items() if k != "em"} for l in fh if l.strip()]


def _plataformas(srv):
    srv.github("o/gh", "v2.0", {"gh-linux": SCRIPT_V2})
    srv.github("o/llama", "v2.0", {})
    srv.github("o/sd", "master-ff4fdbb", {"sd-master-ff4fdbb-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip": b"z"})
    srv.github("o/sd2", "master-0a1b2c3", {"sd-master-0a1b2c3-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip": b"z"})  # repositório próprio: a mesma URL em paralelo daria 304 conforme a ordem
    srv.github("o/nd", "1.5.0", {"nd-linux": SCRIPT_V2, "SHA256SUMS": f"{hashlib.sha256(SCRIPT_V2).hexdigest()}  *nd-linux\n".encode()},
               digest=False)
    soma = hashlib.sha256(b"conteudo").hexdigest()
    srv.rotas["/api/v4/projects/o%2Fgl/releases?per_page=1"] = [{
        "tag_name": "3.1", "released_at": "2026-08-01", "_links": {"self": "p"}, "description": "nota gl",
        "assets": {"links": [{"name": "app-linux", "url": f"{srv.url}/gl/app-linux"},
                             {"name": "SHA256SUMS", "url": f"{srv.url}/gl/SHA256SUMS"}]}}]
    srv.rotas["/gl/SHA256SUMS"] = f"{soma}  app-linux\n".encode()
    srv.rotas["/api/v1/repos/o/cb/releases/latest"] = {
        "tag_name": "v1.2", "html_url": "p", "assets": [{"name": "x.tar.gz", "browser_download_url": "u", "size": 3}]}
    srv.rotas["/api/models/o/m2"] = {"sha": "fedcba9876543210fedc", "lastModified": "2026-09-11"}  # URL própria (ETag)
    srv.rotas["/api/models/o/m"] = {"sha": "0123456789abcdef0123", "lastModified": "2026-09-10"}
    srv.rotas["/api/models/o/m/tree/main"] = [
        {"type": "file", "path": "m.gguf", "size": 10, "lfs": {"oid": "f" * 64, "size": 1000}}]
    h = {"host": srv.url}
    return [
        {"id": "gh", "tipo": "ferramenta", "instalada": "1.9", "fonte": {"forja": "github", "repo": "o/gh", **h},
         "arquivo": "^gh-linux$", "formato": "binario", "binario": "gh"},
        {"id": "nd", "tipo": "ferramenta", "instalada": "1.5.0", "fonte": {"forja": "github", "repo": "o/nd", **h},
         "arquivo": "^nd-linux$", "formato": "binario", "binario": "nd"},
        {"id": "gl", "tipo": "ferramenta", "instalada": "3.0", "fonte": {"forja": "gitlab", "repo": "o/gl", **h},
         "arquivo": "^app-linux$", "formato": "binario", "binario": "app"},
        {"id": "cb", "tipo": "ferramenta", "instalada": "v1.10", "fonte": {"forja": "codeberg", "repo": "o/cb", **h},
         "arquivo": "^nada$", "formato": "binario", "binario": "x"},
        {"id": "modelo hf", "tipo": "modelo", "instalada": "000000000000", "fonte": {"forja": "huggingface", "repo": "o/m", **h}},
        {"id": "sumiu", "tipo": "ferramenta", "fonte": {"forja": "github", "repo": "o/nao-existe", **h}},
        {"id": "estranha", "tipo": "compilado", "fonte": {"forja": "sourcehut", "repo": "o/x"}},
        {"id": "llama", "tipo": "compilado", "instalada": "b8117", "instalada_data": "2026-02-20",
         "fonte": {"forja": "github", "repo": "o/llama", **h}},
        {"id": "sd sugerido", "tipo": "ferramenta", "sugestao": True, "comparar": "tag", "descricao": "gera vídeo",
         "fonte": {"forja": "github", "repo": "o/sd", **h},
         "arquivo": "^sd-master-[0-9a-f]+-bin-Linux-Ubuntu-[0-9.]+-x86_64-vulkan\\.zip$", "formato": "zip", "binario": "sd-cli"},
        {"id": "sd por tag", "tipo": "ferramenta", "comparar": "tag", "instalada": "master-ff4fdbb",
         "fonte": {"forja": "github", "repo": "o/sd2", **h},
         "arquivo": "^sd-master-[0-9a-f]+-bin-Linux-Ubuntu-[0-9.]+-x86_64-vulkan\\.zip$", "formato": "zip", "binario": "sd-cli"},
        {"id": "modelo sugerido", "tipo": "modelo", "sugestao": True, "descricao": "pesos GGUF",
         "fonte": {"forja": "huggingface", "repo": "o/m2", **h}},
    ]


def test_fontes_copiadas_iguais():
    assert "sistema-rs" in (shutil.which("minivideo-atualizar") or "")  # o binário em Rust, não o do Python
    a = open(os.path.join(RAIZ, "src/minivideo_atualizacoes/fontes.json"), "rb").read()
    assert a == open(os.path.join(RAIZ, "sistema-rs/dados/fontes.json"), "rb").read()


def test_verificar_e_listar_iguais_nas_quatro_plataformas(tmp_path, srv):
    fontes = _plataformas(srv)
    env = _env(str(tmp_path), fontes)
    w_rs, w_py = str(tmp_path / "rs"), str(tmp_path / "py")
    c1, o1, e1 = rs(w_rs, env, "verificar")
    c2, o2, e2 = py(w_py, env, "verificar")
    assert (c1, e1) == (c2, e2) == (0, "")
    a, b = indice(w_rs), indice(w_py)
    # mensagens de erro de rede vêm de bibliotecas diferentes: só o começo precisa bater
    for x, y in zip(a["itens"], b["itens"]):
        if x["id"] == "sumiu":
            assert x.pop("erro").startswith("HTTP 404") and y.pop("erro").startswith("HTTP 404")
    assert a == b
    assert sem_data(o1) == sem_data(o2).replace(b["itens"][5].get("erro") or "\0", "")  # mesma linha
    l1, l2 = rs(w_rs, env, "listar"), py(w_py, env, "listar")
    assert l1[0] == l2[0] == 0
    linhas = [l for l in sem_data(l1[1]).splitlines() if "sumiu" not in l]
    assert linhas == [l for l in sem_data(l2[1]).splitlines() if "sumiu" not in l]
    assert any(l.startswith("[novo] gh ") for l in linhas) and any("· sha256 publicado" in l for l in linhas)
    assert any(l.startswith("[sug]  sd sugerido") and "sugestão: master-ff4fdbb" in l for l in linhas), linhas
    assert any(l.startswith("[novo] sd por tag") and "master-ff4fdbb -> master-0a1b2c3" in l for l in linhas), linhas
    assert any(l.startswith("[sug]  modelo sugerido") for l in linhas), linhas
    sug = {i["id"]: i for i in a["itens"]}
    assert sug["sd sugerido"]["novo"] is True and sug["sd sugerido"]["descricao"] == "gera vídeo"
    assert sug["modelo sugerido"]["novo"] is False and sug["modelo sugerido"]["sugestao"] is True
    # o Rust lê o índice gravado pelo Python e vice-versa
    assert sem_data(rs(w_py, env, "listar")[1]) == sem_data(py(w_py, env, "listar")[1])
    assert sem_data(py(w_rs, env, "listar")[1]).replace("HTTP 404: Not Found", "") == \
        sem_data(rs(w_rs, env, "listar")[1]).replace("HTTP 404: Not Found", "")


def test_sem_indice_e_erros_de_uso(tmp_path, srv):
    env = _env(str(tmp_path), [])
    ws = str(tmp_path / "w")
    assert rs(ws, env, "listar")[:2] == py(ws, env, "listar")[:2] == (1, "sem índice: rode 'minivideo-atualizar verificar'\n")
    assert rs(ws, env, "aplicar", "x") == py(ws, env, "aplicar", "x")
    assert rs(ws, env, "reverter", "x") == py(ws, env, "reverter", "x")
    assert rs(ws, env, "historico") == py(ws, env, "historico") == (0, "", "")
    assert rs(ws, env, "caminhos") == py(ws, env, "caminhos") == (0, "\n", "")
    assert rs(ws, env, "instalar")[0] == py(ws, env, "instalar")[0] == 2


def test_etag_igual(tmp_path, srv):
    item = item_binario(srv)
    srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
    env = _env(str(tmp_path), [item])
    ws = str(tmp_path / "w")
    rs(ws, env, "verificar")
    assert indice(ws)["sem_mudanca_304"] == 0
    py(ws, env, "verificar")  # o Python usa o etags.json gravado pelo Rust
    assert indice(ws)["sem_mudanca_304"] == 1
    rs(ws, env, "verificar")
    assert indice(ws)["sem_mudanca_304"] == 1 and indice(ws)["itens"][0]["disponivel"] == "2.0.0"
    api = [h for p, h in srv.pedidos if p == "/repos/o/ferr/releases/latest"]
    assert api[0] is None and api[1] and api[2] == api[1]
    srv.github("o/ferr", "3.0.0", {"ferr-linux": SCRIPT_V3})
    rs(ws, env, "verificar")
    assert indice(ws)["sem_mudanca_304"] == 0 and indice(ws)["itens"][0]["disponivel"] == "3.0.0"


@pytest.mark.parametrize("quem", ["rs", "py"])
def test_instala_troca_e_reverte_igual(tmp_path, srv, quem):
    """Mesma sequência pelos dois; no fim, um reverte o que o outro instalou."""
    item = item_binario(srv)
    env = _env(str(tmp_path), [item])
    saidas = {}
    for nome, f in (("rs", rs), ("py", py)):
        ws = str(tmp_path / nome)
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        f(ws, env, "verificar")
        a = f(ws, env, "aplicar", "ferr")
        srv.github("o/ferr", "3.0.0", {"ferr-linux": SCRIPT_V3})
        f(ws, env, "verificar")
        b = f(ws, env, "aplicar", "ferr")
        c = f(ws, env, "caminhos")
        saidas[nome] = (a, b, c[0], c[1].replace(ws, "WS"), os.readlink(os.path.join(ws, "Ferramentas/ferr/atual")),
                        historico(ws), sorted(os.listdir(os.path.join(ws, "Ferramentas/ferr"))))
    assert saidas["rs"] == saidas["py"]
    assert saidas["rs"][0] == (0, "ferr 2.0.0 ativo (reverter: minivideo-atualizar reverter ferr)\n", "")
    o = json.load(open(tmp_path / "rs/Ferramentas/ferr/3.0.0/origem.json"))
    assert o == json.load(open(tmp_path / "py/Ferramentas/ferr/3.0.0/origem.json"))
    # cruzado: quem reverte é o outro
    outro = py if quem == "rs" else rs
    ws = str(tmp_path / quem)
    assert outro(ws, env, "reverter", "ferr") == (0, "ferr: agora usando 2.0.0\n", "")
    assert os.readlink(os.path.join(ws, "Ferramentas/ferr/atual")) == "2.0.0"
    assert (rs if quem == "rs" else py)(ws, env, "reverter", "ferr") == (0, "ferr: agora usando ISO\n", "")
    assert rs(ws, env, "historico") == py(ws, env, "historico")
    assert rs(ws, env, "reverter", "ferr") == py(ws, env, "reverter", "ferr")
    assert rs(ws, env, "reverter", "ferr")[0] == 2


def _recusas(srv, tmp_path, cenario):
    """Prepara o cenário e devolve (fontes, comandos)."""
    item = item_binario(srv)
    if cenario == "hash_errado":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        return [item], lambda: srv.rotas.__setitem__("/dl/2.0.0/ferr-linux", b"#!/bin/sh\necho adulterado\n")
    if cenario == "sem_hash":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2}, digest=False)
    if cenario == "sigill":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SIGILL})
    if cenario == "glibc":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        item = item_binario(srv, requer={"glibc": "99.0"})
    if cenario == "compilado":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        item = {**item, "tipo": "compilado"}
    if cenario == "modelo":
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        item = {**item, "tipo": "modelo"}
    if cenario == "versao_ruim":
        srv.github("o/ferr", "2.0;rm", {"ferr-linux": SCRIPT_V2})
    if cenario == "sug_modelo":
        srv.rotas["/api/models/o/m"] = {"sha": "0123456789abcdef0123", "lastModified": "2026-09-10"}
        item = {"id": "mm", "tipo": "modelo", "sugestao": True, "fonte": {"forja": "huggingface", "repo": "o/m", "host": srv.url}}
    if cenario == "sem_arquivo":
        srv.github("o/ferr", "3.0.0", {"ferr-windows.zip": b"x"})
    if cenario in ("zip", "zip_mau", "zip_link", "zip_sem_bin", "sug_zip"):
        item = {"id": "zz", "tipo": "ferramenta", "instalada": "1", "fonte": {"forja": "github", "repo": "o/zz", "host": srv.url},
                "arquivo": r"^zz-.*\.zip$", "formato": "zip", "binario": "zz", "teste": ["-h"]}
        if cenario == "sug_zip":  # ferramenta sugerida (não vem no ISO): instala pela primeira vez
            item = {**item, "sugestao": True, "comparar": "tag"}
            del item["instalada"]
            cenario = "zip"
        membros = {"zip": {"zz-ubuntu/": b"", "zz-ubuntu/zz": SCRIPT_V2, "zz-ubuntu/modelo.bin": b"m" * 5000},
                   "zip_mau": {"../../fora": b"x", "zz": SCRIPT_V2},
                   "zip_sem_bin": {"outro": SCRIPT_V2}}.get(cenario)
        if cenario == "zip_link":
            import io
            import zipfile
            buf = io.BytesIO()
            with zipfile.ZipFile(buf, "w") as z:
                info = zipfile.ZipInfo("zz")
                info.external_attr = 0o120777 << 16
                z.writestr(info, "/etc/passwd")
            dados = buf.getvalue()
        else:
            import io
            import zipfile
            buf = io.BytesIO()
            with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as z:
                for n, d in membros.items():
                    info = zipfile.ZipInfo(n)
                    info.external_attr = 0o755 << 16
                    info.compress_type = zipfile.ZIP_DEFLATED
                    z.writestr(info, d)
            dados = buf.getvalue()
        srv.github("o/zz", "2", {"zz-ubuntu.zip": dados})
    return [item], None


@pytest.mark.parametrize("cenario", ["hash_errado", "sem_hash", "sigill", "glibc", "compilado", "modelo", "versao_ruim",
                                     "sem_arquivo", "zip", "zip_mau", "zip_link", "zip_sem_bin", "sug_zip", "sug_modelo"])
def test_aplicar_recusas_e_zip_iguais(tmp_path, srv, cenario):
    fontes, depois = _recusas(srv, tmp_path, cenario)
    env = _env(str(tmp_path), fontes)
    iid = fontes[0]["id"]
    res = {}
    for nome, f in (("rs", rs), ("py", py)):
        ws = str(tmp_path / nome)
        f(ws, env, "verificar")
        if depois:
            depois()
        a = f(ws, env, "aplicar", iid)
        b = f(ws, env, "aplicar", iid, "--aceitar-sem-hash") if cenario == "sem_hash" else None
        pasta = os.path.join(ws, "Ferramentas", iid)
        arvore = sorted(os.path.relpath(os.path.join(r, x), pasta) for r, ds, fs in os.walk(pasta) for x in ds + fs) \
            if os.path.isdir(pasta) else []
        res[nome] = (a, b, arvore, os.path.exists(os.path.join(ws, "fora")),
                     historico(ws) if os.path.exists(os.path.join(ws, "Ferramentas/_atualizacoes/historico.jsonl")) else [],
                     os.listdir(os.path.join(ws, "Ferramentas/_atualizacoes/cache"))
                     if os.path.isdir(os.path.join(ws, "Ferramentas/_atualizacoes/cache")) else [])
        if cenario in ("zip", "sug_zip"):
            assert os.access(os.path.join(pasta, "atual", "bin", "zz"), os.X_OK)
            assert subprocess.run([os.path.join(pasta, "atual", "bin", "zz")], capture_output=True, text=True).stdout == "ferr 2.0.0\n"
    assert res["rs"] == res["py"], cenario
    esperado = {"hash_errado": "sha256 não confere", "sem_hash": "não publicou sha256", "sigill": "SIGILL", "glibc": "glibc >= 99.0",
                "compilado": "próxima versão do ISO", "modelo": "tecla M", "versao_ruim": "caracteres inválidos",
                "sem_arquivo": "sem arquivo para Linux", "zip_mau": "caminho inseguro", "zip_link": "link simbólico",
                "zip_sem_bin": "zz não está no zip", "sug_modelo": "fora do catálogo da tecla M"}.get(cenario)
    if esperado:
        assert esperado in res["rs"][0][2] and res["rs"][0][0] == 2, res["rs"][0]
    else:
        assert res["rs"][0][0] == 0


@pytest.mark.skipif(not shutil.which("openssl"), reason="openssl ausente")
def test_iso_assinado_igual(tmp_path, srv):
    chave, pub = tmp_path / "priv.pem", tmp_path / "pub.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "ed25519", "-out", str(chave)], check=True, capture_output=True)
    subprocess.run(["openssl", "pkey", "-in", str(chave), "-pubout", "-out", str(pub)], check=True, capture_output=True)
    release = tmp_path / "minivideo-release"
    release.write_text('VERSION="0.4.0"\nCPU="ivybridge"\n')
    iso_ivy, iso_pad = b"ISO-IVY" * 1000, b"ISO-PADRAO" * 1000
    somas = (f"{hashlib.sha256(iso_pad).hexdigest()}  ia-linux-minivideo.iso\n"
             f"{hashlib.sha256(iso_ivy).hexdigest()}  ia-linux-minivideo-ivybridge.iso\n").encode()
    (tmp_path / "SHA256SUMS").write_bytes(somas)
    subprocess.run(["openssl", "pkeyutl", "-sign", "-inkey", str(chave), "-rawin", "-in", str(tmp_path / "SHA256SUMS"),
                    "-out", str(tmp_path / "SHA256SUMS.sig")], check=True)
    arquivos = {"ia-linux-minivideo.iso": iso_pad, "ia-linux-minivideo-ivybridge.iso": iso_ivy,
                "SHA256SUMS": somas, "SHA256SUMS.sig": (tmp_path / "SHA256SUMS.sig").read_bytes()}
    srv.rotas["/repos/o/Aldeir/releases?per_page=30"] = [
        {"tag_name": "fabrica-v9.0", "assets": []},
        {"tag_name": "minivideo-v0.5.0", "html_url": "p", "published_at": "", "body": "",
         "assets": [{"name": n, "browser_download_url": f"{srv.url}/dl/r/{n}", "size": len(d)} for n, d in arquivos.items()]}]
    for n, d in arquivos.items():
        srv.rotas[f"/dl/r/{n}"] = d
    item = {"id": "sistema (ISO)", "tipo": "sistema",
            "fonte": {"forja": "github", "repo": "o/Aldeir", "host": srv.url, "tag_prefixo": "minivideo-v"},
            "arquivo": r"^ia-linux-minivideo\.iso$", "arquivo_ivybridge": r"^ia-linux-minivideo-ivybridge\.iso$",
            "somas": "SHA256SUMS", "assinatura": "SHA256SUMS.sig"}
    env = _env(str(tmp_path), [item], {"MINIVIDEO_RELEASE": str(release), "MINIVIDEO_CHAVE_PUBLICA": str(pub)})

    def rodada(f, ws):
        out = []
        f(ws, env, "verificar")
        a = f(ws, env, "aplicar", "sistema (ISO)")
        out.append((a[0], a[1].replace(ws, "WS"), a[2]))
        final = os.path.join(ws, "Saidas/ia-linux-minivideo-ivybridge-0.5.0.iso")
        out.append(open(final, "rb").read() == iso_ivy)
        os.unlink(final)
        srv.rotas["/dl/r/SHA256SUMS"] = somas.replace(b"ivybridge.iso", b"ivybridge.isx")
        out.append(f(ws, env, "aplicar", "sistema (ISO)"))
        srv.rotas["/dl/r/SHA256SUMS"] = somas
        srv.rotas["/dl/r/ia-linux-minivideo-ivybridge.iso"] = b"X" * len(iso_ivy)
        out.append(f(ws, env, "aplicar", "sistema (ISO)"))
        srv.rotas["/dl/r/ia-linux-minivideo-ivybridge.iso"] = iso_ivy
        out.append(sorted(x for x in os.listdir(os.path.join(ws, "Saidas"))))
        out.append(f(ws, {**env, "MINIVIDEO_CHAVE_PUBLICA": str(tmp_path / "nao.pem")}, "aplicar", "sistema (ISO)"))
        h = historico(ws)
        out.append([{k: v.replace(ws, "WS") if isinstance(v, str) else v for k, v in e.items()} for e in h])
        return out

    a, b = rodada(rs, str(tmp_path / "rs")), rodada(py, str(tmp_path / "py"))
    assert a == b
    assert a[0][1].startswith("ISO conferido em WS/Saidas/ia-linux-minivideo-ivybridge-0.5.0.iso")
    assert a[1] is True and "ASSINATURA INVÁLIDA" in a[2][2] and "não confere" in a[3][2] and a[4] == []
    assert "não tem chave pública" in a[5][2] and a[6][0]["assinatura_conferida"] is True
