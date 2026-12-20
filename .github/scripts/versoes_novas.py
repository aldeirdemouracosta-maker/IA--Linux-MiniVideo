"""Relatório semanal: ferramentas acompanhadas pela tecla U com versão nova.

Usa a mesma consulta do ISO (minivideo_atualizacoes) e escreve o corpo da issue em
Markdown na saída padrão. Em $GITHUB_OUTPUT grava novos=<n> e erros=<n>.
"""

import os
import sys
import tempfile

from minivideo_atualizacoes import indice


def main() -> int:
    with tempfile.TemporaryDirectory() as ws:
        doc = indice.atualizar_indice(ws)
    novos = [it for it in doc["itens"] if it.get("novo")]
    erros = [it for it in doc["itens"] if it.get("erro") and not it.get("disponivel")]
    linhas = [f"Consulta automática de {doc['consultado_em']} UTC (mesma lógica da tecla U do ISO).", ""]
    if novos:
        linhas += ["| Ferramenta | Tipo | No ISO | Nova | Data | Página |", "|---|---|---|---|---|---|"]
        for it in novos:
            linhas.append(f"| {it['id']} | {it['tipo']} | {it['instalada']} | **{it['disponivel']}** | "
                          f"{(it.get('data') or '')[:10]} | {it.get('pagina') or ''} |")
        linhas += ["", "Ferramentas do tipo *compilado* só mudam com um ISO novo (versão no pacote Buildroot "
                   "e hash conferido); as do tipo *ferramenta* também podem ser atualizadas pela tecla U."]
    else:
        linhas.append("Nenhuma versão nova.")
    linhas += ["", "<details><summary>Todas as fontes</summary>", "",
               "| Ferramenta | No ISO | Mais recente | Observação |", "|---|---|---|---|"]
    for it in doc["itens"]:
        linhas.append(f"| {it['id']} | {it['instalada'] or '—'} | {it['disponivel'] or '—'} | {it.get('erro') or ''} |")
    linhas += ["", "</details>"]
    if erros:
        linhas += ["", "Fontes que não responderam:"] + [f"- {it['id']}: {it['erro']}" for it in erros]
    print("\n".join(linhas))
    saida = os.environ.get("GITHUB_OUTPUT")
    if saida:
        with open(saida, "a", encoding="utf-8") as fh:
            fh.write(f"novos={len(novos)}\nerros={len(erros)}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
