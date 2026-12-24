//! A janela: pastas à esquerda, arquivos à direita, barra de estado e de teclas. Visual
//! inspirado no Windows 98 (área teal, janelas cinza-claro, título azul) com foco sempre
//! visível. Todas as telas são nativas: nenhuma depende de Python.

use crate::json::{self, Valor};
use crate::pasta::{tamanho_humano, Item, Navegador, Painel, Workspace, PASTAS};
use crate::term::{Attr, Tecla, Terminal};
use std::fs;
use std::process::{Command, Stdio};
use std::time::Instant;

const PRETO: u8 = 0;
const VERMELHO: u8 = 1;
const AZUL: u8 = 4;
const CIANO: u8 = 6;
const BRANCO: u8 = 7;

pub const AJUDA: &str = "Teclas

  Tab            alterna entre Pastas e Arquivos
  Setas / PgUp / PgDn   move a seleção
  Enter          abre a pasta (ou mostra informações do arquivo)
  Backspace / Esc   volta para a pasta anterior
  P              prévia do vídeo (mpv; no console usa a saída DRM)
  I              informações do arquivo (ffprobe)
  T              terminal de prompt: Diretor, Editor e Fiscal planejam; você confirma;
                 o Continuísta confere o resultado
  C              assistente de prompts: conversa, ficha ao lado e prompt pronto para
                 Wan2.2, VACE ou LTX (Qwen local se houver; senão, perguntas guiadas)
  U              atualizações: consulta GitHub/GitLab/Codeberg/Hugging Face, instala
                 ferramentas na partição de dados (sha256, teste, troca atômica) e reverte
  A              agentes e onde cada um roda (CPU, Vulkan, CUDA)
  M              modelos: recomendados, instalados e catálogo (sem downloads)
  G              sensores da GPU e temperatura da CPU (Safety Guard, somente leitura)
  D              diagnóstico completo da máquina
  N              nova pasta
  R              atualiza a lista e redetecta agentes
  S              abre um shell (digite 'exit' para voltar)
  F1 ou ?        esta ajuda
  Q              sair

Pastas: Projetos, Midia (entrada), Modelos (pesos), Ferramentas (versões
instaladas pela tecla U), Saidas (resultados), Jobs (arquivos intermediários)
e Logs (JSONL por job).
Nada é executado sem confirmação. Recurso indisponível sempre mostra o motivo.";

const TECLAS: [(&str, &str); 12] = [("F1", "Ajuda"), ("T", "Prompt"), ("C", "Assistente"), ("U", "Atualizar"),
    ("P", "Prévia"), ("I", "Info"), ("A", "Agentes"), ("M", "Modelos"), ("G", "GPU"), ("D", "Diag"),
    ("N", "Pasta"), ("Q", "Sair")];
const DESCARTAR: [&str; 7] = ["N", "D", "G", "M", "A", "I", "P"]; // saem da barra quando falta largura

/// Mostra o máximo de teclas que couber; Ajuda, Prompt, Assistente, Atualizar e Sair ficam sempre.
pub fn barra_de_teclas(largura: usize) -> String {
    let junta = |itens: &[(&str, &str)], sep: &str| {
        format!(" {}", itens.iter().map(|(k, v)| format!("{} {}", k, v)).collect::<Vec<_>>().join(sep))
    };
    let mut itens: Vec<(&str, &str)> = TECLAS.to_vec();
    for sep in ["  ", " "] {
        let t = junta(&itens, sep);
        if t.chars().count() + 1 <= largura {
            return t;
        }
    }
    let mut t = String::new();
    for k in DESCARTAR {
        itens.retain(|(a, _)| *a != k);
        t = junta(&itens, " ");
        if t.chars().count() + 1 <= largura {
            return t;
        }
    }
    t
}

/// Quebra um parágrafo em linhas de até `largura` (como textwrap.wrap: mantém o recuo da
/// primeira linha e corta palavras maiores que a linha).
pub fn quebrar(para: &str, largura: usize) -> Vec<String> {
    let largura = largura.max(1);
    let mut linhas = Vec::new();
    let mut atual = String::new();
    let mut n = 0usize;
    // pedaços: espaços e palavras, na ordem
    let mut pedacos: Vec<String> = Vec::new();
    for c in para.chars() {
        let espaco = c == ' ';
        match pedacos.last_mut() {
            Some(p) if p.starts_with(' ') == espaco => p.push(c),
            _ => pedacos.push(c.to_string()),
        }
    }
    for p in pedacos {
        let tam = p.chars().count();
        if p.starts_with(' ') {
            if n == 0 && !linhas.is_empty() {
                continue; // espaço no começo de uma linha de continuação
            }
            if n + tam > largura {
                linhas.push(std::mem::take(&mut atual).trim_end().to_string());
                n = 0;
                continue;
            }
            atual += &p;
            n += tam;
            continue;
        }
        if n + tam > largura && n > 0 {
            linhas.push(std::mem::take(&mut atual).trim_end().to_string());
            n = 0;
        }
        let mut resto: Vec<char> = p.chars().collect();
        while resto.len() > largura - n {
            let corte = largura - n;
            atual.extend(resto.drain(..corte));
            linhas.push(std::mem::take(&mut atual));
            n = 0;
        }
        n += resto.len();
        atual.extend(resto);
    }
    if !atual.trim_end().is_empty() || linhas.is_empty() {
        linhas.push(atual.trim_end().to_string());
    }
    if linhas.len() == 1 && linhas[0].is_empty() {
        return Vec::new();
    }
    linhas
}

fn ascii(t: &str) -> String {
    t.replace('—', "-").replace('–', "-").replace('…', "...").replace('◄', "<").replace('→', "->")
        .replace('≥', ">=").replace('≤', "<=").replace('°', "o")
}

fn quem(prog: &str) -> Option<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':').filter(|d| !d.is_empty()).map(|d| format!("{}/{}", d, prog))
        .find(|p| fs::metadata(p).map_or(false, |m| m.is_file()))
}

fn processo_vivo(pid: i64) -> bool {
    extern "C" {
        fn kill(pid: i32, sinal: i32) -> i32;
    }
    pid > 0 && unsafe { kill(pid as i32, 0) } == 0
}

fn guard_bin() -> String {
    std::env::var("MINIVIDEO_GUARD_BIN").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "minivideo-guard".into())
}

/// Roda o guard e lê o JSON da saída (None se ele não existe ou não achou GPU).
fn guard_json(args: &[&str], entrada: Option<&str>) -> Option<Valor> {
    let mut c = Command::new(guard_bin());
    c.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    c.stdin(if entrada.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut filho = c.spawn().ok()?;
    if let (Some(e), Some(mut si)) = (entrada, filho.stdin.take()) {
        use std::io::Write;
        let _ = si.write_all(e.as_bytes());
    }
    let out = filho.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    json::ler(&String::from_utf8_lossy(&out.stdout)).ok()
}

/// Lugar onde o job do terminal T (que roda em segundo plano) relata o andamento.
pub const ESTADO_JOB: &str = ".ui-job.json";

pub struct App {
    t: Terminal,
    ws: Workspace,
    b: Navegador,
    msg: String,
    status_job: String,
    gpu_texto: String,
    gpu_em: Option<Instant>,
    guard_estado: Option<Valor>,
    titulo_atual: Option<String>,
    console: bool,
    xterm: bool,
    mono: bool,
    /// llama-server ligado pelo /llm do assistente (encerrado ao sair da janela).
    servidor: Option<std::process::Child>,
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(mut s) = self.servidor.take() {
            let _ = s.kill();
            let _ = s.wait();
        }
    }
}

#[derive(Clone, Copy)]
enum Cor {
    Mesa,
    Janela,
    JanelaNegrito,
    Titulo,
    Sel,
    Barra,
    Alerta,
    Fraco,
}

impl App {
    pub fn nova(ws: Workspace) -> App {
        let termo = std::env::var("TERM").unwrap_or_default();
        let b = Navegador::novo(&ws);
        let console = termo == "linux";
        App { t: Terminal::novo(), ws, b, msg: String::new(), status_job: String::new(),
              gpu_texto: format!("GPU: lendo{}", if console { "..." } else { "…" }), gpu_em: None,
              guard_estado: None, titulo_atual: None, console, xterm: termo.starts_with("xterm"),
              mono: std::env::var("MINIVIDEO_UI_MONO").map_or(false, |v| !v.is_empty()), servidor: None }
    }

    fn ell(&self) -> &'static str {
        if self.console { "..." } else { "…" }
    }

    fn dash(&self) -> &'static str {
        if self.console { "-" } else { "—" }
    }

    fn foco(&self) -> &'static str {
        if self.console { " <" } else { " ◄" }
    }

    fn cor(&self, c: Cor) -> Attr {
        let par = |fg, bg| Attr { fg: Some(fg), bg: Some(bg), negrito: false, inverso: false };
        let inv = Attr { inverso: true, ..Attr::default() };
        if self.mono {
            return match c {
                Cor::Titulo => inv.negrito(),
                Cor::Sel | Cor::Barra => inv,
                Cor::Alerta | Cor::JanelaNegrito => Attr::default().negrito(),
                _ => Attr::default(),
            };
        }
        match c {
            Cor::Mesa => par(PRETO, CIANO),
            Cor::Janela => par(PRETO, BRANCO),
            Cor::JanelaNegrito => par(PRETO, BRANCO).negrito(),
            Cor::Titulo => par(BRANCO, AZUL).negrito(),
            Cor::Sel => par(BRANCO, AZUL).negrito(),
            Cor::Barra => par(PRETO, BRANCO),
            Cor::Alerta => par(BRANCO, VERMELHO),
            Cor::Fraco => par(AZUL, BRANCO),
        }
    }

    fn por(&mut self, y: usize, x: usize, texto: &str, c: Cor, largura: Option<usize>) {
        let texto = if self.console { ascii(texto) } else { texto.to_string() };
        let l = largura.unwrap_or_else(|| texto.chars().count());
        let a = self.cor(c);
        self.t.por(y, x, &texto, a, l);
    }

    /// Nome da janela: "MiniVideo" ou "MiniVideo · <tela>" (OSC 2 do xterm). O teste de
    /// interface do ISO confere por ele qual tela abriu.
    fn titulo(&mut self, tela: Option<&str>) {
        let nome = match tela {
            Some(t) => format!("MiniVideo · {}", t),
            None => "MiniVideo".into(),
        };
        if !self.xterm || self.titulo_atual.as_deref() == Some(nome.as_str()) {
            return;
        }
        self.t.escrever(&format!("\x1b]2;{}\x07", nome));
        self.titulo_atual = Some(nome);
    }

    // ---------- dados vivos ----------
    fn atualizar_gpu(&mut self) {
        if self.gpu_em.map_or(false, |t| t.elapsed().as_secs_f64() < 2.0) {
            return;
        }
        self.gpu_em = Some(Instant::now());
        let leitura = guard_json(&["sample", "--json"], None)
            .and_then(|v| if let Valor::Lista(mut l) = v { if l.is_empty() { None } else { Some(l.remove(0)) } }
                          else { None });
        let Some(l) = leitura else {
            self.gpu_texto = "GPU: sem sensores".into();
            return;
        };
        let metricas = l.get("metrics").cloned().unwrap_or_else(Valor::obj);
        let mut entrada = Valor::obj();
        entrada.set("estado", self.guard_estado.clone().unwrap_or(Valor::Nulo));
        let mut lt = Valor::obj();
        lt.set("metrics", metricas.clone());
        entrada.set("leitura", lt);
        let decisao = guard_json(&["avaliar"], Some(&entrada.escrever()));
        let nivel = decisao.as_ref().and_then(|d| d.get("decisao")).and_then(|d| d.get("nivel"))
            .and_then(Valor::texto).unwrap_or("?").to_string();
        self.guard_estado = decisao.and_then(|d| d.get("estado").cloned());
        let id = l.get("device_id").and_then(Valor::texto).unwrap_or("gpu").to_string();
        let temp = metricas.get("temp_edge_c").and_then(Valor::num);
        let cpu = metricas.get("temp_cpu_c").and_then(Valor::num);
        self.gpu_texto = format!("{} {}{} {}", id, temp.map_or("n/d".into(), |t| format!("{:.0}°C", t)),
                                 cpu.map_or(String::new(), |c| format!(" CPU {:.0}°C", c)), nivel);
    }

    /// Job do terminal T: o processo em segundo plano grava o andamento em Jobs/.ui-job.json.
    fn ler_job(&mut self) -> bool {
        let arq = format!("{}/{}", self.ws.pasta("Jobs"), ESTADO_JOB);
        let Ok(t) = fs::read_to_string(&arq) else {
            self.status_job.clear();
            return false;
        };
        let Ok(v) = json::ler(&t) else { return false };
        let pid = v.get("pid").and_then(Valor::num).unwrap_or(0.0) as i64;
        let rodando = v.get("executando") == Some(&Valor::Bool(true));
        if rodando && processo_vivo(pid) {
            self.status_job = v.get("status").and_then(Valor::texto).unwrap_or("Executando job").to_string();
            return true;
        }
        self.status_job.clear();
        self.msg = match v.get("msg").and_then(Valor::texto) {
            Some(m) if !rodando => m.to_string(),
            _ => "O job terminou sem relatar o resultado (veja Logs/ e Jobs/).".into(),
        };
        let _ = fs::remove_file(&arq);
        self.b.atualizar();
        false
    }

    // ---------- desenho ----------
    fn desenhar(&mut self) {
        self.titulo(None);
        self.atualizar_gpu();
        self.ler_job();
        self.t.apagar();
        self.t.cursor(None);
        let (h, w) = (self.t.altura, self.t.largura);
        for y in 0..h {
            self.por(y, 0, "", Cor::Mesa, Some(w));
        }
        if h < 12 || w < 50 {
            self.por(0, 0, "Janela pequena demais (mínimo 50x12).", Cor::Alerta, None);
            self.t.mostrar();
            return;
        }
        let gpu = format!(" {} ", self.gpu_texto);
        let sala = w.saturating_sub(gpu.chars().count() + 1);
        let raiz: Vec<char> = self.ws.raiz.chars().collect();
        let raiz = if raiz.len() + 24 <= sala {
            self.ws.raiz.clone()
        } else {
            let n = sala.saturating_sub(27).min(raiz.len());
            format!("{}{}", self.ell(), raiz[raiz.len() - n..].iter().collect::<String>())
        };
        let cab = format!(" IA-Linux MiniVideo {} {} ", self.dash(), raiz);
        self.por(0, 0, &cab, Cor::Titulo, Some(sala));
        self.por(0, sala, &gpu, Cor::Titulo, Some(w - sala));

        let esq = 16;
        let (topo, baixo) = (1, h - 3);
        let foco_e = self.b.painel == Painel::Pastas;
        let t = format!(" Pastas{}", if foco_e { self.foco() } else { "" });
        self.por(topo, 0, &t, if foco_e { Cor::Titulo } else { Cor::Fraco }, Some(esq));
        for (i, f) in PASTAS.iter().enumerate() {
            let y = topo + 1 + i;
            if y >= baixo {
                break;
            }
            let ativa = i == self.b.pasta_idx;
            let c = if ativa && foco_e { Cor::Sel } else if ativa { Cor::JanelaNegrito } else { Cor::Janela };
            self.por(y, 0, &format!("{}{}", if ativa { " > " } else { "   " }, f), c, Some(esq));
        }
        for y in topo + 1 + PASTAS.len()..baixo {
            self.por(y, 0, "", Cor::Janela, Some(esq));
        }

        let x = esq + 1;
        let fw = w - x;
        let foco_d = !foco_e;
        let cab = format!(" {}{}", self.b.relativo(), if foco_d { self.foco() } else { "" });
        self.por(topo, x, &cab, if foco_d { Cor::Titulo } else { Cor::Fraco }, Some(fw));
        let linhas = baixo - topo - 1;
        let inicio = if foco_d { (self.b.sel + 1).saturating_sub(linhas) } else { 0 };
        let larg_nome = fw.saturating_sub(24).max(1);
        for i in 0..linhas {
            let y = topo + 1 + i;
            match self.b.itens.get(inicio + i).cloned() {
                Some(e) => {
                    let nome = format!("{}{}", e.nome, if e.pasta { "/" } else { "" });
                    let nome: String = nome.chars().take(fw.saturating_sub(24)).collect();
                    let linha = format!(" {:<lw$} {:>9}  {:<8}", nome, tamanho_humano(e.tamanho), e.tipo(),
                                        lw = larg_nome);
                    let c = if foco_d && inicio + i == self.b.sel { Cor::Sel } else { Cor::Janela };
                    self.por(y, x, &linha, c, Some(fw));
                }
                None if i == 0 && self.b.itens.is_empty() => self.por(y, x, "  (pasta vazia)", Cor::Janela, Some(fw)),
                None => self.por(y, x, "", Cor::Janela, Some(fw)),
            }
        }

        let mut estado = if self.status_job.is_empty() { self.msg.clone() } else { self.status_job.clone() };
        if !self.ws.persistente() {
            if !estado.is_empty() {
                estado += "  |  ";
            }
            estado += "Sem partição MV_DADOS: arquivos em RAM somem ao desligar (Q → [p] prepara um disco)";
            self.por(h - 2, 0, &format!(" {}", estado), Cor::Alerta, Some(w));
        } else {
            let e = if estado.is_empty() { "Pronto.".to_string() } else { estado };
            self.por(h - 2, 0, &format!(" {}", e), Cor::Barra, Some(w));
        }
        let barra = barra_de_teclas(w);
        self.por(h - 1, 0, &barra, Cor::Titulo, Some(w));
        self.t.mostrar();
    }

    // ---------- diálogos ----------
    /// Texto rolável. Devolve a tecla que fechou (Esc, Enter, q ou uma letra de `teclas`).
    fn ver_texto(&mut self, titulo: &str, texto: &str, rodape: Option<&str>, teclas: &str) -> Tecla {
        let sep = format!(" {} ", "—");
        let tela = titulo.split(sep.as_str()).next().unwrap_or(titulo).to_string();
        self.titulo(Some(&tela));
        let rodape = rodape.unwrap_or("Esc/Enter fecha · Setas rolam").to_string();
        let mut pos = 0usize;
        loop {
            let (h, w) = (self.t.altura, self.t.largura);
            let mut linhas: Vec<String> = Vec::new();
            for para in texto.lines() {
                let q = quebrar(para, w.saturating_sub(6));
                if q.is_empty() { linhas.push(String::new()) } else { linhas.extend(q) }
            }
            let caixa = h.saturating_sub(4);
            let area = caixa.saturating_sub(2);
            self.por(1, 1, &format!(" {} ", titulo), Cor::Titulo, Some(w - 2));
            for i in 0..area {
                let l = linhas.get(pos + i).cloned().unwrap_or_default();
                self.por(2 + i, 1, &format!("  {}", l), Cor::Janela, Some(w - 2));
            }
            self.por(caixa, 1, &format!(" {} ", rodape), Cor::Barra, Some(w - 2));
            self.t.mostrar();
            let max = linhas.len().saturating_sub(area);
            match self.t.tecla(-1) {
                Some(k @ (Tecla::Esc | Tecla::Enter | Tecla::Car('q'))) => return k,
                Some(Tecla::Car(c)) if teclas.contains(c.to_ascii_lowercase()) => {
                    return Tecla::Car(c.to_ascii_lowercase())
                }
                Some(Tecla::Baixo | Tecla::Car('j')) => pos = (pos + 1).min(max),
                Some(Tecla::Cima | Tecla::Car('k')) => pos = pos.saturating_sub(1),
                Some(Tecla::PgDn) => pos = (pos + area).min(max),
                Some(Tecla::PgUp) => pos = pos.saturating_sub(area),
                _ => {}
            }
        }
    }

    /// Linha de edição simples. Enter confirma, Esc cancela.
    fn perguntar(&mut self, rotulo: &str) -> Option<String> {
        let anterior = self.titulo_atual.clone();
        let tela = rotulo.split(" - ").next().unwrap_or(rotulo).split(" (").next().unwrap_or(rotulo).to_string();
        self.titulo(Some(&tela));
        let mut buf: Vec<char> = Vec::new();
        let resp = loop {
            let (h, w) = (self.t.altura, self.t.largura);
            let y = h / 2;
            let vis: String = buf.iter().skip(buf.len().saturating_sub(w.saturating_sub(8))).collect();
            self.por(y - 2, 2, &format!(" {} ", rotulo), Cor::Titulo, Some(w - 4));
            self.por(y - 1, 2, "", Cor::Janela, Some(w - 4));
            self.por(y, 2, &format!(" > {}", vis), Cor::Janela, Some(w - 4));
            self.por(y + 1, 2, " Enter confirma · Esc cancela ", Cor::Barra, Some(w - 4));
            self.t.cursor(Some((y, (5 + vis.chars().count()).min(w - 3))));
            self.t.mostrar();
            match self.t.tecla(-1) {
                Some(Tecla::Enter) => break Some(buf.iter().collect::<String>().trim().to_string()),
                Some(Tecla::Esc) => break None,
                Some(Tecla::Apagar) => {
                    buf.pop();
                }
                Some(Tecla::Car(c)) if !c.is_control() => buf.push(c),
                _ => {}
            }
        };
        self.t.cursor(None);
        if let Some(a) = anterior {
            let tela = a.split_once(" · ").map(|(_, t)| t.to_string());
            self.titulo(tela.as_deref());
        }
        resp
    }

    // ---------- programas externos ----------
    /// Roda um programa fora da janela. Com `log`, o stderr vai para esse arquivo (avisos de
    /// bibliotecas como ALSA/EGL embaralhavam a janela; o arquivo guarda o motivo de uma falha).
    fn externo(&mut self, cmd: &[String], log: Option<&str>) -> i32 {
        self.t.sair();
        let mut c = Command::new(&cmd[0]);
        c.args(&cmd[1..]);
        if let Some(l) = log {
            if let Ok(f) = fs::OpenOptions::new().create(true).append(true).open(l) {
                c.stderr(f);
            }
        }
        let rc = match c.status() {
            Ok(s) => s.code().unwrap_or_else(|| {
                use std::os::unix::process::ExitStatusExt;
                128 + s.signal().unwrap_or(0)
            }),
            Err(e) => {
                self.msg = format!("falha ao executar {}: {}", cmd[0], e);
                1
            }
        };
        self.t.entrar();
        self.titulo_atual = None; // o programa pode ter mudado o nome da janela
        rc
    }

    /// Roda `minivideo-atualizar --workspace WS ARGS`: (código, stdout, stderr).
    fn cmd_atualizar(&self, args: &[&str]) -> (i32, String, String) {
        match Command::new("minivideo-atualizar").arg("--workspace").arg(&self.ws.raiz).args(args).stdin(Stdio::null()).output() {
            Ok(o) => (o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stdout).into_owned(),
                      String::from_utf8_lossy(&o.stderr).into_owned()),
            Err(e) => (127, String::new(), format!("recusado: minivideo-atualizar: {}", e)),
        }
    }

    /// U: índice de atualizações (só leitura); Enter instala com confirmação, R reverte.
    fn atualizacoes(&mut self) {
        self.titulo(Some("Atualizações"));
        let (mut sel, mut aviso) = (0usize, String::new());
        let arq_indice = format!("{}/Ferramentas/_atualizacoes/indice.json", self.ws.raiz.trim_end_matches('/'));
        let txt = |v: &Valor, k: &str| v.get(k).and_then(Valor::texto).unwrap_or("").to_string();
        loop {
            let doc = fs::read_to_string(&arq_indice).ok().and_then(|t| json::ler(&t).ok());
            let itens: Vec<Valor> = match doc.as_ref().and_then(|d| d.get("itens")) {
                Some(Valor::Lista(l)) => l.clone(),
                _ => vec![],
            };
            let linhas: Vec<String> = if doc.is_some() {
                self.cmd_atualizar(&["listar"]).1.lines().skip(1).map(String::from).collect()
            } else {
                vec!["Nada foi consultado ainda. V consulta os repositórios acompanhados (GitHub, GitLab,".into(),
                     "Codeberg/Forgejo, Hugging Face) e mostra o que há de novo. Nada é instalado sem você confirmar.".into()]
            };
            let (h, w) = (self.t.altura, self.t.largura);
            let (top, bottom) = (1usize, h.saturating_sub(3));
            self.por(0, 0, "", Cor::Mesa, Some(w));
            let cab = match &doc {
                Some(d) => format!(" Atualizações — índice de {}", txt(d, "consultado_em")),
                None => " Atualizações — sem índice: aperte V para consultar".into(),
            };
            self.por(top, 0, &cab, Cor::Titulo, Some(w));
            sel = sel.min(itens.len().saturating_sub(1));
            let area = bottom.saturating_sub(top + 7);
            let ini = (sel + 1).saturating_sub(area);
            for i in 0..area {
                let j = ini + i;
                let l = linhas.get(j).cloned().unwrap_or_default();
                let c = if !itens.is_empty() && j == sel { Cor::Sel } else { Cor::Janela };
                self.por(top + 1 + i, 0, &format!(" {}", l), c, Some(w));
            }
            let mut det: Vec<String> = Vec::new();
            if let Some(it) = itens.get(sel) {
                det.push(format!("{} · {}:{} · {}", txt(it, "id"), txt(it, "forja"), txt(it, "repo"), txt(it, "tipo")));
                let ou = |x: String| if x.is_empty() { "-".to_string() } else { x };
                det.push(format!("página: {}   publicado: {}", ou(txt(it, "pagina")), ou(txt(it, "data"))));
                if let Some(a) = it.get("arquivo").filter(|a| matches!(a, Valor::Obj(_))) {
                    let sha = txt(a, "sha256");
                    det.push(format!("arquivo: {} · sha256: {}", txt(a, "nome"), if sha.is_empty() { "não publicado".into() } else { sha }));
                }
                if !txt(it, "descricao").is_empty() {
                    det.push(format!("sugestão: {}", txt(it, "descricao")));
                }
                let nota: String = txt(it, "notas").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(w * 2).collect();
                det.push(format!("notas: {}", ou(nota)));
            }
            for i in 0..6 {
                let l = det.get(i).cloned().unwrap_or_default();
                self.por(bottom.saturating_sub(6) + i, 0, &format!(" {}", l), Cor::Fraco, Some(w));
            }
            let dica = if aviso.is_empty() { "V consultar · Enter instalar · R reverter · H histórico · Esc sai".to_string() } else { aviso.clone() };
            self.por(bottom, 0, &format!(" {}", dica), Cor::Barra, Some(w));
            for y in bottom + 1..h {
                self.por(y, 0, "", Cor::Mesa, Some(w));
            }
            self.t.mostrar();
            let Some(k) = self.t.tecla(-1) else { continue };
            aviso.clear();
            match k {
                Tecla::Esc | Tecla::Car('q') => return,
                Tecla::Baixo | Tecla::Car('j') => sel += 1,
                Tecla::Cima | Tecla::Car('k') => sel = sel.saturating_sub(1),
                Tecla::Car('v' | 'V') => {
                    self.por(bottom, 0, " Consultando os repositórios…", Cor::Barra, Some(w));
                    self.t.mostrar();
                    let (rc, _, err) = self.cmd_atualizar(&["verificar"]);
                    let d = fs::read_to_string(&arq_indice).ok().and_then(|t| json::ler(&t).ok());
                    aviso = match d.as_ref().and_then(|d| d.get("itens")) {
                        Some(Valor::Lista(l)) if rc == 0 => {
                            let novos = l.iter().filter(|i| i.get("novo") == Some(&Valor::Bool(true))).count();
                            let erros = l.iter().filter(|i| !txt(i, "erro").is_empty() && txt(i, "disponivel").is_empty()).count();
                            format!("{} novidade(s){}", novos, if erros > 0 { format!(", {} fonte(s) com erro (rede?)", erros) } else { String::new() })
                        }
                        _ => format!("Falha ao consultar: {}", err.trim()),
                    };
                }
                Tecla::Car('h' | 'H') => {
                    let hist = self.cmd_atualizar(&["historico", "--json"]).1;
                    let linhas: Vec<String> = hist.lines().filter_map(|l| json::ler(l).ok()).map(|e| match e {
                        Valor::Obj(pares) => pares.iter().map(|(k, v)| format!("{}={}", k, valor_curto(v))).collect::<Vec<_>>().join(" · "),
                        _ => String::new(),
                    }).collect();
                    let texto = if linhas.is_empty() { "(vazio)".to_string() } else { linhas.join("\n") };
                    self.ver_texto("Histórico de atualizações", &texto, None, "");
                    self.titulo(Some("Atualizações"));
                }
                Tecla::Car('r' | 'R') if !itens.is_empty() => {
                    let id = txt(&itens[sel], "id");
                    let (rc, out, err) = self.cmd_atualizar(&["reverter", &id]);
                    aviso = if rc == 0 { out.trim().to_string() } else { err.trim().trim_start_matches("recusado: ").to_string() };
                    if rc == 0 {
                        self.ws.ativar_path();
                        self.b.atualizar();
                    }
                }
                Tecla::Enter if !itens.is_empty() => {
                    let it = itens[sel].clone();
                    let id = txt(&it, "id");
                    if it.get("novo") != Some(&Valor::Bool(true)) {
                        aviso = if it.get("sugestao") == Some(&Valor::Bool(true)) && txt(&it, "tipo") == "modelo" {
                            // a recusa explica onde baixar (nada é baixado sozinho)
                            let e = self.cmd_atualizar(&["aplicar", &id]).2;
                            e.trim().trim_start_matches("recusado: ").to_string()
                        } else {
                            format!("{}: nada novo para instalar.", id)
                        };
                        continue;
                    }
                    let arquivo = it.get("arquivo").filter(|a| matches!(a, Valor::Obj(_))).cloned();
                    let disp = txt(&it, "disponivel");
                    let (sem_hash, pergunta) = if txt(&it, "tipo") == "sistema" {
                        let chave = std::env::var("MINIVIDEO_CHAVE_PUBLICA").ok().filter(|x| !x.is_empty())
                            .unwrap_or_else(|| "/usr/share/minivideo/chave-publica.pem".into());
                        let tem_sig = matches!(it.get("assinatura"), Some(Valor::Obj(_))) && std::path::Path::new(&chave).is_file();
                        let tam = arquivo.as_ref().and_then(|a| a.get("tamanho")).and_then(Valor::num).unwrap_or(0.0) / 1048576.0;
                        if tem_sig {
                            (false, format!("Baixar o ISO {} ({:.0} MiB) para Saidas/? (s/N)", disp, tam))
                        } else {
                            (true, format!("ISO {} SEM assinatura verificável (só sha256). Baixar mesmo assim? (s/N)", disp))
                        }
                    } else {
                        let sem = arquivo.as_ref().map_or(false, |a| txt(a, "sha256").is_empty());
                        if sem {
                            (true, format!("{}: a plataforma NÃO publicou sha256. Instalar mesmo assim? (s/N)", id))
                        } else {
                            (false, format!("Instalar {} {}? (s/N)", id, disp))
                        }
                    };
                    let resp = self.perguntar(&pergunta);
                    self.titulo(Some("Atualizações"));
                    if !matches!(resp.as_deref().map(str::to_lowercase).as_deref(), Some("s" | "sim")) {
                        aviso = "Cancelado.".into();
                        continue;
                    }
                    self.por(bottom, 0, " Baixando, conferindo e testando…", Cor::Barra, Some(w));
                    self.t.mostrar();
                    let mut args = vec!["aplicar", id.as_str()];
                    if sem_hash {
                        args.push("--aceitar-sem-hash");
                    }
                    let (rc, out, err) = self.cmd_atualizar(&args);
                    if rc != 0 {
                        let e = err.trim();
                        aviso = format!("Recusado: {}", e.strip_prefix("recusado: ").unwrap_or(e));
                    } else if txt(&it, "tipo") == "sistema" {
                        let v = out.lines().next().unwrap_or("").trim_start_matches("ISO conferido em ").to_string();
                        let rel = v.strip_prefix(&format!("{}/", self.ws.raiz.trim_end_matches('/'))).unwrap_or(&v).to_string();
                        self.b.atualizar();
                        aviso = format!("ISO conferido: {}. Grave num pendrive com dd (tecla S; confira o disco com lsblk).", rel);
                    } else {
                        self.ws.ativar_path();
                        self.b.atualizar();
                        let v = out.split_whitespace().nth(1).unwrap_or("").to_string();
                        aviso = format!("{} {} ativo. R volta para a versão anterior.", id, v);
                    }
                }
                _ => {}
            }
        }
    }

    // ---------- ações ----------
    fn previa(&mut self) {
        let Some(e) = self.b.selecionado().cloned().filter(|e| matches!(e.tipo(), "vídeo" | "áudio" | "imagem"))
        else {
            self.msg = "Selecione um vídeo, áudio ou imagem na lista de arquivos.".into();
            return;
        };
        if quem("mpv").is_some() {
            let logs = self.ws.pasta("Logs");
            let detalhe = format!("{}/mpv-detalhe.log", logs);
            // sem placa de som o mpv tocava o vídeo inteiro e saía com 2 ("audio output
            // initialization failed"); com o fallback ele toca sem som
            let mut cmd: Vec<String> = vec!["mpv".into(), "--msg-level=all=warn".into(),
                                            "--audio-fallback-to-null=yes".into(), format!("--log-file={}", detalhe)];
            if self.console {
                cmd.push("--vo=drm".into());
            }
            cmd.push(e.caminho.clone());
            let rc = self.externo(&cmd, Some(&format!("{}/mpv.log", logs)));
            if rc != 0 && rc != 4 {
                // 4 = saiu pelo teclado (q/Esc)
                self.msg = format!("A prévia falhou (mpv saiu com {}); detalhes em Logs/mpv-detalhe.log", rc);
            }
        } else if quem("ffplay").is_some() {
            let cmd: Vec<String> = ["ffplay", "-autoexit", "-loglevel", "error", &e.caminho].iter()
                .map(|s| s.to_string()).collect();
            self.externo(&cmd, None);
        } else {
            self.msg = "Prévia indisponível: mpv e ffplay ausentes.".into();
        }
    }

    fn info(&mut self) {
        let Some(e) = self.b.selecionado().cloned().filter(|e| !e.pasta) else {
            self.msg = "Selecione um arquivo.".into();
            return;
        };
        let texto = texto_info(&e);
        self.ver_texto("Informações", &texto, None, "");
    }

    fn gpu(&mut self) {
        let leituras = match guard_json(&["sample", "--json"], None) {
            Some(Valor::Lista(l)) if !l.is_empty() => l,
            _ => {
                self.ver_texto("GPU", "Nenhuma GPU encontrada (AMD pelo sysfs /sys/class/drm ou NVIDIA pelo \
                                       nvidia-smi).", None, "");
                return;
            }
        };
        let dispositivos = match guard_json(&["detect", "--json"], None) {
            Some(Valor::Lista(l)) => l,
            _ => Vec::new(),
        };
        let mut out: Vec<String> = Vec::new();
        for l in &leituras {
            let id = l.get("device_id").and_then(Valor::texto).unwrap_or("?");
            let d = dispositivos.iter().find(|d| d.get("id").and_then(Valor::texto) == Some(id));
            let campo = |k: &str| d.and_then(|d| d.get(k)).and_then(Valor::texto).unwrap_or("None").to_string();
            out.push(format!("{} ({}, driver {})", id, campo("pci_device"), campo("driver")));
            if let Some(Valor::Obj(m)) = l.get("metrics") {
                for (k, v) in m {
                    let val = v.num().map_or("indisponível".into(), |n| format!("{:.1}", n));
                    out.push(format!("  {:<16} {}", k, val));
                }
            }
            if let Some(Valor::Lista(erros)) = l.get("errors") {
                out.extend(erros.iter().filter_map(Valor::texto).map(|e| format!("  aviso: {}", e)));
            }
        }
        self.ver_texto("GPU — somente leitura", &out.join("\n"), None, "");
    }

    /// Roda `minivideo-modelos --workspace R <args>`: (sucesso, stdout, stderr).
    fn cmd_modelos(&self, args: &[&str]) -> (bool, String, String) {
        match Command::new("minivideo-modelos").arg("--workspace").arg(&self.ws.raiz).args(args)
            .stdin(Stdio::null()).output() {
            Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(),
                      String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => (false, String::new(), format!("minivideo-modelos não executa: {}", e)),
        }
    }

    /// `Saidas/<nome>_editado.mp4`, sem sobrescrever (`_2`, `_3`...).
    fn saida_padrao(&self, entrada: &str) -> String {
        let nome = std::path::Path::new(entrada).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let base = format!("{}/{}_editado", self.ws.pasta("Saidas"), nome);
        let mut out = format!("{}.mp4", base);
        let mut i = 2;
        while std::path::Path::new(&out).exists() {
            out = format!("{}_{}.mp4", base, i);
            i += 1;
        }
        out
    }

    /// T: pedido → Diretor, Editor e Fiscal (JSON validado) → plano explicado → E executa
    /// em segundo plano o mesmo plano que foi mostrado.
    /// Midia/gerado-NNN.mp4, o primeiro nome livre.
    fn saida_gerada(&self) -> String {
        let midia = self.ws.pasta("Midia");
        (1..10000).map(|i| format!("{}/gerado-{:03}.mp4", midia, i))
            .find(|p| !std::path::Path::new(p).exists()).unwrap_or_else(|| format!("{}/gerado.mp4", midia))
    }

    fn terminal(&mut self, pedido: Option<String>) {
        let entrada = self.b.selecionado().filter(|e| e.tipo() == "vídeo").map(|e| e.caminho.clone());
        let pedido = match pedido {
            Some(p) => Some(p),
            None => self.perguntar("Terminal de prompt - descreva a edição (ex.: cena 1: 00:00:00 até 00:00:05 \
                                    limpe o áudio; cena 2: ...)"),
        };
        let Some(pedido) = pedido.filter(|p| !p.is_empty()) else { return };
        self.msg = format!("Diretor, Editor e Fiscal planejando{}", self.ell());
        self.desenhar();
        let mut cmd = Command::new("minivideo-agentes");
        cmd.arg("--workspace").arg(&self.ws.raiz).args(["especialistas", "planejar", &pedido]).stdin(Stdio::null());
        if let Some(e) = &entrada {
            cmd.arg("--entrada").arg(e);
        }
        let (ok, out, err) = match cmd.output() {
            Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(),
                      String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => (false, String::new(), format!("minivideo-agentes não executa: {}", e)),
        };
        const MARCA: &str = "Plano completo (JSON validado): ";
        let plano = out.lines().find_map(|l| l.strip_prefix(MARCA)).map(String::from);
        let Some(plano) = plano.filter(|_| ok) else {
            self.msg = "Plano recusado (nada foi executado).".into();
            let motivo = err.strip_prefix("minivideo-agentes: ").unwrap_or(&err).to_string();
            self.ver_texto("Plano", &format!("Não foi possível planejar: {}", motivo.trim_start_matches("não foi possível planejar: ")), None, "");
            return;
        };
        let resumo: Vec<&str> = out.lines().filter(|l| !l.starts_with(MARCA)).collect();
        let job = resumo.first().and_then(|l| l.strip_prefix("Job ")).and_then(|l| l.split(' ').next()).unwrap_or("?").to_string();
        self.msg = format!("Plano {} pronto (nada foi executado).", job);
        self.desenhar();
        // Entrada e saída no topo: com o plano longo o fim do texto fica fora da tela, e quem
        // confirma com E precisa ver qual arquivo será editado.
        let (topo, rodape, saida) = match &entrada {
            Some(e) => {
                let s = self.saida_padrao(e);
                (format!("Entrada: {}\nSaída:   {}", e, s), "E executar · Esc cancelar", Some(s))
            }
            // Gerar vídeo (stable-diffusion.cpp) não precisa de entrada: o clipe novo vai para Midia/.
            None if fs::read_to_string(&plano).map_or(false, |t| so_geracao(&t)) => {
                let s = self.saida_gerada();
                (format!("Geração de vídeo (sem entrada)\nSaída:   {}", s), "E gerar · Esc cancelar", Some(s))
            }
            None => ("Para executar, selecione um vídeo na lista de arquivos antes de abrir o terminal.".to_string(), "Esc fechar", None),
        };
        let texto = format!("{}\n\n{}", topo, resumo.join("\n"));
        let k = self.ver_texto("Plano dos especialistas (nada foi executado)", &texto, Some(rodape), "e");
        let Some(saida) = saida.filter(|_| k == Tecla::Car('e')) else { return };
        if self.ler_job() {
            self.msg = "Já existe um job em execução.".into();
            return;
        }
        // Processo à parte, em grupo próprio: o job continua se a janela fechar e grava o
        // andamento em Jobs/.ui-job.json (a barra de estado mostra).
        use std::os::unix::process::CommandExt;
        let filho = Command::new("minivideo-agentes").arg("--workspace").arg(&self.ws.raiz)
            .args(["especialistas", "executar-plano", &plano, "-o", &saida, "--estado-ui"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
        match filho {
            Ok(mut f) => {
                std::thread::spawn(move || f.wait()); // sem processo zumbi
                self.msg.clear();
                self.status_job = format!("Executando job {}{} (Logs/ e Jobs/ mostram cada etapa)", job, self.ell());
            }
            Err(e) => self.msg = format!("minivideo-agentes não executa: {}", e),
        }
    }

    // ---------- assistente de prompts (C) ----------
    /// `minivideo-prompts --estado ARQ <args>` → JSON da tela (ou o erro).
    fn cmd_prompts(&self, estado: &str, args: &[&str]) -> Result<Valor, String> {
        let o = Command::new("minivideo-prompts").arg("--estado").arg(estado).args(args).stdin(Stdio::null()).output()
            .map_err(|e| format!("minivideo-prompts não executa: {}", e))?;
        if !o.status.success() {
            return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
        }
        json::ler(String::from_utf8_lossy(&o.stdout).trim())
    }

    /// Projeto aberto (pasta dentro de Projetos/) ou Projetos/geral.
    fn pasta_projeto(&self) -> String {
        let projetos = self.ws.pasta("Projetos");
        if self.b.atual.starts_with(&format!("{}/", projetos)) {
            self.b.atual.clone()
        } else {
            format!("{}/geral", projetos)
        }
    }

    /// /llm: sobe o llama-server só em 127.0.0.1 com o menor GGUF de Modelos/llm.
    fn iniciar_llm(&mut self) -> String {
        if self.servidor.is_some() {
            return "O LLM local já está ligado.".into();
        }
        let pasta = format!("{}/llm", self.ws.pasta("Modelos"));
        let gguf = fs::read_dir(&pasta).into_iter().flatten().flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".gguf"))
            .filter_map(|e| Some((e.metadata().ok()?.len(), e.path().to_string_lossy().into_owned())))
            .min().map(|(_, p)| p);
        let Some(gguf) = gguf else {
            return "Nenhum .gguf em Modelos/llm (ex.: Qwen3-1.7B). Veja a tecla M; sem ele o assistente continua com \
                    perguntas guiadas.".into();
        };
        if quem("llama-server").is_none() {
            return "llama-server ausente neste sistema.".into();
        }
        let nome = gguf.rsplit('/').next().unwrap_or(&gguf).to_string();
        self.msg = format!("Carregando {} no llama-server{}", nome, self.ell());
        self.desenhar();
        let log_arq = format!("{}/llama-server.log", self.ws.pasta("Logs"));
        let log = fs::OpenOptions::new().create(true).append(true).open(&log_arq);
        let mut cmd = Command::new("llama-server");
        cmd.args(["-m", &gguf, "--host", "127.0.0.1", "--port", "8089", "-c", "4096", "-ngl", "99"]).stdin(Stdio::null());
        match log.and_then(|l| Ok((l.try_clone()?, l))) {
            Ok((a, b)) => {
                cmd.stdout(a).stderr(b);
            }
            Err(_) => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        use std::os::unix::process::CommandExt;
        let mut filho = match cmd.process_group(0).spawn() {
            Ok(f) => f,
            Err(e) => return format!("Não foi possível ligar o LLM: {}", e),
        };
        let fim = Instant::now() + std::time::Duration::from_secs(180);
        let pronto = loop {
            if let Ok(Some(st)) = filho.try_wait() {
                self.msg.clear();
                return format!("Não foi possível ligar o LLM: llama-server saiu com código {} (ver {})",
                               st.code().unwrap_or(-1), log_arq);
            }
            let ok = Command::new("curl").args(["-s", "--noproxy", "*", "--max-time", "2", "http://127.0.0.1:8089/health"])
                .stdin(Stdio::null()).stderr(Stdio::null()).output().ok()
                .and_then(|o| json::ler(String::from_utf8_lossy(&o.stdout).trim()).ok())
                .map_or(false, |v| v.get("status").and_then(Valor::texto) == Some("ok"));
            if ok {
                break true;
            }
            if Instant::now() >= fim {
                break false;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        };
        self.msg.clear();
        if !pronto {
            let _ = filho.kill();
            let _ = filho.wait();
            return format!("Não foi possível ligar o LLM: llama-server não ficou pronto em 180 s (ver {})", log_arq);
        }
        self.servidor = Some(filho);
        // O mesmo servidor atende o terminal T: Diretor e Editor passam a usar o Qwen (modo auto).
        std::env::set_var("MINI_IA_VIDEOS_ORCHESTRATOR_URL", "http://127.0.0.1:8089/v1");
        std::env::set_var("MINI_IA_VIDEOS_ORCHESTRATOR_MODEL", "local");
        if std::env::var("MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT").map_or(true, |x| x.is_empty()) {
            std::env::set_var("MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT", "120"); // 1.7B na CPU pode passar de 30 s
        }
        format!("LLM local ligado ({}). As próximas falas usam o Qwen, e o terminal T também (Diretor e Editor).", nome)
    }

    fn desenhar_assistente(&mut self, tela: &Valor, entrada: &str, aviso: &str) {
        let (h, w) = (self.t.altura, self.t.largura);
        let (top, bottom) = (1usize, h.saturating_sub(3));
        let txt = |v: &Valor, k: &str| v.get(k).and_then(Valor::texto).unwrap_or("").to_string();
        self.por(0, 0, "", Cor::Mesa, Some(w));
        self.por(top, 0, &format!(" {}", txt(tela, "titulo")), Cor::Titulo, Some(w));
        let lw = 30usize.max(w * 3 / 5).min(w.saturating_sub(2));
        let rw = w.saturating_sub(lw + 1);
        let mut linhas: Vec<String> = Vec::new();
        if let Some(Valor::Lista(d)) = tela.get("dialogo") {
            for fala in d {
                let quem = if txt(fala, "papel") == "usuario" { "Você: " } else { "Assistente: " };
                let texto = txt(fala, "texto");
                let paras: Vec<&str> = if texto.is_empty() { vec![""] } else { texto.lines().collect() };
                for (i, para) in paras.iter().enumerate() {
                    let q = quebrar(&format!("{}{}", if i == 0 { quem } else { "  " }, para), lw.saturating_sub(2));
                    if q.is_empty() { linhas.push(String::new()) } else { linhas.extend(q) }
                }
                linhas.push(String::new());
            }
        }
        let area = bottom.saturating_sub(top + 2);
        let ini = linhas.len().saturating_sub(area);
        for i in 0..area {
            let l = linhas.get(ini + i).cloned().unwrap_or_default();
            self.por(top + 1 + i, 0, &format!(" {}", l), Cor::Janela, Some(lw));
        }
        let mut lado: Vec<(String, bool)> = vec![("Ficha do vídeo".into(), true)];
        if let Some(Valor::Lista(f)) = tela.get("ficha") {
            lado.extend(f.iter().filter_map(Valor::texto).map(|l| (l.to_string(), false)));
        }
        if let Some(p) = tela.get("prompt").and_then(Valor::texto) {
            lado.push((String::new(), false));
            lado.push(("Prompt".into(), true));
            lado.extend(quebrar(p, rw.saturating_sub(2)).into_iter().map(|l| (l, false)));
            lado.push((txt(tela, "parametros"), false));
        }
        for i in 0..area {
            let (l, tit) = lado.get(i).cloned().unwrap_or_default();
            self.por(top + 1 + i, lw + 1, &format!(" {}", l), if tit { Cor::Fraco } else { Cor::Janela }, Some(rw));
        }
        let vis: String = entrada.chars().skip(entrada.chars().count().saturating_sub(w.saturating_sub(6))).collect();
        self.por(bottom - 1, 0, &format!(" > {}", vis), Cor::Sel, Some(w));
        let dica = if aviso.is_empty() { "Enter envia · /pronto /salvar /enviar /refinar /llm /modelo /ficha /novo · Esc sai" } else { aviso };
        self.por(bottom, 0, &format!(" {}", dica), Cor::Barra, Some(w));
        for y in bottom + 1..h {
            self.por(y, 0, "", Cor::Mesa, Some(w));
        }
        self.t.cursor(Some((bottom - 1, (3 + vis.chars().count()).min(w.saturating_sub(2)))));
        self.t.mostrar();
    }

    /// C: diálogo → prompt para Wan/LTX. Cada fala roda `minivideo-prompts turno` com o
    /// estado num arquivo; /llm liga o Qwen local, /enviar manda o prompt para o terminal T.
    fn assistente(&mut self) {
        self.titulo(Some("Assistente de prompts"));
        let estado = format!("{}/.ui-assistente-{}.json", self.ws.pasta("Jobs"), std::process::id());
        let _ = fs::remove_file(&estado);
        let mut tela = match self.cmd_prompts(&estado, &["turno"]) {
            Ok(t) => t,
            Err(e) => {
                self.msg = format!("Assistente indisponível: {}", e);
                return;
            }
        };
        let mut buf: Vec<char> = Vec::new();
        let mut aviso = String::new();
        loop {
            self.titulo(Some("Assistente de prompts"));
            let entrada: String = buf.iter().collect();
            self.desenhar_assistente(&tela, &entrada, &aviso);
            let Some(k) = self.t.tecla(-1) else { continue };
            match k {
                Tecla::Esc => break,
                Tecla::Apagar => {
                    buf.pop();
                    continue;
                }
                Tecla::Car(c) if !c.is_control() => {
                    buf.push(c);
                    continue;
                }
                Tecla::Enter => {}
                _ => continue,
            }
            let texto = buf.iter().collect::<String>().trim().to_string();
            buf.clear();
            aviso.clear();
            let cmd = if texto.starts_with('/') { texto.split_whitespace().next().unwrap_or("").to_lowercase() } else { String::new() };
            let r = match cmd.as_str() {
                "/llm" => {
                    let m = self.iniciar_llm();
                    self.cmd_prompts(&estado, &["turno", "--", &texto, &m])
                }
                "/salvar" | "/enviar" | "/refinar" => {
                    if cmd == "/refinar" {
                        let a = format!("Refinando com o LLM local{}", self.ell());
                        self.desenhar_assistente(&tela, "", &a);
                    }
                    let pasta = self.pasta_projeto();
                    let mut args = vec!["resultado"];
                    if cmd == "/refinar" {
                        args.push("--refinar");
                    }
                    if cmd == "/salvar" {
                        args.extend(["--salvar", pasta.as_str()]);
                    }
                    self.cmd_prompts(&estado, &args)
                }
                _ if texto.is_empty() => continue,
                _ => {
                    let a = format!("Pensando{}", self.ell());
                    self.desenhar_assistente(&tela, "", &a);
                    self.cmd_prompts(&estado, &["turno", "--", &texto])
                }
            };
            match r {
                Err(e) => aviso = format!("Não foi possível: {}", e),
                Ok(t) => {
                    tela = t;
                    aviso = tela.get("aviso").and_then(Valor::texto).unwrap_or("").to_string();
                    if let Some(c) = tela.get("salvo").and_then(Valor::texto).filter(|_| aviso.is_empty()) {
                        let rel = c.strip_prefix(&format!("{}/", self.ws.raiz)).unwrap_or(c).to_string();
                        aviso = format!("Salvo em {}", rel);
                        self.b.atualizar();
                    }
                    if cmd == "/enviar" && aviso.is_empty() {
                        if let Some(p) = tela.get("doc").and_then(|d| d.get("prompt")).and_then(Valor::texto).map(String::from) {
                            self.t.cursor(None);
                            self.terminal(Some(format!("gere um vídeo: {}", p)));
                        }
                    }
                }
            }
        }
        self.t.cursor(None);
        let _ = fs::remove_file(&estado);
    }

    /// A: agentes e disponibilidade real (ferramenta, pesos, dispositivo).
    fn agentes(&mut self) {
        self.msg = format!("Conferindo agentes e dispositivos{}", self.ell());
        self.desenhar();
        let texto = match Command::new("minivideo-agentes").arg("--workspace").arg(&self.ws.raiz).arg("painel")
            .stdin(Stdio::null()).output() {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
            Ok(o) => String::from_utf8_lossy(&o.stderr).into_owned(),
            Err(e) => format!("minivideo-agentes não executa: {}", e),
        };
        self.msg.clear();
        self.ver_texto("Agentes", texto.trim_end(), None, "");
    }

    /// M: recomendados, o que há em Modelos/ e o catálogo; B baixa um modelo (com sha256 conferido).
    fn modelos(&mut self) {
        let (ok, texto, erro) = self.cmd_modelos(&["painel"]);
        let texto = if ok { texto } else { erro };
        let k = self.ver_texto("Modelos", texto.trim_end(), Some("B baixar · Esc/Enter fecha · Setas rolam"), "b");
        if k != Tecla::Car('b') {
            return;
        }
        let ids: Vec<String> = texto.lines().filter_map(|l| l.strip_prefix(" *"))
            .filter_map(|r| r.split_whitespace().next()).map(String::from).collect();
        let Some(id) = self.perguntar(&format!("Baixar qual modelo? ({})", ids.join(", "))).filter(|x| !x.is_empty()) else {
            return;
        };
        self.msg = format!("Consultando o Hugging Face{}", self.ell());
        self.desenhar();
        let (ok, saida, erro) = self.cmd_modelos(&["baixar", &id]);
        if !ok {
            self.msg = format!("Recusado: {}", erro.trim_start_matches("recusado: "));
            return;
        }
        // "<nome> (<tamanho>) · sha256 <hash ou NÃO publicado>"
        let linha = saida.lines().next().unwrap_or("").to_string();
        let (rotulo, sha) = linha.split_once(" · sha256 ").unwrap_or((linha.as_str(), ""));
        let sem_hash = sha.starts_with("NÃO");
        let aviso = if sem_hash { " SEM sha256 publicado!" } else { "" };
        let resp = self.perguntar(&format!("Baixar {}{}? (s/N)", rotulo, aviso)).unwrap_or_default().to_lowercase();
        if resp != "s" && resp != "sim" {
            self.msg = "Cancelado.".into();
            return;
        }
        self.msg = format!("Baixando {} e conferindo o sha256{}", rotulo, self.ell());
        self.desenhar();
        let mut args = vec!["baixar", id.as_str(), "--confirmar"];
        if sem_hash {
            args.push("--aceitar-sem-hash");
        }
        let (ok, saida, erro) = self.cmd_modelos(&args);
        self.msg = if ok {
            let caminho = saida.lines().find_map(|l| l.strip_prefix("Baixado e conferido: ")).unwrap_or("").to_string();
            let rel = caminho.strip_prefix(&format!("{}/", self.ws.raiz.trim_end_matches('/'))).unwrap_or(&caminho).to_string();
            format!("Pronto: {}", rel)
        } else {
            format!("Recusado: {}", erro.trim_start_matches("recusado: "))
        };
        self.b.atualizar();
    }

    /// D: auditoria (minivideo-audit); R gera o relatório completo (minivideo-diagnostico).
    fn diagnostico(&mut self) {
        self.msg = format!("Coletando diagnóstico{}", self.ell());
        self.desenhar();
        let modelos = self.ws.pasta("Modelos");
        let texto = match Command::new("minivideo-audit")
            .args(["--models-dir", &modelos, "--models-dir", "/usr/share/minivideo/modelos"])
            .stdin(Stdio::null()).stderr(Stdio::null()).output() {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
            Ok(o) => format!("minivideo-audit saiu com {}.", o.status),
            Err(e) => format!("minivideo-audit não executa: {}", e),
        };
        let k = self.ver_texto("Diagnóstico", &texto,
                               Some("R gera relatório completo para enviar (testa GPU e VA-API) · Esc fecha"), "r");
        self.msg.clear();
        if k != Tecla::Car('r') {
            return;
        }
        self.msg = format!("Gerando relatório (testes curtos de GPU, VA-API, RIFE e Real-ESRGAN){}", self.ell());
        self.desenhar();
        let saida = Command::new("minivideo-diagnostico").args(["--relatorio", "--workspace", &self.ws.raiz])
            .stdin(Stdio::null()).stderr(Stdio::null()).output();
        self.msg = match saida {
            Ok(o) if o.status.success() => {
                let t = String::from_utf8_lossy(&o.stdout).into_owned();
                let campo = |p: &str| t.lines().find_map(|l| l.strip_prefix(p)).unwrap_or("").to_string();
                let arquivo = campo("Relatório: ");
                let arquivo = arquivo.trim_end_matches(" (e .json)");
                let nome = arquivo.rsplit('/').next().unwrap_or(arquivo);
                let falhas = campo("Testes com falha: ");
                format!("Relatório em Logs/{} · falhas: {}", nome, if falhas == "nenhum" { "nenhuma" } else { &falhas })
            }
            Ok(o) => format!("minivideo-diagnostico saiu com {}.", o.status),
            Err(e) => format!("minivideo-diagnostico não executa: {}", e),
        };
        self.b.atualizar();
    }

    fn nova_pasta(&mut self) {
        let rotulo = format!("Nova pasta em {}", self.b.relativo());
        if let Some(nome) = self.perguntar(&rotulo).filter(|n| !n.is_empty()) {
            match self.b.nova_pasta(&nome) {
                Ok(_) => {
                    self.b.painel = Painel::Arquivos;
                    self.msg = format!("Pasta criada: {}", nome);
                }
                Err(e) => self.msg = e,
            }
        }
    }

    // ---------- laço ----------
    pub fn rodar(&mut self) {
        loop {
            self.desenhar();
            let Some(k) = self.t.tecla(500) else { continue };
            self.msg.clear();
            match k {
                Tecla::Car('q' | 'Q') => {
                    if self.ler_job() {
                        self.msg = "Há um job em execução; aguarde terminar.".into();
                        continue;
                    }
                    return;
                }
                Tecla::Tab => self.b.alternar(),
                Tecla::Baixo | Tecla::Car('j') => self.b.mover(1),
                Tecla::Cima | Tecla::Car('k') => self.b.mover(-1),
                Tecla::PgDn => self.b.mover(10),
                Tecla::PgUp => self.b.mover(-10),
                Tecla::Direita if self.b.painel == Painel::Pastas => self.b.alternar(),
                Tecla::Enter | Tecla::Direita => {
                    if self.b.entrar().is_some() {
                        self.info();
                    }
                }
                Tecla::Apagar | Tecla::Esc | Tecla::Esquerda => self.b.voltar(),
                Tecla::F1 | Tecla::Car('?') => {
                    self.ver_texto("Ajuda", AJUDA, None, "");
                }
                Tecla::Car(c) => match c.to_ascii_lowercase() {
                    'p' => self.previa(),
                    'i' => self.info(),
                    't' => self.terminal(None),
                    'a' => self.agentes(),
                    'c' => self.assistente(),
                    'u' => self.atualizacoes(),
                    'm' => self.modelos(),
                    'g' => self.gpu(),
                    'd' => self.diagnostico(),
                    'n' => self.nova_pasta(),
                    's' => {
                        let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
                        self.externo(&[sh], None);
                    }
                    'r' => {
                        self.b.atualizar();
                        self.msg = "Lista e agentes atualizados.".into();
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    pub fn encerrar(&mut self) {
        self.t.sair();
    }
}

/// Informações do arquivo pelo ffprobe (o mesmo resumo da versão Python).
pub fn texto_info(e: &Item) -> String {
    let cab = format!("{}\n{}", e.caminho, tamanho_humano(e.tamanho));
    if quem("ffprobe").is_none() {
        return format!("{}\n\nffprobe ausente: detalhes indisponíveis.", cab);
    }
    let out = Command::new("ffprobe").args(["-v", "error", "-print_format", "json", "-show_streams", "-show_format"])
        .arg(&e.caminho).stdin(Stdio::null()).output();
    let out = match out {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            let err: String = String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect();
            return format!("{}\n\nNão é mídia legível: ffprobe não conseguiu ler {}: {}", cab, e.caminho, err);
        }
        Err(err) => return format!("{}\n\nNão é mídia legível: {}", cab, err),
    };
    let Ok(d) = json::ler(&String::from_utf8_lossy(&out.stdout)) else {
        return format!("{}\n\nNão é mídia legível: saída do ffprobe inválida", cab);
    };
    let fluxos = match d.get("streams") {
        Some(Valor::Lista(l)) => l.clone(),
        _ => Vec::new(),
    };
    let do_tipo = |t: &str| fluxos.iter().find(|s| s.get("codec_type").and_then(Valor::texto) == Some(t)).cloned();
    let (video, audio) = (do_tipo("video"), do_tipo("audio"));
    let num_ou_texto = |v: Option<&Valor>| match v {
        Some(Valor::Num(n)) => format!("{}", n),
        Some(Valor::Texto(s)) => s.clone(),
        _ => "None".into(),
    };
    let duracao = d.get("format").and_then(|f| f.get("duration")).and_then(Valor::texto)
        .and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let mut linhas = vec![e.caminho.clone(), format!("Tamanho: {}", tamanho_humano(e.tamanho)),
                          format!("Duração: {:.2} s", duracao)];
    if let Some(v) = &video {
        let fps = v.get("r_frame_rate").and_then(Valor::texto).and_then(|r| {
            let (n, d) = r.split_once('/')?;
            let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
            if d != 0.0 { Some(n / d) } else { None }
        }).unwrap_or(0.0);
        linhas.push(format!("Vídeo: {} {}x{} {:.2} fps", num_ou_texto(v.get("codec_name")),
                            num_ou_texto(v.get("width")), num_ou_texto(v.get("height")), fps));
    }
    linhas.push(match &audio {
        Some(a) => format!("Áudio: {} {} Hz", num_ou_texto(a.get("codec_name")), num_ou_texto(a.get("sample_rate"))),
        None => "Áudio: nenhum".into(),
    });
    linhas.join("\n")
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::path::Path;

    #[test]
    fn barra_cabe_na_largura() {
        assert!(barra_de_teclas(200).contains("Q Sair") && barra_de_teclas(200).contains("G GPU"));
        let estreita = barra_de_teclas(70);
        assert!(estreita.chars().count() < 70 && estreita.contains("F1 Ajuda") && estreita.contains("Q Sair"));
        assert!(!estreita.contains("N Pasta"));
    }

    #[test]
    fn quebra_como_textwrap() {
        assert_eq!(quebrar("", 10), Vec::<String>::new());
        assert_eq!(quebrar("  Tab  alterna", 40), vec!["  Tab  alterna"]);
        assert_eq!(quebrar("um dois tres quatro", 9), vec!["um dois", "tres", "quatro"]);
        assert_eq!(quebrar("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn texto_ascii_no_console() {
        assert_eq!(ascii("a — b … ◄ 40°C"), "a - b ... < 40oC");
    }

    #[test]
    fn existe_caminho_para_a_pasta() {
        assert!(Path::new("/").exists());
    }
}

/// Valor do histórico como o Python mostra (str() de cada campo).
fn valor_curto(v: &Valor) -> String {
    match v {
        Valor::Nulo => "None".into(),
        Valor::Bool(b) => if *b { "True".into() } else { "False".into() },
        Valor::Texto(t) => t.clone(),
        outro => outro.escrever(),
    }
}

/// O plano (texto JSON do job gravado em Jobs/) só gera: cada cena começa pelo agente "gerador".
fn so_geracao(plano: &str) -> bool {
    let Ok(v) = json::ler(plano) else { return false };
    let Some(Valor::Lista(ops)) = v.get("editor").and_then(|e| e.get("operacoes")) else { return false };
    let mut vistas: Vec<&str> = Vec::new();
    let mut ok = !ops.is_empty();
    for op in ops {
        let cena = op.get("cena").and_then(Valor::texto).unwrap_or("");
        if !vistas.contains(&cena) {
            vistas.push(cena);
            ok &= op.get("agente").and_then(Valor::texto) == Some("gerador");
        }
    }
    ok
}
