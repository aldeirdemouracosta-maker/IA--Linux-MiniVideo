# minivideo-guard (Rust)

Hardware Safety Guard do IA-Linux MiniVideo. Só usa a biblioteca padrão do Rust, sem crates externos.

- **Sensores:** lê o amdgpu pelo sysfs e a NVIDIA pelo `nvidia-smi`, só em modo leitura.
  - Sensor ausente fica "indisponível"; nunca recebe um valor inventado.
- **Política:** limites configuráveis em JSON, com histerese. O nível crítico fica travado.
- **Ações:** pausa, retoma ou encerra o **processo do job**. Nunca mexe em clocks, voltagens, ventoinha ou firmware.

```
cargo test && cargo build --release
target/release/minivideo-guard detect
target/release/minivideo-guard run --job-id teste -- ffmpeg ...
```

O pacote Python `minivideo_guard` usa este binário para ler sensores (`detect --json`, `sample --json`) e decidir (`avaliar`).
Ele procura o binário em `MINIVIDEO_GUARD_BIN`, depois no `PATH`, depois em `target/release/`.
No ISO, o binário é compilado pelo pacote Buildroot `minivideo-guard`.
