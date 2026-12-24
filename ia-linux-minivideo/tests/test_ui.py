import json
import os
import shutil
import subprocess

import pytest

from minivideo_agents.workspace import FOLDERS, Workspace
from minivideo_ui.model import Browser, human_size, kind_of

pyte = pytest.importorskip("pyte")
from tui_harness import DOWN, ENTER, ESC, F1, LEFT, TAB, Tui  # noqa: E402


def test_browser_starts_in_midia_and_stays_inside_workspace(tmp_path):
    ws = Workspace(str(tmp_path / "ws"))
    assert sorted(os.listdir(ws.root)) == sorted(FOLDERS)
    b = Browser(ws)
    assert b.relative_cwd == "Midia" and b.pane == "pastas"
    b.enter()                   # vai para o painel de arquivos
    b.back()                    # na raiz da pasta, volta ao painel de pastas
    assert b.pane == "pastas" and b.relative_cwd == "Midia"
    b.move(-10)
    assert b.relative_cwd == "Projetos"
    b.move(+10)
    assert b.relative_cwd == "Logs"


def test_browser_subfolders_and_new_folder(tmp_path):
    ws = Workspace(str(tmp_path / "ws"))
    b = Browser(ws)
    b.toggle_pane()
    b.new_folder("Aula 01")
    assert b.selected.name == "Aula 01" and b.selected.kind == "pasta"
    b.enter()
    assert b.relative_cwd == os.path.join("Midia", "Aula 01")
    b.back()
    assert b.relative_cwd == "Midia" and b.selected.name == "Aula 01"
    for bad in ("../fora", "a/b", "", ".."):
        with pytest.raises(ValueError):
            b.new_folder(bad)


def test_kinds_sizes_and_default_output(tmp_path):
    assert kind_of("x.MP4", False) == "vídeo" and kind_of("m.gguf", False) == "modelo"
    assert kind_of("d", True) == "pasta" and kind_of("a.xyz", False) == "arquivo"
    assert human_size(512) == "512 B" and human_size(2048) == "2.0 KB"
    ws = Workspace(str(tmp_path / "ws"))
    b = Browser(ws)
    out = b.default_output("/x/aula.mp4")
    assert out.endswith("Saidas/aula_editado.mp4")
    open(out, "w").close()
    assert b.default_output("/x/aula.mp4").endswith("aula_editado_2.mp4")


# ---------- interface real num pseudo-terminal ----------

@pytest.fixture
def ws_with_video(tmp_path):
    ws = Workspace(str(tmp_path / "ws"))
    if shutil.which("ffmpeg"):
        subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10",
                        "-f", "lavfi", "-i", "sine=frequency=300", "-t", "2", "-c:v", "libx264",
                        "-pix_fmt", "yuv420p", "-c:a", "aac", os.path.join(ws.path("Midia"), "clipe.mp4")], check=True)
    else:
        open(os.path.join(ws.path("Midia"), "clipe.mp4"), "wb").close()
    return ws


def test_tui_renders_folders_help_and_navigation(ws_with_video):
    t = Tui(ws_with_video.root)
    try:
        assert t.wait_for("Q Sair")
        screen = t.text()
        assert "IA-Linux MiniVideo" in screen and "Pastas ◄" in screen
        for folder in FOLDERS:
            assert folder in screen
        assert "clipe.mp4" in screen and "vídeo" in screen
        assert "Q Sair" in screen.splitlines()[-1]
        t.send(F1)
        assert "Terminal de prompt" in t.text() or "terminal de prompt" in t.text()
        t.send(ESC)
        t.send(DOWN)
        t.send(DOWN)
        assert " > Ferramentas" in t.text()
        t.send(DOWN)
        assert " > Saidas" in t.text()
        t.send(TAB)
        assert "Saidas ◄" in t.text()
        t.send(LEFT)
        assert "Pastas ◄" in t.text()
    finally:
        t.close()


def test_tui_prompt_terminal_explains_before_running(ws_with_video):
    t = Tui(ws_with_video.root)
    try:
        t.send(TAB)
        t.send("T", 0.8)
        t.send("gere um vídeo de uma praia ao pôr do sol", 0.3)
        t.send(ENTER, 1.0)
        assert t.wait_for("Plano dos especialistas (nada foi executado)")
        screen = t.text()
        assert "DIRETOR" in screen and "REJEITADO c1/gerar_video" in screen
        assert "ferramenta ausente: sd-cli" in screen  # gerador = stable-diffusion.cpp (tecla U)
        assert "planejando" not in screen and "pronto (nada foi executado)" in screen
        t.send("e", 1.0)  # etapa bloqueada: não pode executar
        t.send(ESC)
        assert not os.listdir(ws_with_video.path("Saidas"))
    finally:
        t.close()


@pytest.mark.skipif(not shutil.which("ffmpeg"), reason="ffmpeg ausente")
def test_tui_executes_ffmpeg_job(ws_with_video):
    t = Tui(ws_with_video.root)
    try:
        assert t.wait_for("Q Sair")  # tecla antes da interface abrir se perde (CI mais lenta)
        t.send(TAB)
        t.send("T", 0.8)
        t.send("limpe o áudio", 0.3)
        t.send(ENTER, 1.0)
        assert t.wait_for("Entrada:"), t.text()
        assert "FISCAL DE HARDWARE" in t.text()
        t.send("e", 1.0)
        assert t.wait_for("Continuísta: aprovado", 60)
        assert os.listdir(ws_with_video.path("Saidas")) == ["clipe_editado.mp4"]
    finally:
        t.close()


def test_tui_assistente_de_prompts(ws_with_video):
    t = Tui(ws_with_video.root)
    try:
        t.send("C", 0.8)
        assert t.wait_for("Assistente de prompts")
        assert "motor: perguntas guiadas" in t.text() and "Ficha do vídeo" in t.text()
        t.send("um cachorro correndo na praia", 0.3)
        t.send(ENTER, 0.8)
        assert t.wait_for("Qual estilo?")
        tela = t.text()
        assert "assunto    um cachorro" in tela and "cenario    na praia" in tela
        t.send("drone", 0.3)
        t.send(ENTER, 0.8)
        assert "angulo     aéreo (drone)" in t.text()
        t.send("/pronto", 0.3)
        t.send(ENTER, 0.8)
        assert t.wait_for("Pronto!") and "aerial drone shot" in t.text()
        t.send("/salvar", 0.3)
        t.send(ENTER, 0.8)
        assert t.wait_for("Salvo em Projetos/geral/prompts/")
        salvos = os.listdir(ws_with_video.path("Projetos/geral/prompts"))
        assert len(salvos) == 1 and salvos[0].endswith("-wan2.2-ti2v-5b.json")
        t.send(ESC, 0.8)
        assert "Pastas ◄" in t.text()
    finally:
        t.close()


def test_tui_assistente_envia_ao_terminal_e_llm_sem_modelo(ws_with_video):
    t = Tui(ws_with_video.root)
    try:
        assert t.wait_for("Q Sair")
        t.send(TAB)
        t.send("C", 0.8)
        assert t.wait_for("Assistente de prompts")
        t.send("/llm", 0.3)
        t.send(ENTER, 1.0)
        assert t.wait_for("Nenhum .gguf em Modelos/llm")
        t.send("/enviar", 0.3)
        t.send(ENTER, 0.8)
        assert t.wait_for("Descreva o vídeo primeiro.")
        t.send("uma praia ao pôr do sol", 0.3)
        t.send(ENTER, 0.8)
        t.send("/enviar", 0.3)
        t.send(ENTER, 1.0)
        assert t.wait_for("Plano dos especialistas (nada foi executado)")
        assert "REJEITADO c1/gerar_video" in t.text()
        t.send(ESC, 0.8)
        assert t.wait_for("Assistente de prompts")
        t.send(ESC, 0.8)
        assert not os.listdir(ws_with_video.path("Saidas"))
    finally:
        t.close()


def test_tui_atualizacoes_indice_e_recusas(ws_with_video):
    pasta = os.path.join(ws_with_video.root, "Ferramentas", "_atualizacoes")
    os.makedirs(pasta, exist_ok=True)
    with open(os.path.join(pasta, "indice.json"), "w") as fh:
        json.dump({"formato": "minivideo-indice/1", "consultado_em": "2026-09-24T10:00:00", "itens": [
            {"id": "llama.cpp", "tipo": "compilado", "forja": "github", "repo": "ggml-org/llama.cpp",
             "instalada": "b8117", "disponivel": "b8200", "novo": True, "pagina": "https://github.com/x",
             "data": "2026-09-20", "arquivo": None, "erro": None, "notas": "melhorias no Vulkan"},
            {"id": "auto-editor", "tipo": "ferramenta", "forja": "github", "repo": "WyattBlue/auto-editor",
             "instalada": "31.6.0", "disponivel": "31.6.0", "novo": False, "pagina": "", "data": "",
             "arquivo": None, "erro": None}]}, fh)
    t = Tui(ws_with_video.root)
    try:
        t.send("U", 0.8)
        assert t.wait_for("índice de 2026-09-24T10:00:00")
        tela = t.text()
        assert "[novo] llama.cpp" in tela and "b8117 -> b8200" in tela and "melhorias no Vulkan" in tela
        t.send(ENTER, 0.6)
        assert t.wait_for("Instalar llama.cpp b8200? (s/N)")
        t.send("s", 0.2)
        t.send(ENTER, 0.8)
        assert t.wait_for("próxima versão do ISO")
        t.send(DOWN, 0.4)
        t.send("R", 0.6)
        assert t.wait_for("nenhuma versão instalada")
        t.send(ESC, 0.8)
    finally:
        t.close()


# textos que só aparecem na tela aberta (não na tela principal); "Esc/Enter fecha" é o rodapé das janelas de texto
TELAS = {"?": "Teclas", "i": "Duração:", "a": "Coordenador —", "c": "Assistente de prompts", "u": "Atualizações",
         "m": "Recomendados para esta máquina", "g": "Esc/Enter fecha", "d": "CPU:", "t": "Terminal de prompt",
         "n": "Nova pasta em"}


# nome da janela (OSC 2) em cada tela: o teste de interface do ISO confere por ele
JANELAS = {"?": "Ajuda", "i": "Informações", "a": "Agentes", "c": "Assistente de prompts", "u": "Atualizações",
           "m": "Modelos", "g": "GPU", "d": "Diagnóstico", "t": "Terminal de prompt", "n": "Nova pasta em Midia"}


def test_tui_todas_as_teclas_abrem_e_voltam(ws_with_video, tmp_path):
    """Cada tecla da barra abre a sua tela e Esc volta; P chama o mpv com o arquivo."""
    fake = tmp_path / "bin"
    fake.mkdir()
    (fake / "mpv").write_text(f'#!/bin/sh\necho "$@" > {tmp_path}/mpv.args\n')
    (fake / "mpv").chmod(0o755)
    t = Tui(ws_with_video.root, cols=120, rows=32, env={"PATH": f"{fake}:{os.environ['PATH']}"})
    try:
        assert t.wait_for("Q Sair")
        for titulo in TELAS.values():
            assert titulo not in t.text(), titulo
        for tecla, titulo in TELAS.items():
            t.send(TAB)  # foco na lista de arquivos (clipe.mp4 selecionado)
            t.send(tecla, 1.0)
            assert t.wait_for(titulo, 20), (tecla, t.text())
            assert t.screen.title == f"MiniVideo · {JANELAS[tecla]}", (tecla, t.screen.title)
            for _ in range(3):
                t.send(ESC, 0.5)
            assert t.wait_for("Q Sair", 10), (tecla, t.text())
            assert t.screen.title == "MiniVideo", (tecla, t.screen.title)
        t.send(TAB)
        t.send("p", 2.0)
        assert "clipe.mp4" in (tmp_path / "mpv.args").read_text()
    finally:
        t.close()


def test_tui_previa_com_falha_avisa_e_guarda_o_motivo(ws_with_video, tmp_path):
    """Se o mpv falha, a janela avisa e o motivo fica em Logs/mpv.log (sem sujar a tela)."""
    fake = tmp_path / "bin"
    fake.mkdir()
    (fake / "mpv").write_text('#!/bin/sh\necho "vo: nenhuma saída de vídeo funcionou" >&2\nexit 2\n')
    (fake / "mpv").chmod(0o755)
    t = Tui(ws_with_video.root, cols=120, rows=32, env={"PATH": f"{fake}:{os.environ['PATH']}"})
    try:
        t.send(TAB)
        t.send("p", 2.0)
        assert t.wait_for("A prévia falhou (mpv saiu com 2)", 10), t.text()
        assert "nenhuma saída de vídeo" not in t.text()
        log = open(os.path.join(ws_with_video.path("Logs"), "mpv.log")).read()
        assert "nenhuma saída de vídeo funcionou" in log
    finally:
        t.close()


@pytest.mark.skipif(not os.environ.get("MINIVIDEO_UI_BIN") or not shutil.which("curl"),
                    reason="só a janela em Rust (usa minivideo-modelos e curl)")
def test_tui_m_baixa_modelo_com_sha256(tmp_path):
    """M → B → modelo → s: baixa do 'Hugging Face' (servidor local) e confere o sha256."""
    import hashlib
    import http.server
    import threading

    q4 = b"GGUF" + b"4" * 300
    rotas = {"/api/models/Qwen/Qwen3-0.6B-GGUF/tree/main": json.dumps([
        {"type": "file", "path": "Qwen3-0.6B-Q4_K_M.gguf", "size": 1,
         "lfs": {"oid": hashlib.sha256(q4).hexdigest(), "size": len(q4)}}]).encode(),
        "/Qwen/Qwen3-0.6B-GGUF/resolve/main/Qwen3-0.6B-Q4_K_M.gguf": q4}

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            corpo = rotas.get(self.path)
            self.send_response(200 if corpo is not None else 404)
            self.send_header("Content-Length", str(len(corpo or b"")))
            self.end_headers()
            self.wfile.write(corpo or b"")

        def log_message(self, *a):
            pass

    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)  # só abre a porta; a thread vem depois do fork
    ws = Workspace(str(tmp_path / "ws"))
    t = Tui(ws.root, cols=120, rows=32, env={"MINIVIDEO_HTTP_LOCAL": "1",
                                             "MINIVIDEO_HF_HOST": f"http://127.0.0.1:{httpd.server_address[1]}"})
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    try:
        assert t.wait_for("Q Sair")
        t.send("m")
        assert t.wait_for("B baixar")
        t.send("b")
        assert t.wait_for("Baixar qual modelo?")
        t.send("qwen3-0.6b\r")
        assert t.wait_for("(s/N)")
        assert "Qwen3-0.6B-Q4_K_M.gguf" in t.text()
        t.send("s\r")
        assert t.wait_for("Pronto: Modelos/llm/Qwen3-0.6B-Q4_K_M.gguf")
        assert open(os.path.join(ws.root, "Modelos", "llm", "Qwen3-0.6B-Q4_K_M.gguf"), "rb").read() == q4
    finally:
        t.close()
        httpd.shutdown()


@pytest.mark.skipif(os.environ.get("MINIVIDEO_UI_BIN") == "python", reason="instalação pela janela: só a janela em Rust")
def test_tui_atualizacoes_instala_e_reverte_de_verdade(ws_with_video, tmp_path):
    """V consulta um servidor local, Enter+s instala (sha256 conferido), R volta para o ISO, H mostra."""
    from test_atualizacoes import SCRIPT_V2, Servidor, item_binario
    srv = Servidor()
    try:
        srv.github("o/ferr", "2.0.0", {"ferr-linux": SCRIPT_V2})
        fontes = tmp_path / "fontes.json"
        fontes.write_text(json.dumps({"itens": [item_binario(srv)]}))
        t = Tui(ws_with_video.root, cols=120, rows=32, env={"MINIVIDEO_FONTES": str(fontes), "MINIVIDEO_HTTP_LOCAL": "1"})
        try:
            t.send("U", 0.8)
            assert t.wait_for("sem índice: aperte V")
            t.send("V", 1.5)
            assert t.wait_for("1 novidade(s)")
            assert "[novo] ferr" in t.text() and "1.0.0 -> 2.0.0" in t.text()
            t.send(ENTER, 0.6)
            assert t.wait_for("Instalar ferr 2.0.0? (s/N)")
            t.send("s", 0.2)
            t.send(ENTER, 1.5)
            assert t.wait_for("ferr 2.0.0 ativo. R volta para a versão anterior.")
            atual = os.path.join(ws_with_video.root, "Ferramentas", "ferr", "atual")
            assert os.readlink(atual) == "2.0.0"
            t.send("R", 0.8)
            assert t.wait_for("ferr: agora usando ISO")
            assert not os.path.lexists(atual)
            t.send("H", 0.8)
            assert t.wait_for("acao=reverter")
            assert "acao=instalar" in t.text() and "sha256_publicado=True" in t.text()
            t.send(ESC, 0.6)
            t.send(ESC, 0.8)
        finally:
            t.close()
    finally:
        srv.httpd.shutdown()


@pytest.mark.skipif(os.environ.get("MINIVIDEO_UI_BIN") == "python", reason="sugestões na tecla U: só a janela em Rust")
def test_tui_atualizacoes_sugestoes(ws_with_video, tmp_path):
    """Uma ferramenta sugerida (não vem no ISO) aparece como [sug] com a descrição e Enter instala;
    um modelo sugerido só explica onde baixar."""
    from test_atualizacoes import SCRIPT_V2, Servidor, _zip
    srv = Servidor()
    try:
        srv.github("o/sd", "master-ff4fdbb", {"sd-master-ff4fdbb-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip":
                                              _zip({"sd-cli": SCRIPT_V2, "libstable-diffusion.so": b"x"})})
        srv.rotas["/api/models/o/m"] = {"sha": "0123456789abcdef0123", "lastModified": "2026-09-10"}
        fontes = tmp_path / "fontes.json"
        fontes.write_text(json.dumps({"itens": [
            {"id": "stable-diffusion.cpp", "tipo": "ferramenta", "sugestao": True, "comparar": "tag",
             "descricao": "Gera vídeo em C/C++ pelo Vulkan", "fonte": {"forja": "github", "repo": "o/sd", "host": srv.url},
             "arquivo": "^sd-master-[0-9a-f]+-bin-Linux-Ubuntu-[0-9.]+-x86_64-vulkan\\.zip$", "formato": "zip",
             "binario": "sd-cli", "teste": ["--help"]},
            {"id": "wan-gguf", "tipo": "modelo", "sugestao": True, "descricao": "pesos do Wan",
             "fonte": {"forja": "huggingface", "repo": "o/m", "host": srv.url}}]}))
        t = Tui(ws_with_video.root, cols=140, rows=32, env={"MINIVIDEO_FONTES": str(fontes), "MINIVIDEO_HTTP_LOCAL": "1"})
        try:
            t.send("U", 0.8)
            t.send("V", 1.5)
            assert t.wait_for("1 novidade(s)")
            tela = t.text()
            assert "[sug]  stable-diffusion.cpp" in tela and "sugestão: master-ff4fdbb" in tela
            assert "sugestão: Gera vídeo em C/C++ pelo Vulkan" in tela
            t.send(ENTER, 0.6)
            assert t.wait_for("Instalar stable-diffusion.cpp master-ff4fdbb? (s/N)")
            t.send("s", 0.2)
            t.send(ENTER, 1.5)
            assert t.wait_for("stable-diffusion.cpp master-ff4fdbb ativo")
            bin_ = os.path.join(ws_with_video.root, "Ferramentas", "stable-diffusion.cpp", "atual", "bin", "sd-cli")
            assert os.access(bin_, os.X_OK)
            assert os.path.exists(os.path.join(os.path.dirname(os.path.realpath(bin_)), "libstable-diffusion.so"))
            t.send(DOWN, 0.4)
            t.send(ENTER, 0.8)
            assert t.wait_for("fora do catálogo da tecla M")
            t.send(ESC, 0.8)
        finally:
            t.close()
    finally:
        srv.httpd.shutdown()
