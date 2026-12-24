# minivideo-sistema (Rust)

Ferramentas de sistema do IA-Linux MiniVideo. Só usam a biblioteca padrão do Rust, sem crates externos.

| Comando | O que faz |
|---|---|
| `minivideo-audit` | Auditoria somente leitura: CPU (AVX, F16C, AVX2), memória, discos, GPUs no sysfs, Vulkan, CUDA, ferramentas, módulos Python, pesos encontrados e os perfis possíveis. Sem root e sem rede. |
| `minivideo-diagnostico` | Relatório do hardware real em `Logs/diagnostico-<data>.txt` e `.json`, com testes curtos de ffmpeg, VA-API, RIFE e Real-ESRGAN, cada um com tempo limite. Sensores lidos pelo `minivideo-guard`. |
| `minivideo-preparar-disco` | Cria a partição de dados MV_DADOS. Só discos inteiros, graváveis e com 8 GiB ou mais; recusa o disco do boot e discos com partição montada; exige root e a frase `APAGAR <nome>`; confere as ferramentas antes do primeiro comando. |
| `minivideo-wifi` | Procura redes e conecta. Guarda só a PSK (PBKDF2-HMAC-SHA1, igual ao `wpa_passphrase`), nunca a senha, com permissão 600. |

```
cargo test && cargo build --release
target/release/minivideo-audit
target/release/minivideo-diagnostico --sem-testes
```

- Os comandos são executados sem shell e num grupo de processos próprio: no tempo limite, o grupo inteiro é encerrado.
- A saída é a mesma das versões Python (`src/minivideo_audit`, `minivideo_diagnostico`, `minivideo_disco`, `minivideo_rede`).
  - O teste `tests/test_sistema_rs.py` compara as duas lado a lado.
  - O `conftest.py` compila o crate e põe `target/release` no PATH.
- As versões Python continuam como biblioteca (os agentes usam a auditoria) e como `minivideo-*-py`.
- No ISO, os binários são compilados pelo pacote Buildroot `minivideo-sistema`.
