# Manual do IA-Linux MiniVideo

Guia rápido para quem vai usar o sistema. Detalhes técnicos ficam em [ISO.md](ISO.md).

## 1. Baixar e conferir

1. Na página **Releases** do repositório, baixe:
   - `ia-linux-minivideo.iso`: para Xeon E5 v1 e v2 (inclui o E5-2630L v2);
   - `SHA256SUMS`.
2. Confira se o arquivo chegou inteiro:
   - **Ubuntu:** `sha256sum -c SHA256SUMS --ignore-missing` deve mostrar `OK`.
   - **Windows (PowerShell):** `Get-FileHash ia-linux-minivideo.iso` e compare com a linha do `SHA256SUMS`.

## 2. Gravar no pendrive ou SSD

**Isso apaga tudo no pendrive ou SSD escolhido.**

- **Windows:** use o Rufus. Escolha o disco e o ISO. Quando o Rufus perguntar, escolha **modo DD**.
- **Ubuntu:**
  1. Rode `lsblk` e ache o disco certo pelo tamanho (ex.: `/dev/sdb`).
  2. Rode `sudo dd if=ia-linux-minivideo.iso of=/dev/sdX bs=4M conv=fsync status=progress`, trocando `sdX` pelo disco.
  3. Confira o nome duas vezes antes de apertar Enter.

## 3. Ligar pelo pendrive

1. Ligue o computador e abra o menu de boot da placa-mãe (geralmente **F8** ou **F11**).
2. Escolha o pendrive. Funciona em BIOS/legado e em UEFI.
3. No menu do MiniVideo, escolha uma entrada:

| Entrada | Quando usar |
|---|---|
| **1. Interface** (padrão) | uso normal: área de trabalho com a janela MiniVideo |
| **2. Terminal** | interface de pastas em modo texto |
| **3. Recuperação** | se a tela ficar preta ou o sistema travar |
| Carregar tudo na RAM | igual à 1; depois de ligar, dá para tirar o pendrive |

![área de trabalho](interface/8-area-de-trabalho.png)

## 4. Preparar o disco de dados (uma vez)

Sem um disco de dados, tudo o que você fizer fica na memória e **some ao desligar**. A interface mostra um aviso vermelho enquanto isso.

1. Na janela MiniVideo, aperte **Q**.
2. No menu da sessão, escolha **[p] preparar disco**.
3. Escolha um disco interno de pelo menos 8 GiB. O sistema recusa o pendrive de boot e discos em uso.
4. Para confirmar, digite exatamente `APAGAR sdX` (o nome que aparecer).

**Isso apaga o disco escolhido.**

Depois disso, o disco fica com o nome `MV_DADOS` e é montado sozinho em todo boot.

## 5. Pastas

| Pasta | Para que serve |
|---|---|
| `Midia` | coloque aqui os vídeos, áudios e imagens de entrada |
| `Saidas` | resultados prontos |
| `Projetos` | seus projetos |
| `Modelos` | pesos de IA (Whisper, Qwen) que você baixar |
| `Ferramentas` | versões instaladas pela tecla U |
| `Jobs` e `Logs` | arquivos intermediários e registros de cada tarefa |

Para copiar vídeos de outro pendrive, use **Arquivos** no menu do clique direito.

![pastas](interface/1-pastas.png)

## 6. Teclas da janela MiniVideo

| Tecla | O que faz |
|---|---|
| **Tab** | alterna entre Pastas e Arquivos |
| **Enter** | abre a pasta ou mostra informações do arquivo |
| **P** | prévia do vídeo |
| **I** | informações do arquivo |
| **T** | terminal de prompt: você descreve o que quer, os agentes planejam e você confirma |
| **C** | assistente de prompts para Wan2.2, VACE ou LTX |
| **A** | agentes e onde cada um roda (CPU ou GPU) |
| **M** | modelos recomendados e instalados |
| **G** | sensores da GPU e da CPU |
| **D** | diagnóstico da máquina |
| **U** | atualizações das ferramentas |
| **N** | nova pasta |
| **F1** | ajuda |
| **Q** | sair |

Nada é executado sem a sua confirmação.

![terminal de prompt](interface/2-prompt.png)

## 7. Proteção do hardware

O Safety Guard acompanha a temperatura da GPU e da CPU enquanto uma tarefa roda:

- **Esquentou:** pausa a tarefa e retoma quando a temperatura baixa.
- **Muito quente:** encerra a tarefa.

Ele **nunca** muda clocks, voltagens, ventoinha ou firmware. A linha de cima da janela mostra as temperaturas e o nível atual.

## 8. Clique direito na área de trabalho

| Item | O que faz |
|---|---|
| MiniVideo | abre outra janela MiniVideo |
| Arquivos | gerenciador de arquivos |
| Terminal | linha de comando |
| Diagnóstico | gera o relatório da máquina |
| Wi-Fi | conecta numa rede (senha do root: só Enter) |
| Sair | volta ao menu da sessão |

## 9. Primeiro uso na RX 580: mande o diagnóstico

1. Clique direito → **Diagnóstico**, ou tecla **D** e depois **R**.
2. Copie os dois arquivos `Logs/diagnostico-<data>.txt` e `.json` para um pendrive.
3. Envie esses arquivos. Eles mostram se a GPU, o Vulkan, a VA-API e os sensores funcionam na sua máquina. Nada disso pode ser testado na máquina virtual da CI.

## 10. Problemas comuns

| Problema | O que fazer |
|---|---|
| Tela preta ou travou ao ligar | reinicie e escolha **3. Recuperação** |
| A área de trabalho não abriu | o sistema volta sozinho para o modo terminal; mande o diagnóstico |
| Os arquivos sumiram ao desligar | prepare o disco de dados (passo 4) |
| A prévia não abriu | veja o motivo em `Logs/mpv.log` |
| Uma tarefa foi pausada sozinha | o Safety Guard achou a temperatura alta; melhore a ventilação |

## 11. Desligar

Aperte **Q** na janela MiniVideo e, no menu da sessão, **[d] desligar** (ou **[r] reiniciar**). Pelo clique direito: **Sair** e depois **[d]**.
