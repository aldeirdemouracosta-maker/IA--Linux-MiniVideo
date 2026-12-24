# Gerador de vídeo (stable-diffusion.cpp, Vulkan)

**Estado: experimental.** O caminho foi testado com um `sd-cli` falso (testes
automáticos), mas ainda não gerou vídeo de verdade na RX 580. Os números de
tempo e de memória abaixo são do projeto stable-diffusion.cpp, não medições
nesta máquina.

O agente **Gerador** cria um clipe curto a partir de um texto com o
[stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp)
(MIT, C/C++, sem Python) e o modelo Wan2.2 TI2V 5B quantizado. Ele roda no
Vulkan (RADV), sob o Hardware Safety Guard, como os outros agentes de GPU.
Nada é baixado sozinho.

## 1. Instalar o `sd-cli` (tecla U)

Na tecla U, `stable-diffusion.cpp` aparece como `[sug]`. **V** consulta a
versão mais nova; **Enter** instala o binário oficial de Linux com Vulkan
(confere o sha256 publicado na release e roda `sd-cli --help` antes de ativar). A versão fica em
`Ferramentas/stable-diffusion.cpp/` e **R** volta para a anterior.

O binário oficial é compilado no Ubuntu 24.04 (glibc 2.39; o ISO tem 2.44) e
escolhe as instruções da CPU ao rodar, então funciona no Xeon sem AVX2.

## 2. Baixar os três pesos à mão

| Pasta (em `Modelos/`) | Arquivo | De onde (tecla U mostra a página) |
|---|---|---|
| `video/difusao/` | `Wan2.2-TI2V-5B-Q4_K_M.gguf` (~3 GB) | `QuantStack/Wan2.2-TI2V-5B-GGUF` |
| `video/vae/` | `Wan2.2_VAE.safetensors` (1,4 GB, pasta `VAE/` do mesmo repositório) | `QuantStack/Wan2.2-TI2V-5B-GGUF` |
| `video/texto/` | `umt5-xxl-encoder-Q8_0.gguf` (ou `Q4_K_M`, mais leve) | `city96/umt5-xxl-encoder-gguf` |

Alternativa mais rápida: o **FastWan2.2 TI2V 5B** (`FastVideo/FastWan2.2-TI2V-5B-FullAttn-Diffusers`,
arquivo `transformer/diffusion_pytorch_model.safetensors`) em `video/difusao/`,
com **`fastwan` no nome do arquivo**. O Gerador escolhe o perfil pelo nome:

| Pesos de difusão | Perfil |
|---|---|
| nome com `fastwan` | LCM, 3 passos, CFG 1, sigmas `1,0.757,0.522,0` |
| outros (Wan2.2 TI2V 5B) | euler, 20 passos, CFG 6, flow-shift 3 |

Se houver mais de um arquivo numa pasta, vale o primeiro em ordem alfabética.

## 3. Gerar

Na janela: **T** sem nenhum vídeo selecionado, pedido como
`crie um vídeo de um gato andando na praia`. O plano mostra
`gerador` + `exportador`. **E** gera em `Midia/gerado-001.mp4`
(o próximo número livre).

No terminal:

```sh
minivideo-agentes executar - "crie um vídeo de um gato na praia" -o gato.mp4 --confirmar
minivideo-agentes especialistas editar - "gere um vídeo de um barco no mar" -o barco.mp4 --confirmar
```

(`-` no lugar da entrada: só a geração dispensa um vídeo de entrada.)

Pode continuar a edição no mesmo pedido, por exemplo
`crie um vídeo de uma floresta e melhore para 1080p`: o Upscaler trabalha
sobre o clipe gerado.

## 4. O que o Gerador roda

```
sd-cli -M vid_gen --diffusion-model Modelos/video/difusao/<arq> \
  --vae Modelos/video/vae/<arq> --t5xxl Modelos/video/texto/<arq> -p "<pedido>" \
  <perfil> -W 832 -H 480 --video-frames 33 --fps 16 \
  --offload-to-cpu --vae-tiling --max-vram -1 -s -1 -o Jobs/<job>/01_gerador.avi
```

- 33 quadros a 16 fps: cerca de 2 segundos de vídeo, 832×480.
- `--offload-to-cpu` mantém na RAM o que não cabe nos 8 GB;
  `--vae-tiling` decodifica em pedaços; `--max-vram -1` deixa 1 GiB livre.
- Saída `.avi` (não depende do FFmpeg dentro do `sd-cli`); o Exportador
  recodifica para H.264 (VA-API quando houver).
- O pedido inteiro vai como prompt. Prompts em inglês costumam dar melhor
  resultado; a tecla C (assistente de prompts) ajuda a montá-los.

## 5. Recusas e limites

O Gerador fica indisponível, e o plano diz o motivo, quando:

- falta o `sd-cli` (`ferramenta ausente: sd-cli`);
- falta algum dos três pesos (`pesos ausentes em Modelos/video/vae/*`, ...);
- a GPU tem menos de 6000 MiB de VRAM;
- não há GPU Vulkan (o Gerador não roda na CPU: seria lento demais).

Riscos conhecidos, segundo o próprio projeto: o Wan no Vulkan é lento e
houve regressões de memória
([issue #1976](https://github.com/leejet/stable-diffusion.cpp/issues/1976)).
A etapa tem o limite padrão de 3 horas e 12 GiB de RAM; se passar, o job
para e a RAM é liberada. A edição generativa (trocar fundo, remover
objetos) continua dependendo de CUDA.
