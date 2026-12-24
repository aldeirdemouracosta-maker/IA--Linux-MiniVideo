//! Assistente de prompts (diálogo → prompt no formato de cada modelo generativo).
//!
//! A cada fala, a ficha do vídeo é preenchida e o assistente pergunta o que falta.
//! Dois motores: regras (sempre disponível) e o LLM local (Qwen via llama-server), cuja
//! resposta é JSON validado por schema; nada é executado. No fim, `montar` gera o prompt
//! do modelo escolhido; o LLM pode reescrevê-lo em inglês corrido (refino).
//!
//! As dimensões de "estética de cinema" seguem a ideia do extensor de prompts do Wan2.2
//! (Apache-2.0) e a estrutura do LTX-Video; o texto, as listas e as regras são próprios.

use crate::agentes::{self, normalizar};
use crate::comum;
use crate::especialistas::ClienteLlm;
use crate::esquema;
use crate::json::{self, Valor};
use crate::regex::Regex;
use std::fs;

pub const FORMATO: &str = "minivideo-prompt/1";
const PULAR: [&str; 10] = ["", "pular", "pula", "tanto faz", "qualquer", "nao sei", "nenhum", "nada", "-", ""];

pub const CONVERSA_SISTEMA: &str = "Você é o assistente de prompts de um editor de vídeo local. A cada fala do usuário, atualize a \
ficha do vídeo só com o que ele disse; não invente detalhes. Nos campos de escolha use exatamente \
um dos rótulos listados. Depois escreva UMA pergunta curta, em português, sobre o campo mais \
importante que ainda falta (ordem: assunto, acao, cenario, estilo, periodo, luz, plano, angulo, \
movimento, tom, orientacao, duracao_s, evitar). Se nada faltar, deixe a pergunta vazia. \
Responda somente com o objeto JSON do schema.";
pub const REFINO_SISTEMA: &str = "You are a cinematographer writing a prompt for a text-to-video model. Rewrite the draft as one \
flowing paragraph in English, in chronological order: the main action first, then movements and \
gestures, the appearance of the subjects, the background, camera angle and movement, lighting and \
colors. Keep every fact from the draft, add no new subjects, no mood or literary commentary, at most \
150 words. Answer only with the JSON object of the schema.";

// ---------------- vocabulário ----------------

pub type Opcao = (&'static str, &'static str, &'static [&'static str]);

pub struct Campo {
    pub id: &'static str,
    pub pergunta: &'static str,
    pub obrigatorio: bool,
    pub opcoes: &'static [Opcao],
}

/// Na ordem das perguntas: primeiro o conteúdo, depois a estética.
pub const CAMPOS: [Campo; 13] = [
    Campo { id: "assunto", pergunta: "Quem ou o que aparece? (pessoa, animal, objeto, lugar)", obrigatorio: true, opcoes: &[] },
    Campo { id: "acao", pergunta: "O que acontece na cena? Descreva o movimento principal.", obrigatorio: false, opcoes: &[] },
    Campo { id: "cenario", pergunta: "Onde se passa? Descreva o ambiente ao fundo.", obrigatorio: false, opcoes: &[] },
    Campo { id: "estilo", pergunta: "Qual estilo?", obrigatorio: false, opcoes: &[
        ("realista (cinema)", "photorealistic, cinematic film look", &["realista", "cinema", "filme", "real"]),
        ("documentário", "documentary style, natural handheld feel", &["documentario"]),
        ("animação 3D", "3D animated style, soft global illumination", &["3d", "pixar"]),
        ("animação 2D", "2D hand-drawn animation style", &["2d", "desenho", "anime", "cartoon"]),
        ("publicidade", "clean commercial advertising look", &["publicidade", "comercial", "propaganda", "produto"]),
    ] },
    Campo { id: "periodo", pergunta: "Em que momento do dia?", obrigatorio: false, opcoes: &[
        ("dia", "daytime", &["dia", "manha", "tarde"]),
        ("noite", "night time", &["noite", "noturn"]),
        ("amanhecer", "dawn", &["amanhecer", "madrugada", "aurora"]),
        ("pôr do sol", "golden hour sunset", &["por do sol", "entardecer", "crepusculo", "golden hour"]),
    ] },
    Campo { id: "luz", pergunta: "Como é a luz?", obrigatorio: false, opcoes: &[
        ("luz do sol", "natural sunlight", &["luz do sol", "sol forte", "ensolarad"]),
        ("nublado (suave)", "soft overcast light", &["nublad", "suave", "difusa"]),
        ("luz artificial", "practical artificial lighting from lamps", &["lampada", "artificial", "estudio"]),
        ("luar", "cool moonlight", &["luar", "lua"]),
        ("fogo / velas", "warm firelight", &["fogo", "vela", "fogueira", "lareira"]),
        ("neon", "colorful neon lighting", &["neon"]),
    ] },
    Campo { id: "plano", pergunta: "Enquadramento (tamanho do plano)?", obrigatorio: false, opcoes: &[
        ("close-up", "close-up shot", &["close", "rosto", "detalhe"]),
        ("plano médio", "medium shot", &["plano medio", "cintura", "medio"]),
        ("plano aberto", "wide shot", &["aberto", "corpo inteiro", "plano geral", "panorama"]),
        ("plano muito aberto", "extreme wide shot", &["muito aberto", "paisagem"]),
    ] },
    Campo { id: "angulo", pergunta: "Ângulo da câmera?", obrigatorio: false, opcoes: &[
        ("altura dos olhos", "eye-level angle", &["altura dos olhos", "frontal"]),
        ("de baixo", "low-angle shot", &["de baixo", "contra-plongee", "baixo para cima"]),
        ("de cima", "high-angle shot", &["de cima", "plongee", "cima para baixo"]),
        ("aéreo (drone)", "aerial drone shot", &["drone", "aere"]),
        ("sobre o ombro", "over-the-shoulder shot", &["ombro"]),
    ] },
    Campo { id: "movimento", pergunta: "A câmera se move?", obrigatorio: false, opcoes: &[
        ("parada", "static camera", &["parada", "fixa", "tripe"]),
        ("acompanha (travelling)", "smooth tracking shot following the subject", &["acompanha", "travelling", "segue"]),
        ("panorâmica", "slow pan", &["panoramica", "pan"]),
        ("aproxima (zoom in)", "slow push-in", &["aproxima", "zoom in", "push"]),
        ("afasta (zoom out)", "slow pull-back", &["afasta", "zoom out"]),
        ("na mão", "handheld camera", &["na mao", "tremida"]),
        ("gira em volta", "orbiting camera around the subject", &["orbita", "gira em volta", "360"]),
    ] },
    Campo { id: "tom", pergunta: "Tom de cor?", obrigatorio: false, opcoes: &[
        ("quente", "warm color palette", &["quente", "dourad", "alaranjad"]),
        ("frio", "cool color palette", &["frio", "azulad"]),
        ("neutro", "natural neutral colors", &["neutro", "natural"]),
    ] },
    Campo { id: "orientacao", pergunta: "Horizontal (16:9) ou vertical (9:16)?", obrigatorio: false, opcoes: &[
        ("horizontal 16:9", "landscape", &["horizontal", "16:9", "paisagem youtube"]),
        ("vertical 9:16", "portrait", &["vertical", "9:16", "reels", "tiktok", "shorts", "stories"]),
    ] },
    Campo { id: "duracao_s", pergunta: "Duração em segundos? (ex.: 5)", obrigatorio: false, opcoes: &[] },
    Campo { id: "evitar", pergunta: "Algo que NÃO pode aparecer? (vira o prompt negativo; Enter pula)", obrigatorio: false, opcoes: &[] },
];

pub fn campo(id: &str) -> Option<&'static Campo> {
    CAMPOS.iter().find(|c| c.id == id)
}

pub fn opcoes(id: &str) -> &'static [Opcao] {
    campo(id).map_or(&[], |c| c.opcoes)
}

pub fn ingles(id: &str, rotulo: &str) -> Option<&'static str> {
    opcoes(id).iter().find(|(r, _, _)| *r == rotulo).map(|(_, en, _)| *en)
}

/// `k` aparece em `t` sem letra a-z logo antes (o `(?<![a-z])` da versão Python).
fn aparece(t: &str, k: &str) -> bool {
    t.match_indices(k).any(|(i, _)| !t[..i].chars().next_back().map_or(false, |c| c.is_ascii_lowercase()))
}

/// Campos de escolha reconhecidos numa frase livre, mais a duração ("8 s", "10 segundos").
pub fn reconhecer(texto: &str) -> Vec<(String, String)> {
    let t = format!(" {} ", normalizar(texto));
    let mut achados = Vec::new();
    for c in &CAMPOS {
        let mut melhor: Option<(&str, usize)> = None;
        for (rotulo, _, chaves) in c.opcoes {
            for k in *chaves {
                if aparece(&t, k) && melhor.map_or(true, |(_, n)| k.len() > n) {
                    melhor = Some((rotulo, k.len()));
                }
            }
        }
        if let Some((r, _)) = melhor {
            achados.push((c.id.to_string(), r.to_string()));
        }
    }
    if let Some(m) = Regex::de(r"(\d{1,3})\s*(s\b|seg|segundo)").buscar(&t) {
        let n: u64 = m.grupo(1).unwrap_or("0").parse().unwrap_or(0);
        achados.push(("duracao_s".into(), n.to_string()));
    }
    achados
}

/// Resposta a uma pergunta de escolha: número da opção, rótulo ou palavra-chave.
pub fn escolher(id: &str, resposta: &str) -> Option<String> {
    let ops = opcoes(id);
    let r = resposta.trim();
    if !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(i) = r.parse::<usize>() {
            if i >= 1 && i <= ops.len() {
                return Some(ops[i - 1].0.to_string());
            }
        }
    }
    let n = normalizar(r);
    ops.iter().find(|(rot, _, chaves)| n == normalizar(rot) || chaves.iter().any(|k| n.contains(k))).map(|(r, _, _)| r.to_string())
}

// ---------------- modelos ----------------

const NEGATIVO_WAN: &str = "oversaturated colors, overexposed, static frame, blurry details, subtitles, text, watermark, \
worst quality, low quality, JPEG artifacts, ugly, deformed, extra fingers, poorly drawn hands, \
poorly drawn face, fused fingers, cluttered background, walking backwards";
const NEGATIVO_LTX: &str = "worst quality, inconsistent motion, blurry, jittery, distorted, watermark, text";

pub struct Modelo {
    pub id: &'static str,
    pub familia: &'static str,
    pub nome: &'static str,
    pub fps: u32,
    pub paisagem: &'static str,
    pub retrato: &'static str,
    pub passo: u32,
    pub negativo: &'static str,
}

/// Valores da documentação oficial de cada modelo (conferir de novo numa máquina CUDA).
pub const MODELOS: [Modelo; 3] = [
    Modelo { id: "wan2.2-ti2v-5b", familia: "wan", nome: "Wan2.2 TI2V-5B (texto/imagem → vídeo)", fps: 24, paisagem: "1280*704",
             retrato: "704*1280", passo: 4, negativo: NEGATIVO_WAN },
    Modelo { id: "wan2.1-vace-1.3b", familia: "wan", nome: "Wan2.1 VACE 1.3B (edição/geração 480p)", fps: 16, paisagem: "832*480",
             retrato: "480*832", passo: 4, negativo: NEGATIVO_WAN },
    Modelo { id: "ltx-2.3", familia: "ltx", nome: "LTX-2.3 (texto → vídeo com áudio)", fps: 24, paisagem: "1280*704",
             retrato: "704*1280", passo: 8, negativo: NEGATIVO_LTX },
];
pub const PADRAO: &str = "wan2.2-ti2v-5b";

pub fn modelo(id: &str) -> Option<&'static Modelo> {
    MODELOS.iter().find(|m| m.id == id)
}

/// `round()` do Python (empate vai para o par).
fn round_par(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && r % 2.0 != 0.0 { r - x.signum() } else { r }
}

fn quadros(duracao: f64, fps: u32, passo: u32) -> u64 {
    let n = round_par(duracao * fps as f64 / passo as f64).max(1.0) as u64;
    passo as u64 * n + 1
}

pub type Ficha = Vec<(String, String)>;

fn pega<'a>(f: &'a Ficha, k: &str) -> &'a str {
    f.iter().find(|(c, _)| c == k).map_or("", |(_, v)| v.as_str())
}

fn tags(f: &Ficha, campos: &[&str]) -> Vec<&'static str> {
    campos.iter().filter_map(|c| Some(pega(f, c)).filter(|v| !v.is_empty()).and_then(|v| ingles(c, v))).collect()
}

/// Ficha → {modelo, prompt, prompt_negativo, parametros}. Determinístico.
pub fn montar(f: &Ficha, id: &str) -> Result<Valor, String> {
    let m = modelo(id).ok_or_else(|| format!("modelo desconhecido: {} (use {})", id,
                                             MODELOS.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")))?;
    let limpa = |k: &str| pega(f, k).trim().trim_end_matches('.').to_string();
    let (assunto, acao, cenario) = (limpa("assunto"), limpa("acao"), limpa("cenario"));
    let estilo = tags(f, &["estilo"]);
    let luz = tags(f, &["periodo", "luz", "tom"]);
    let camera = tags(f, &["plano", "angulo", "movimento"]);
    let quem = format!("{} {}", assunto, acao).trim().to_string();
    let fundo = if cenario.is_empty() { String::new() } else { format!("Background: {}", cenario) };
    let frases: Vec<String> = [quem, fundo].into_iter().filter(|x| !x.is_empty()).collect();
    let prompt = if m.familia == "wan" {
        // Wan: estilo primeiro, depois a estética em etiquetas, depois o conteúdo.
        let cabeca = [estilo, camera, luz].concat().join(", ");
        let corpo = frases.join(". ");
        if cabeca.is_empty() { format!("{}.", corpo) } else { format!("{}. {}.", cabeca, corpo) }
    } else {
        // LTX: parágrafo único e cronológico: ação → aparência → cenário → câmera → luz.
        let mut fr = frases;
        if !camera.is_empty() {
            fr.push(format!("Camera: {}", camera.join(", ")));
        }
        if !luz.is_empty() {
            fr.push(format!("Lighting and color: {}", luz.join(", ")));
        }
        if !estilo.is_empty() {
            fr.push(format!("Style: {}", estilo.join(", ")));
        }
        format!("{}.", fr.join(". "))
    };
    let evitar = pega(f, "evitar");
    let negativo = if evitar.is_empty() { m.negativo.to_string() } else { format!("{}, {}", evitar.trim(), m.negativo) };
    let orient = ingles("orientacao", pega(f, "orientacao")).unwrap_or("landscape");
    let dur = Some(pega(f, "duracao_s")).filter(|d| !d.is_empty()).and_then(|d| d.trim().parse::<f64>().ok()).unwrap_or(5.0);
    let dur = dur.clamp(1.0, 20.0);
    let o = |p: Vec<(&str, Valor)>| Valor::Obj(p.into_iter().map(|(k, v)| (k.to_string(), v)).collect());
    Ok(o(vec![
        ("modelo", Valor::Texto(id.into())), ("prompt", Valor::Texto(prompt.trim().into())), ("prompt_negativo", Valor::Texto(negativo)),
        ("parametros", o(vec![("tamanho", Valor::Texto(if orient == "portrait" { m.retrato } else { m.paisagem }.into())),
                              ("fps", Valor::Num(m.fps as f64)), ("quadros", Valor::Num(quadros(dur, m.fps, m.passo) as f64)),
                              ("duracao_s", Valor::Num(dur))])),
    ]))
}

/// Ficha a partir de um objeto JSON (valores em texto; números viram texto).
pub fn ficha_de(v: &Valor) -> Ficha {
    match v {
        Valor::Obj(p) => p.iter().filter_map(|(k, v)| match v {
            Valor::Texto(t) => Some((k.clone(), t.clone())),
            Valor::Num(x) => Some((k.clone(), agentes::num(*x))),
            _ => None,
        }).collect(),
        _ => vec![],
    }
}

pub fn ficha_json(f: &Ficha) -> Valor {
    Valor::Obj(f.iter().map(|(k, v)| (k.clone(), Valor::Texto(v.clone()))).collect())
}

/// Heurística simples: "um cachorro correndo na praia" → assunto/ação/cenário.
pub fn separar(frase: &str) -> Ficha {
    let f = format!(" {} ", frase.trim().trim_end_matches('.'));
    let cs: Vec<char> = f.chars().collect();
    let local = Regex::de(r"\s(na|no|nas|nos|numa|num|em|dentro d[aeo]s?|sobre|perto d[aeo]s?|ao lado d[aeo]s?)\s").buscar(&f);
    let mut out = Vec::new();
    let antes: String = match &local {
        Some(m) => {
            out.push(("cenario".to_string(), cs[m.inicio..].iter().collect::<String>().trim().to_string()));
            cs[..m.inicio].iter().collect()
        }
        None => f.clone(),
    };
    let ac: Vec<char> = antes.chars().collect();
    match Regex::de(r"\b\w+(ando|endo|indo|ondo)\b").buscar(&antes) {
        Some(g) => {
            out.insert(0, ("acao".into(), ac[g.inicio..].iter().collect::<String>().trim().to_string()));
            out.insert(0, ("assunto".into(), ac[..g.inicio].iter().collect::<String>().trim().to_string()));
        }
        None => out.insert(0, ("assunto".into(), antes.trim().to_string())),
    }
    out.into_iter().filter(|(_, v)| !v.is_empty()).collect()
}

// ---------------- conversa ----------------

pub struct Conversa {
    pub modelo: String,
    pub modo: String,
    pub cliente: Option<ClienteLlm>,
    pub ficha: Ficha,
    pub pulados: Vec<String>,
    pub dialogo: Vec<(String, String)>,
    pub pendente: Option<String>,
    pub registros: Vec<Valor>,
    pub usou_llm: bool,
    /// Último refino (a UI usa enquanto a ficha não mudar).
    pub refinado: Option<Valor>,
}

fn o(p: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(p.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

impl Conversa {
    pub fn nova(id: &str, cliente: Option<ClienteLlm>, modo: &str) -> Result<Conversa, String> {
        if modelo(id).is_none() {
            return Err(format!("modelo desconhecido: {}", id));
        }
        Ok(Conversa { modelo: id.into(), modo: modo.into(), cliente, ficha: vec![], pulados: vec![], dialogo: vec![],
                      pendente: None, registros: vec![], usou_llm: false, refinado: None })
    }

    pub fn llm_ativo(&self) -> bool {
        self.modo != "regras" && self.cliente.as_ref().map_or(false, ClienteLlm::configurado)
    }

    pub fn tem(&self, c: &str) -> bool {
        self.ficha.iter().any(|(k, _)| k == c)
    }

    fn valor(&self, c: &str) -> &str {
        pega(&self.ficha, c)
    }

    fn por(&mut self, c: &str, v: String) {
        match self.ficha.iter_mut().find(|(k, _)| k == c) {
            Some((_, x)) => *x = v,
            None => self.ficha.push((c.into(), v)),
        }
    }

    fn por_se_vazio(&mut self, c: &str, v: String) {
        if !self.tem(c) {
            self.ficha.push((c.into(), v));
        }
    }

    pub fn faltando(&self) -> Vec<&'static str> {
        CAMPOS.iter().map(|c| c.id).filter(|c| !self.tem(c) && !self.pulados.iter().any(|p| p == c)).collect()
    }

    pub fn obrigatorios_ok(&self) -> bool {
        CAMPOS.iter().filter(|c| c.obrigatorio).all(|c| !self.valor(c.id).is_empty())
    }

    fn pular(&mut self, c: &str) {
        if !self.pulados.iter().any(|p| p == c) {
            self.pulados.push(c.into());
        }
    }

    fn diz(&mut self, texto: String) -> String {
        self.dialogo.push(("assistente".into(), texto.clone()));
        texto
    }

    pub fn abrir(&mut self) -> String {
        let nome = modelo(&self.modelo).map_or("", |m| m.nome);
        self.diz(format!("Olá! Vou montar o prompt para {}. Descreva o vídeo com suas palavras (ex.: um cachorro correndo na \
                          praia). Comandos: /pronto, /modelo, /ficha, /novo.", nome))
    }

    pub fn pergunta(&self, c: &str) -> String {
        let cp = campo(c).unwrap();
        if cp.opcoes.is_empty() {
            return cp.pergunta.into();
        }
        let lista: Vec<String> = cp.opcoes.iter().enumerate().map(|(i, (r, _, _))| format!("{}) {}", i + 1, r)).collect();
        format!("{}  {}  (número, palavra ou 'pular')", cp.pergunta, lista.join("  "))
    }

    /// Err só no modo "qwen" (LLM obrigatório) quando o LLM falha.
    pub fn responder(&mut self, texto: &str) -> Result<String, String> {
        let texto = texto.trim();
        self.dialogo.push(("usuario".into(), texto.into()));
        if texto.starts_with('/') {
            return Ok(self.comando(texto));
        }
        if self.llm_ativo() {
            match self.turno_llm(texto) {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if self.modo == "qwen" {
                        return Err(e);
                    }
                    self.registros.push(o(vec![("papel", Valor::Texto("conversa".into())), ("erro", Valor::Texto(e)),
                                               ("fallback", Valor::Texto("regras".into()))]));
                }
            }
        }
        Ok(self.turno_regras(texto))
    }

    fn turno_regras(&mut self, texto: &str) -> String {
        let n = normalizar(texto);
        let pular = PULAR.contains(&n.as_str());
        let mut pendente = self.pendente.clone();
        if pendente.as_deref() == Some("assunto") && !pular && self.valor("assunto").is_empty() {
            pendente = None; // resposta a "quem aparece?" é uma descrição livre: separa quem/ação/lugar
        }
        if let Some(c) = pendente {
            if pular {
                self.pular(&c);
            } else if !opcoes(&c).is_empty() {
                match escolher(&c, texto) {
                    Some(e) => self.por(&c, e),
                    None => {
                        // a resposta pode falar de outro campo ("drone" quando perguntei o plano)
                        let novos: Vec<(String, String)> = reconhecer(texto).into_iter().filter(|(k, _)| !self.tem(k)).collect();
                        if novos.is_empty() {
                            let p = format!("Não entendi. {}", self.pergunta(&c));
                            return self.diz(p);
                        }
                        let nomes: Vec<String> = novos.iter().map(|(k, v)| format!("{} = {}", k, v)).collect();
                        for (k, v) in novos {
                            self.por(&k, v);
                        }
                        let p = format!("Anotei {}. {}", nomes.join(", "), self.pergunta(&c));
                        return self.diz(p);
                    }
                }
            } else if c == "duracao_s" {
                match Regex::de(r"\d+").buscar(texto) {
                    Some(m) => self.por(&c, m.texto.clone()),
                    None => {
                        let p = format!("Use um número de segundos. {}", self.pergunta(&c));
                        return self.diz(p);
                    }
                }
            } else {
                self.por(&c, texto.into());
            }
        } else if self.valor("assunto").is_empty() {
            for (k, v) in separar(texto) {
                self.por_se_vazio(&k, v);
            }
        }
        // palavras reconhecidas em qualquer fala preenchem campos ainda vazios
        for (k, v) in reconhecer(texto) {
            self.por_se_vazio(&k, v);
        }
        self.proxima()
    }

    fn turno_llm(&mut self, texto: &str) -> Result<String, String> {
        let opcs = Valor::Obj(CAMPOS.iter().filter(|c| !c.opcoes.is_empty())
            .map(|c| (c.id.to_string(), Valor::textos(c.opcoes.iter().map(|(r, _, _)| *r)))).collect());
        let mut pulados = self.pulados.clone();
        pulados.sort();
        let ultimas: Vec<Valor> = self.dialogo.iter().skip(self.dialogo.len().saturating_sub(8))
            .map(|(p, t)| o(vec![("papel", Valor::Texto(p.clone())), ("texto", Valor::Texto(t.clone()))])).collect();
        let usuario = o(vec![("ficha_atual", ficha_json(&self.ficha)), ("campos_pulados", Valor::textos(pulados)), ("opcoes", opcs),
                             ("ultimas_falas", Valor::Lista(ultimas))]).escrever();
        let schema = esquema::carregar("conversa")?;
        let (r, mut reg) = self.cliente.as_ref().ok_or("sem LLM")?.json_por_schema(CONVERSA_SISTEMA, &usuario, &schema);
        let obj = r?;
        reg.set("papel", Valor::Texto("conversa".into()));
        if let Err(e) = esquema::validar(&obj, &schema) {
            let msg = format!("resposta rejeitada pelo schema: {}", e);
            reg.set("erro", Valor::Texto(msg.clone()));
            self.registros.push(reg);
            return Err(msg);
        }
        self.registros.push(reg);
        for (c, v) in ficha_de(obj.get("ficha").unwrap_or(&Valor::obj())) {
            let v = v.trim().to_string();
            if v.is_empty() {
                continue;
            }
            let v = if opcoes(&c).is_empty() {
                v
            } else {
                match escolher(&c, &v) {
                    Some(r) => r, // só rótulos conhecidos entram
                    None => continue,
                }
            };
            self.por(&c, v);
        }
        self.usou_llm = true;
        if let Some(p) = self.pendente.clone() {
            if !self.tem(&p) && PULAR.contains(&normalizar(texto).as_str()) {
                self.pular(&p);
            }
        }
        let pergunta = obj.get("pergunta").and_then(Valor::texto).unwrap_or("").trim().to_string();
        let falta = self.faltando();
        if falta.is_empty() || (pergunta.is_empty() && self.obrigatorios_ok()) {
            return Ok(self.pronto());
        }
        self.pendente = Some(falta[0].into());
        let p = if pergunta.is_empty() { self.pergunta(falta[0]) } else { pergunta };
        Ok(self.diz(p))
    }

    fn proxima(&mut self) -> String {
        let falta = self.faltando();
        let Some(c) = falta.first() else { return self.pronto() };
        self.pendente = Some(c.to_string());
        let p = self.pergunta(c);
        self.diz(p)
    }

    fn pronto(&mut self) -> String {
        self.pendente = None;
        let prompt = montar(&self.ficha, &self.modelo).ok().and_then(|r| r.get("prompt").and_then(Valor::texto).map(String::from))
            .unwrap_or_default();
        self.diz(format!("Pronto! Prompt montado (veja ao lado). /salvar grava em Projetos, /enviar manda para o terminal T, \
                          /refinar reescreve com o LLM local.\n{}", prompt))
    }

    fn comando(&mut self, texto: &str) -> String {
        let resto = &texto[1..];
        let (cmd, arg) = resto.split_once(' ').unwrap_or((resto, ""));
        match cmd.to_lowercase().as_str() {
            "pronto" => {
                if !self.obrigatorios_ok() {
                    let falta = CAMPOS.iter().find(|c| c.obrigatorio && self.valor(c.id).is_empty()).unwrap().id;
                    self.pendente = Some(falta.into());
                    let p = format!("Ainda falta o essencial. {}", self.pergunta(falta));
                    return self.diz(p);
                }
                for c in self.faltando() {
                    self.pular(c);
                }
                self.pronto()
            }
            "modelo" => match modelo(arg.trim()) {
                Some(m) => {
                    self.modelo = m.id.into();
                    self.diz(format!("Modelo: {}.", m.nome))
                }
                None => self.diz(format!("Modelos: {}", MODELOS.iter().map(|m| m.id).collect::<Vec<_>>().join(", "))),
            },
            "ficha" => {
                let l: Vec<String> = CAMPOS.iter().map(|c| {
                    let v = if self.tem(c.id) { self.valor(c.id).to_string() }
                            else if self.pulados.iter().any(|p| p == c.id) { "(pulado)".into() } else { "-".into() };
                    format!("{}: {}", c.id, v)
                }).collect();
                self.diz(l.join("\n"))
            }
            "novo" => {
                let (m, md, cl) = (self.modelo.clone(), self.modo.clone(), self.cliente.take());
                *self = Conversa::nova(&m, cl, &md).unwrap();
                self.abrir()
            }
            _ => self.diz("Comandos: /pronto, /modelo <id>, /ficha, /novo (e na interface: /salvar, /enviar, /refinar).".into()),
        }
    }

    /// Documento final (formato minivideo-prompt/1), validado pelo schema.
    pub fn resultado(&mut self, refinar: bool) -> Result<Valor, String> {
        let mut r = montar(&self.ficha, &self.modelo)?;
        let mut origem = if self.usou_llm { "llm" } else { "regras" };
        if refinar {
            if !self.llm_ativo() {
                return Err("refino exige o LLM local (Qwen via llama-server)".into());
            }
            let schema = esquema::carregar("refino")?;
            let rascunho = r.get("prompt").and_then(Valor::texto).unwrap_or("").to_string();
            let (res, mut reg) = self.cliente.as_ref().unwrap().json_por_schema(REFINO_SISTEMA, &rascunho, &schema);
            let obj = res?;
            reg.set("papel", Valor::Texto("refino".into()));
            self.registros.push(reg);
            esquema::validar(&obj, &schema).map_err(|e| e.to_string())?;
            r.set("prompt", Valor::Texto(obj.get("prompt").and_then(Valor::texto).unwrap_or("").trim().into()));
            origem = "llm";
        }
        let mut doc = o(vec![("formato", Valor::Texto(FORMATO.into())),
                             ("criado_em", Valor::Texto(comum::carimbo_local(&comum::hora_local(), true)))]);
        if let Valor::Obj(p) = r {
            for (k, v) in p {
                doc.set(&k, v);
            }
        }
        doc.set("ficha", ficha_json(&self.ficha));
        doc.set("dialogo", Valor::Lista(self.dialogo.iter()
            .map(|(p, t)| o(vec![("papel", Valor::Texto(p.clone())), ("texto", Valor::Texto(t.clone()))])).collect()));
        doc.set("origem", Valor::Texto(origem.into()));
        if !self.registros.is_empty() {
            doc.set("llm", Valor::Lista(self.registros.clone()));
        }
        esquema::conferir("prompt", &doc).map_err(|e| e.to_string())?;
        Ok(doc)
    }

    // ----- estado em arquivo (a janela chama um processo por fala) -----
    pub fn estado(&self) -> Valor {
        let dialogo = Valor::Lista(self.dialogo.iter()
            .map(|(p, t)| o(vec![("papel", Valor::Texto(p.clone())), ("texto", Valor::Texto(t.clone()))])).collect());
        o(vec![("modelo", Valor::Texto(self.modelo.clone())), ("modo", Valor::Texto(self.modo.clone())), ("ficha", ficha_json(&self.ficha)),
               ("pulados", Valor::textos(self.pulados.clone())), ("dialogo", dialogo),
               ("pendente", self.pendente.clone().map_or(Valor::Nulo, Valor::Texto)), ("llm", Valor::Lista(self.registros.clone())),
               ("usou_llm", Valor::Bool(self.usou_llm)), ("refinado", self.refinado.clone().unwrap_or(Valor::Nulo))])
    }

    pub fn de_estado(v: &Valor, cliente: Option<ClienteLlm>) -> Result<Conversa, String> {
        let txt = |k: &str| v.get(k).and_then(Valor::texto).unwrap_or("").to_string();
        let mut c = Conversa::nova(&txt("modelo"), cliente, &txt("modo"))?;
        c.ficha = ficha_de(v.get("ficha").unwrap_or(&Valor::obj()));
        c.pulados = match v.get("pulados") {
            Some(Valor::Lista(l)) => l.iter().filter_map(Valor::texto).map(String::from).collect(),
            _ => vec![],
        };
        c.dialogo = match v.get("dialogo") {
            Some(Valor::Lista(l)) => l.iter().map(|x| (x.get("papel").and_then(Valor::texto).unwrap_or("").into(),
                                                       x.get("texto").and_then(Valor::texto).unwrap_or("").into())).collect(),
            _ => vec![],
        };
        c.pendente = v.get("pendente").and_then(Valor::texto).map(String::from);
        c.registros = match v.get("llm") {
            Some(Valor::Lista(l)) => l.clone(),
            _ => vec![],
        };
        c.usou_llm = v.get("usou_llm") == Some(&Valor::Bool(true));
        c.refinado = v.get("refinado").filter(|x| **x != Valor::Nulo).cloned();
        Ok(c)
    }

    /// O que a janela desenha: título, conversa, ficha e prompt (a janela só quebra as linhas).
    pub fn tela(&self, aviso: &str) -> Valor {
        let motor = if self.llm_ativo() { "Qwen local" } else { "perguntas guiadas" };
        let titulo = format!("Assistente de prompts — {} — motor: {}", modelo(&self.modelo).map_or("", |m| m.nome), motor);
        let ficha: Vec<String> = CAMPOS.iter().map(|c| {
            let v = Some(self.valor(c.id)).filter(|v| !v.is_empty()).map(String::from)
                .unwrap_or_else(|| if self.pulados.iter().any(|p| p == c.id) { "(pulado)".into() } else { "-".into() });
            format!("{:<10} {}", c.id, v)
        }).collect();
        let (prompt, params) = match montar(&self.ficha, &self.modelo).ok().filter(|_| !self.valor("assunto").is_empty()) {
            Some(r) => {
                let p = r.get("parametros").cloned().unwrap_or_else(Valor::obj);
                let n = |k: &str| p.get(k).and_then(Valor::num).map_or(String::new(), agentes::num);
                (r.get("prompt").cloned().unwrap_or(Valor::Nulo),
                 Valor::Texto(format!("{} · {} fps · {} quadros", p.get("tamanho").and_then(Valor::texto).unwrap_or(""), n("fps"), n("quadros"))))
            }
            None => (Valor::Nulo, Valor::Nulo),
        };
        let dialogo = Valor::Lista(self.dialogo.iter()
            .map(|(p, t)| o(vec![("papel", Valor::Texto(p.clone())), ("texto", Valor::Texto(t.clone()))])).collect());
        o(vec![("titulo", Valor::Texto(titulo)), ("dialogo", dialogo), ("ficha", Valor::textos(ficha)), ("prompt", prompt),
               ("parametros", params), ("aviso", Valor::Texto(aviso.into()))])
    }
}

/// JSON bonito com `duracao_s` como float (é float na versão Python: `5.0`).
pub fn bonito(v: &Valor) -> String {
    let t = v.escrever_bonito();
    let mut out = String::with_capacity(t.len() + 8);
    for l in t.split_inclusive('\n') {
        let corpo = l.trim_end_matches('\n').trim_end_matches(',');
        let num = corpo.trim_start().strip_prefix("\"duracao_s\": ");
        if num.map_or(false, |n| !n.is_empty() && n.trim_start_matches('-').chars().all(|c| c.is_ascii_digit())) {
            out.push_str(corpo);
            out.push_str(".0");
            out.push_str(&l[corpo.len()..]);
        } else {
            out.push_str(l);
        }
    }
    out
}

/// Grava em <projeto>/prompts/<data>-<modelo>.json e devolve o caminho.
pub fn salvar(doc: &Valor, pasta_projeto: &str) -> Result<String, String> {
    let destino = format!("{}/prompts", pasta_projeto.trim_end_matches('/'));
    fs::create_dir_all(&destino).map_err(|e| format!("{}: {}", destino, e))?;
    let nome = format!("{}-{}.json", comum::carimbo_local(&comum::hora_local(), false),
                       doc.get("modelo").and_then(Valor::texto).unwrap_or(""));
    let caminho = format!("{}/{}", destino, nome);
    fs::write(&caminho, bonito(doc)).map_err(|e| format!("{}: {}", caminho, e))?;
    Ok(caminho)
}

// ---------------- servidor local (llama-server) ----------------

pub const PORTA: u16 = 8089;

/// Menor GGUF em Modelos/llm (o 1.7B antes do 8B, por exemplo).
pub fn achar_gguf(pasta_modelos: &str) -> Option<String> {
    agentes::glob(&format!("{}/llm", pasta_modelos), "*.gguf").into_iter()
        .min_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX))
}

// ---------------- CLI ----------------

const USO: &str = "uso: minivideo-prompts [-h] {conversar,gerar,modelos,turno,resultado} ...";

fn erro(msg: &str) -> i32 {
    eprintln!("{}\nminivideo-prompts: erro: {}", USO, msg);
    2
}

fn cliente(limite: Option<f64>) -> Result<ClienteLlm, String> {
    let mut c = ClienteLlm::do_ambiente()?;
    if let Some(l) = limite.filter(|_| std::env::var(crate::especialistas::ENV_TIMEOUT).map_or(true, |x| x.is_empty())) {
        c.limite_s = l;
    }
    Ok(c)
}

fn ler_estado(arq: &str, modelo: &str, modo: &str) -> Result<Conversa, String> {
    let cl = cliente(Some(120.0)).ok();
    match fs::read_to_string(arq) {
        Ok(t) => Conversa::de_estado(&json::ler(&t)?, cl),
        Err(_) => {
            let mut c = Conversa::nova(modelo, cl, modo)?;
            c.abrir();
            Ok(c)
        }
    }
}

fn gravar_estado(arq: &str, c: &Conversa) -> Result<(), String> {
    let tmp = format!("{}.{}.tmp", arq, std::process::id());
    fs::write(&tmp, c.estado().escrever()).map_err(|e| format!("{}: {}", tmp, e))?;
    fs::rename(&tmp, arq).map_err(|e| format!("{}: {}", arq, e))
}

pub fn main(args: Vec<String>) -> i32 {
    let mut pos: Vec<String> = Vec::new();
    let (mut modelo_id, mut modo) = (PADRAO.to_string(), "auto".to_string());
    let (mut salvar_em, mut estado, mut refinar) = (None::<String>, None::<String>, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let mut valor = |nome: &str| -> Result<String, i32> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| erro(&format!("argument {}: expected one argument", nome)))
        };
        match a.as_str() {
            "-h" | "--help" => {
                println!("{}\n\nAssistente de prompts para vídeo.\n\ncomandos:\n  \
                          conversar [--modelo ID] [--modo auto|regras|qwen] [--salvar PASTA_PROJETO]  diálogo no terminal\n  \
                          gerar FICHA.json [--modelo ID]   gera o prompt a partir de uma ficha JSON\n  \
                          modelos                          modelos e formatos suportados", USO);
                return 0;
            }
            "--modelo" => match valor("--modelo") {
                Ok(v) if modelo(&v).is_some() => modelo_id = v,
                Ok(v) => return erro(&format!("argument --modelo: invalid choice: '{}'", v)),
                Err(rc) => return rc,
            },
            "--modo" => match valor("--modo") {
                Ok(v) if ["auto", "regras", "qwen"].contains(&v.as_str()) => modo = v,
                Ok(v) => return erro(&format!("argument --modo: invalid choice: '{}'", v)),
                Err(rc) => return rc,
            },
            "--salvar" => match valor("--salvar") {
                Ok(v) => salvar_em = Some(v),
                Err(rc) => return rc,
            },
            "--estado" => match valor("--estado") {
                Ok(v) => estado = Some(v),
                Err(rc) => return rc,
            },
            "--refinar" => refinar = true,
            "--" => {
                pos.extend(args[i + 1..].iter().cloned());
                break;
            }
            x if x.starts_with("--") => return erro(&format!("unrecognized arguments: {}", x)),
            _ => pos.push(a),
        }
        i += 1;
    }
    let Some(cmd) = pos.first().cloned() else { return erro("the following arguments are required: cmd") };
    match cmd.as_str() {
        "modelos" => {
            for m in &MODELOS {
                println!("{:<18} {} · {} fps · {}", m.id, m.nome, m.fps, m.paisagem);
            }
            0
        }
        "gerar" => {
            let Some(arq) = pos.get(1) else { return erro("the following arguments are required: ficha") };
            let ficha = match fs::read_to_string(arq).map_err(|e| format!("{}: {}", arq, e)).and_then(|t| json::ler(&t)) {
                Ok(v) => ficha_de(&v),
                Err(e) => {
                    eprintln!("minivideo-prompts: {}", e);
                    return 1;
                }
            };
            match montar(&ficha, &modelo_id) {
                Ok(r) => {
                    println!("{}", bonito(&r));
                    0
                }
                Err(e) => {
                    eprintln!("minivideo-prompts: {}", e);
                    1
                }
            }
        }
        "conversar" => {
            let cl = match ClienteLlm::do_ambiente() {
                Ok(c) => Some(c),
                Err(e) => {
                    eprintln!("aviso: {}; usando só regras", e);
                    None
                }
            };
            let mut conv = match Conversa::nova(&modelo_id, cl, &modo) {
                Ok(c) => c,
                Err(e) => return erro(&e),
            };
            println!("assistente: {}", conv.abrir());
            let mut linha = String::new();
            while { linha.clear(); std::io::stdin().read_line(&mut linha).map_or(false, |n| n > 0) } {
                let l = linha.trim_end_matches('\n');
                match conv.responder(l) {
                    Ok(r) => println!("assistente: {}", r),
                    Err(e) => {
                        eprintln!("minivideo-prompts: LLM indisponível: {}", e);
                        return 1;
                    }
                }
                if conv.pendente.is_none() && conv.obrigatorios_ok() && !l.starts_with('/') {
                    break;
                }
            }
            let doc = match conv.resultado(false) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("minivideo-prompts: {}", e);
                    return 1;
                }
            };
            let resumo = Valor::Obj(["modelo", "prompt", "prompt_negativo", "parametros"].iter()
                .map(|k| (k.to_string(), doc.get(k).cloned().unwrap_or(Valor::Nulo))).collect());
            println!("{}", bonito(&resumo));
            if let Some(p) = salvar_em {
                match salvar(&doc, &p) {
                    Ok(c) => println!("salvo: {}", c),
                    Err(e) => {
                        eprintln!("minivideo-prompts: {}", e);
                        return 1;
                    }
                }
            }
            0
        }
        // Usados pela janela (tecla C): uma fala por processo, estado num arquivo JSON.
        "turno" | "resultado" => {
            let Some(arq) = estado else { return erro("the following arguments are required: --estado") };
            let mut conv = match ler_estado(&arq, &modelo_id, &modo) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("minivideo-prompts: {}", e);
                    return 1;
                }
            };
            let mut aviso = String::new();
            let mut saida = Valor::obj();
            if cmd == "turno" {
                // turno [TEXTO] · turno -- /llm "mensagem da janela" (anota sem responder)
                match (pos.get(1), pos.get(2)) {
                    (Some(u), Some(a)) => {
                        conv.dialogo.push(("usuario".into(), u.clone()));
                        conv.dialogo.push(("assistente".into(), a.clone()));
                    }
                    (Some(t), None) => {
                        if let Err(e) = conv.responder(t) {
                            aviso = format!("LLM indisponível: {}", e);
                        }
                    }
                    _ => {}
                }
            } else if conv.valor("assunto").is_empty() {
                aviso = "Descreva o vídeo primeiro.".into();
            } else {
                let usar_refinado = !refinar && conv.refinado.as_ref().map_or(false, |r| r.get("ficha") == Some(&ficha_json(&conv.ficha)));
                let doc = if usar_refinado { Ok(conv.refinado.clone().unwrap()) } else { conv.resultado(refinar) };
                match doc {
                    Err(e) => aviso = format!("Não foi possível: {}", e),
                    Ok(d) => {
                        if refinar {
                            let p = d.get("prompt").and_then(Valor::texto).unwrap_or("").to_string();
                            conv.dialogo.push(("assistente".into(), format!("Refinado (inglês):\n{}", p)));
                            conv.refinado = Some(d.clone());
                        }
                        if let Some(p) = &salvar_em {
                            match salvar(&d, p) {
                                Ok(c) => saida.set("salvo", Valor::Texto(c)),
                                Err(e) => aviso = format!("Não foi possível: {}", e),
                            }
                        }
                        saida.set("doc", d);
                    }
                }
            }
            if let Err(e) = gravar_estado(&arq, &conv) {
                eprintln!("minivideo-prompts: {}", e);
                return 1;
            }
            let mut tela = conv.tela(&aviso);
            if let Valor::Obj(p) = saida {
                for (k, v) in p {
                    tela.set(&k, v);
                }
            }
            println!("{}", tela.escrever());
            0
        }
        outro => erro(&format!("argument cmd: invalid choice: '{}' (choose from 'conversar', 'gerar', 'modelos')", outro)),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn f(p: &[(&str, &str)]) -> Ficha {
        p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn separa_reconhece_e_monta() {
        assert_eq!(separar("um cachorro correndo na praia."), f(&[("assunto", "um cachorro"), ("acao", "correndo"), ("cenario", "na praia")]));
        assert_eq!(separar("uma casa antiga"), f(&[("assunto", "uma casa antiga")]));
        let r = reconhecer("vídeo vertical de drone ao pôr do sol, 8 segundos, luz suave");
        assert!(r.contains(&("angulo".into(), "aéreo (drone)".into())));
        assert!(r.contains(&("periodo".into(), "pôr do sol".into())));
        assert!(r.contains(&("orientacao".into(), "vertical 9:16".into())));
        assert!(r.contains(&("duracao_s".into(), "8".into())));
        assert!(!reconhecer("falando").iter().any(|(k, _)| k == "angulo")); // "ando" não é palavra-chave
        assert_eq!(escolher("tom", "2").as_deref(), Some("frio"));
        assert_eq!(escolher("tom", "bem dourado").as_deref(), Some("quente"));
        let m = montar(&f(&[("assunto", "um barco"), ("acao", "navegando"), ("cenario", "no mar"), ("estilo", "realista (cinema)"),
                            ("duracao_s", "8")]), "ltx-2.3").unwrap();
        assert_eq!(m.get("prompt").and_then(Valor::texto), Some("um barco navegando. Background: no mar. Style: photorealistic, cinematic film look."));
        assert_eq!(m.get("parametros").unwrap().get("quadros").and_then(Valor::num), Some(193.0));
        assert_eq!(quadros(2.5, 24, 8), 65); // round(7.5) = 8 (para o par)
        assert_eq!(quadros(0.1, 24, 4), 5);
    }

    #[test]
    fn conversa_por_regras_ate_o_fim() {
        let mut c = Conversa::nova(PADRAO, None, "regras").unwrap();
        c.abrir();
        assert!(c.responder("um gato dormindo no sofá").unwrap().starts_with("Qual estilo?"));
        assert!(c.responder("xyz").unwrap().starts_with("Não entendi."));
        c.responder("1").unwrap();
        assert!(c.responder("/pronto").unwrap().starts_with("Pronto!"));
        let d = c.resultado(false).unwrap();
        assert!(d.get("prompt").and_then(Valor::texto).unwrap().contains("um gato dormindo"));
        let estado = c.estado();
        let c2 = Conversa::de_estado(&estado, None).unwrap();
        assert_eq!(c2.ficha, c.ficha);
        assert_eq!(c2.dialogo, c.dialogo);
    }
}
