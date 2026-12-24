"""Telas que ainda rodam em Python, abertas pela janela em Rust (``minivideo-ui``).

Fase 1 da migração: a janela, a navegação, a prévia, as informações, a GPU, a ajuda e a nova
pasta já são nativas em Rust. Esta ponte abre uma tela só — terminal de prompt (T),
assistente (C), atualizações (U), modelos (M), agentes (A) ou diagnóstico (D) — com o mesmo
código da janela Python, e devolve a mensagem final num arquivo JSON (``--estado``).

O job do terminal T continua em segundo plano depois que a tela fecha: um processo separado
grava o andamento em ``Jobs/.ui-job.json`` e a janela em Rust mostra na barra de estado.
"""

from __future__ import annotations

import argparse
import curses
import json
import os
from typing import Dict, Optional

from minivideo_agents.workspace import Workspace

from .app import ELL, App

TELAS = {"terminal": "prompt_terminal", "assistente": "assistente", "atualizacoes": "atualizacoes",
         "modelos": "models_view", "agentes": "agents_view", "diagnostico": "diag_view"}
ESTADO_JOB = ".ui-job.json"


def gravar(caminho: str, doc: Dict) -> None:
    tmp = f"{caminho}.{os.getpid()}.tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(doc, fh, ensure_ascii=False)
    os.replace(tmp, caminho)


def job_ativo(caminho: str) -> bool:
    try:
        with open(caminho, encoding="utf-8") as fh:
            doc = json.load(fh)
        if not doc.get("executando"):
            return False
        os.kill(int(doc.get("pid") or 0), 0)
        return True
    except (OSError, ValueError, TypeError):
        return False


class TelaApp(App):
    """A janela Python reduzida a uma tela; o job do T roda num processo à parte."""

    def start_job(self, plano, saida: str) -> None:
        from minivideo_especialistas import pipeline
        arq = os.path.join(self.ws.jobs, ESTADO_JOB)
        if job_ativo(arq):
            self.msg = "Já existe um job em execução."
            return
        if os.fork():
            self.msg = ""
            return
        # processo do job: sem terminal, sobrevive ao fechamento da tela
        try:
            os.setsid()
            nulo = os.open(os.devnull, os.O_RDWR)
            for fd in (0, 1, 2):
                os.dup2(nulo, fd)
            pid = os.getpid()
            gravar(arq, {"pid": pid, "executando": True,
                         "status": f"Executando job {plano.job_id}" + ELL + " (Logs/ e Jobs/ mostram cada etapa)"})
            try:
                res = pipeline.executar(plano, saida, self.ws)
                if res["status"] == "concluido":
                    c = res.get("continuista") or {}
                    msg = f"Continuísta: {c.get('veredito', '?')} · concluído: {saida}"
                else:
                    msg = f"Falhou ({plano.job_id}): {res.get('erro')}"
            except pipeline.Recusado as exc:
                msg = f"Recusado: {exc}"
            except Exception as exc:  # o job nunca derruba a janela; o motivo vai para a barra
                msg = f"Falhou ({plano.job_id}): {exc}"
            gravar(arq, {"pid": pid, "executando": False, "msg": msg})
        finally:
            os._exit(0)


def posicionar(app: App, pasta: Optional[str], arquivo: Optional[str]) -> None:
    """Abre a tela com a mesma pasta e o mesmo arquivo selecionados na janela em Rust."""
    b = app.b
    if pasta:
        rel = os.path.relpath(os.path.abspath(pasta), app.ws.root)
        topo = rel.split(os.sep)[0]
        if topo in b.folders and not rel.startswith(".."):
            b.folder_idx = b.folders.index(topo)
            b.cwd = os.path.abspath(pasta)
            b.sel = 0
            b.refresh()
    if arquivo:
        b.pane = "arquivos"
        b.sel = next((i for i, e in enumerate(b.entries) if e.name == arquivo), 0)


def main(argv=None) -> int:
    p = argparse.ArgumentParser(prog="python -m minivideo_ui.telas",
                                description="Abre uma tela Python da interface do MiniVideo.")
    p.add_argument("tela", choices=sorted(TELAS))
    p.add_argument("--workspace", help="pasta de trabalho")
    p.add_argument("--pasta", help="pasta aberta na janela")
    p.add_argument("--arquivo", help="nome do arquivo selecionado na pasta")
    p.add_argument("--estado", help="arquivo JSON onde gravar a mensagem final")
    args = p.parse_args(argv)
    os.environ.setdefault("ESCDELAY", "25")
    ws = Workspace(args.workspace)
    from minivideo_atualizacoes.instalador import ativar_path
    ativar_path(ws.root)

    def rodar(scr) -> str:
        app = TelaApp(scr, ws)
        posicionar(app, args.pasta, args.arquivo)
        curses.curs_set(0)
        scr.keypad(True)
        scr.timeout(500)
        try:
            getattr(app, TELAS[args.tela])()
        finally:
            if app.servidor:
                app.servidor.parar()
        return app.msg

    msg = curses.wrapper(rodar)
    if args.estado:
        gravar(args.estado, {"msg": msg})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
