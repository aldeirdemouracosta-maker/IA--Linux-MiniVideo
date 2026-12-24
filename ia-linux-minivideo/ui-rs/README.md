# minivideo-ui (Rust)

Janela de pastas do IA-Linux MiniVideo. Só usa a biblioteca padrão do Rust, sem crates externos.

- **Terminal:** modo cbreak pelo termios da glibc, teclas CSI/SS3 (xterm e console Linux) e uma tela em memória que só reescreve as linhas que mudaram.
- **Nativo em Rust:** pastas e arquivos, Tab, setas, PgUp/PgDn, Enter, Esc, F1/? (ajuda), P (prévia no mpv), I (ffprobe), G (sensores pelo `minivideo-guard`), D (diagnóstico pelo `minivideo-audit`; R gera o relatório com `minivideo-diagnostico`), A (agentes pelo `minivideo-agentes`), T (terminal de prompt: `minivideo-agentes especialistas planejar`; E executa em segundo plano o mesmo `plano.json` que foi mostrado, gravando o andamento em `Jobs/.ui-job.json`), M (modelos pelo `minivideo-modelos`; B baixa com sha256 conferido), N (nova pasta), R, S (shell) e Q.
  - A barra de cima mostra a GPU e a CPU a cada 2 s (`minivideo-guard sample --json` e `avaliar`).
- **C (assistente de prompts):** cada fala roda `minivideo-prompts turno` com o estado num JSON em `Jobs/`; `/llm` sobe o `llama-server` só em 127.0.0.1 (encerrado ao sair da janela) e o terminal T passa a usar o mesmo Qwen; `/enviar` abre o T com o prompt.
- **U (atualizações):** lê `Ferramentas/_atualizacoes/indice.json` e chama `minivideo-atualizar` (V consulta, Enter instala com confirmação, R reverte, H histórico). Depois de instalar ou reverter, o PATH da janela é refeito. Repositórios sugeridos (que não vêm no ISO, como o stable-diffusion.cpp para gerar vídeo pelo Vulkan e os pesos Wan em GGUF) aparecem como `[sug]` com uma descrição; ferramenta sugerida instala com Enter, modelo sugerido só indica onde baixar.
- Nenhuma tela depende de Python.

```
cargo test && cargo build --release
target/release/minivideo-ui --workspace /tmp/mv
```

Os testes de tela (`tests/test_ui.py`) rodam este binário num pseudo-terminal: o `conftest.py` compila o crate e define `MINIVIDEO_UI_BIN`.
Com `MINIVIDEO_UI_BIN=python`, os mesmos testes rodam a janela antiga em Python.
No ISO, o binário é compilado pelo pacote Buildroot `minivideo-ui`.
