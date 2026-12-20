# IA-Linux MiniVideo

Sistema operacional em ISO para criar e editar vídeos com IA, feito para um
Xeon E5-2630L v2 (X79, sem AVX2), 16 GB de RAM e Radeon RX 580 (Vulkan/RADV).
Baseado em Buildroot 2026.08 e no kernel 6.18.52 do IA Linux Minimal.

## Baixar

Na página **Releases** deste repositório:

| Arquivo | Para |
|---|---|
| `ia-linux-minivideo.iso` | Xeon E5 v1 e v2 (inclui o E5-2630L v2) |
| `ia-linux-minivideo-ivybridge.iso` | Xeon E5 v2 ou mais novo |
| `SHA256SUMS` | conferir: `sha256sum -c SHA256SUMS` |

O ISO é híbrido: liga por BIOS/legado e UEFI, como CD ou gravado num
pendrive/SSD (`dd`).

## Menu de boot

1. **Interface**: área de trabalho (Fluxbox, PCManFM) com a janela MiniVideo.
2. **Terminal**: a interface de pastas em modo texto.
3. **Recuperação**: sem aceleração da GPU, para tela preta ou travamento.

## Conteúdo

| Pasta | O que é |
|---|---|
| `ia-linux-minivideo/` | o MiniVideo: interface, agentes, assistente de prompts, atualizações, diagnóstico (Python) e a camada Buildroot do ISO (`image/`) |
| `ia-linux-minimal/` | camada base (kernel 6.18.52, configuração do hardware), cópia sem alterações do commit `cd7c7218` do projeto IA Linux Minimal |
| `.github/workflows/` | `minivideo-testes.yml` (testes Python, varredura de segredos) e `minivideo-iso.yml` (compila o ISO e testa boot BIOS/UEFI, a sessão gráfica e cada botão numa máquina virtual; publica as versões) |

Manual de uso: `ia-linux-minivideo/docs/MANUAL.md` (gravar, ligar, disco de dados, teclas).

Documentação técnica: `ia-linux-minivideo/docs/ISO.md` (compilar, boot, testes,
pendências) e `ia-linux-minivideo/docs/ASSISTENTE_E_ATUALIZACOES.md`.

## Publicar uma versão

Em **Releases → Draft a new release**, crie a tag `minivideo-vX.Y.Z` no
branch desejado e publique. A CI compila as duas variantes e anexa os ISOs e o
`SHA256SUMS` ao release (com assinatura Ed25519 se o secret
`MINIVIDEO_ASSINATURA_CHAVE` existir).

## Ainda não testado

RX 580 (Vulkan, VA-API), Wi-Fi e sensores na máquina real: os testes da CI
rodam em máquina virtual.
