# minivideo-sistema (Rust)

Ferramentas de sistema do IA-Linux MiniVideo. Só usam a biblioteca padrão do Rust, sem crates externos.

| Comando | O que faz |
|---|---|
| `minivideo-audit` | Auditoria somente leitura: CPU (AVX, F16C, AVX2), memória, discos, GPUs no sysfs, Vulkan, CUDA, ferramentas, módulos Python, pesos encontrados e os perfis possíveis. Sem root e sem rede. |
| `minivideo-diagnostico` | Relatório do hardware real em `Logs/diagnostico-<data>.txt` e `.json`, com testes curtos de ffmpeg, VA-API, RIFE e Real-ESRGAN, cada um com tempo limite. Sensores lidos pelo `minivideo-guard`. |
| `minivideo-preparar-disco` | Cria a partição de dados MV_DADOS. Só discos inteiros, graváveis e com 8 GiB ou mais; recusa o disco do boot e discos com partição montada; exige root e a frase `APAGAR <nome>`; confere as ferramentas antes do primeiro comando. |
| `minivideo-agentes` | Dispositivos, agentes e disponibilidade real, plano por regras (pedido em português → etapas), execução com FFmpeg/RIFE/Real-ESRGAN/whisper.cpp e limpeza de `Jobs/`. Cada etapa roda sem shell, com limites de tempo, memória (RSS da árvore de processos) e reserva de disco; etapas de GPU rodam sob `minivideo-guard run`. Especialistas (`especialistas planejar/editar/reproduzir`): Diretor, Editor, Fiscal de hardware e Continuísta, com JSON validado pelos schemas embutidos no binário (`schemas --exportar PASTA` grava cópias), LLM local opcional (Qwen3 por `MINI_IA_VIDEOS_ORCHESTRATOR_URL`, só endereços locais, sem proxy) e `job.json` reproduzível. `motores` mostra a matriz CUDA/Vulkan/CPU. |
| `minivideo-modelos` | Catálogo, inventário (formato pelo cabeçalho), organização, sha256 com cache, recomendação pelo hardware, calibração com `llama-bench` e download **só quando pedido** (`baixar --confirmar` ou tecla M → B), pelo `curl`, só HTTPS e com o sha256 publicado pelo Hugging Face conferido antes do nome final. |
| `minivideo-prompts` | Assistente de prompts: diálogo (regras ou Qwen local, resposta validada por schema) → prompt no formato do Wan2.2, Wan2.1 VACE ou LTX-2.3 (`conversar`, `gerar FICHA.json`, `modelos`). A janela usa `turno`/`resultado` com o estado num JSON. |
| `minivideo-atualizar` | Índice de atualizações (GitHub, GitLab, Codeberg/Forgejo, Hugging Face; só HTTPS, pelo `curl`, com ETag), instalação atômica em `Ferramentas/<id>/<versão>` (sha256 conferido, zip extraído com DEFLATE próprio e recusa de `..`/links, teste do binário contra SIGILL, troca do link `atual` por rename), `reverter`, `historico`, `caminhos`, `fontes`, e o ISO novo para `Saidas/` conferido pelo SHA256SUMS assinado (Ed25519, `openssl`). |
| `minivideo-wifi` | Procura redes e conecta. Guarda só a PSK (PBKDF2-HMAC-SHA1, igual ao `wpa_passphrase`), nunca a senha, com permissão 600. |

```
cargo test && cargo build --release
target/release/minivideo-audit
target/release/minivideo-diagnostico --sem-testes
```

- `src/regex.rs` é um motor de expressões regulares pequeno (subconjunto do `re` do Python), usado pelo planejador; sem crates.
- O catálogo de modelos (`dados/catalogo.json`) e as fontes de atualização (`dados/fontes.json`) ficam embutidos no binário; os testes conferem que são iguais aos do Python.
- `src/zip.rs` lê zip (stored/deflate) com DEFLATE e CRC32 próprios; `tests/test_atualizar_rs.py` compara o atualizador com o Python contra o mesmo servidor local.
- Os comandos são executados sem shell e num grupo de processos próprio: no tempo limite, o grupo inteiro é encerrado.
- A saída é a mesma das versões Python (`src/minivideo_audit`, `minivideo_diagnostico`, `minivideo_disco`, `minivideo_rede`, `minivideo_modelos`, `minivideo_agents`).
  - O teste `tests/test_sistema_rs.py` compara as duas lado a lado.
  - O `conftest.py` compila o crate e põe `target/release` no PATH.
- As versões Python ficam no repositório como referência e nos testes (`minivideo-*-py`); o ISO não tem Python desde a fase 4.
- No ISO, os binários são compilados pelo pacote Buildroot `minivideo-sistema`.
