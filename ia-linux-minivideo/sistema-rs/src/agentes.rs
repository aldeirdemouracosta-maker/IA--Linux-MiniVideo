//! Agentes de vídeo: registro, roteamento para dispositivos, planejador por regras
//! (pedido em português → etapas) e limpeza de Jobs/.
//!
//! Estar no registro não significa estar disponível: `rotear` confere ferramenta,
//! pesos, driver e VRAM, e diz o motivo quando algo falta.

use crate::comum::{self, MODELOS_DO_SISTEMA};
use crate::dispositivos::Dispositivo;
use crate::json::Valor;
use crate::regex::Regex;
use std::fs;
use std::os::unix::fs::MetadataExt;

pub const PASTAS_DE_FERRAMENTAS: [&str; 1] = ["/usr/libexec/minivideo"];

#[derive(Debug, Clone, PartialEq)]
pub struct Agente {
    pub id: &'static str,
    pub nome: &'static str,
    pub papel: &'static str,
    pub ferramentas: &'static [&'static str],
    pub requer: &'static str,
    pub vram_min_mib: u32,
    pub pesos: Option<&'static str>,
    pub estado: &'static str,
    pub pode_cpu: bool,
}

const fn ag(id: &'static str, nome: &'static str, papel: &'static str, ferramentas: &'static [&'static str],
            requer: &'static str, vram_min_mib: u32, pesos: Option<&'static str>, estado: &'static str,
            pode_cpu: bool) -> Agente {
    Agente { id, nome, papel, ferramentas, requer, vram_min_mib, pesos, estado, pode_cpu }
}

pub const AGENTES: [Agente; 13] = [
    ag("coordenador", "Coordenador", "entende o pedido e propõe tarefas (Qwen3 local)", &["llama-server"], "vulkan", 1500,
       Some("llm/*.gguf"), "estavel", true),
    ag("cortador", "Cortador", "corta trechos por tempo", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("silencios", "Removedor de silêncios", "retira pausas longas", &["auto-editor"], "cpu", 0, None, "estavel", false),
    ag("audio", "Áudio", "reduz ruído e normaliza volume", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("cenas", "Cenas", "detecta mudanças de cena (relatório CSV)", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("transcritor", "Transcritor", "gera legendas SRT com whisper.cpp", &["whisper-cli", "whisper-cpp"], "vulkan", 500,
       Some("whisper/ggml-*.bin"), "estavel", true),
    ag("legendas", "Legendas", "embute a legenda no vídeo", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("interpolador", "Interpolador", "câmera lenta / mais quadros (RIFE)", &["rife-ncnn-vulkan"], "vulkan", 1000,
       Some("rife/rife-v4.6/flownet.param"), "estavel", false),
    ag("upscaler", "Upscaler IA", "aumenta resolução (Real-ESRGAN)", &["realesrgan-ncnn-vulkan"], "vulkan", 1000,
       Some("realesrgan/models/*.param"), "estavel", false),
    ag("escala", "Escala", "muda resolução sem IA (lanczos)", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("exportador", "Exportador", "codifica o vídeo final (H.264)", &["ffmpeg"], "cpu", 0, None, "estavel", false),
    ag("gerador", "Gerador de vídeo", "cria vídeo a partir de texto (Wan2.2 TI2V 5B, stable-diffusion.cpp)", &["sd-cli"],
       "vulkan", 6000, Some("video/difusao/*"), "experimental", false),
    ag("editor_generativo", "Editor generativo", "troca fundo, remove objetos (VACE/DFVEdit/EditCtrl)", &["mini-ia-videos"],
       "cuda", 12000, None, "futuro", false),
];

pub fn agente(id: &str) -> Option<&'static Agente> {
    AGENTES.iter().find(|a| a.id == id)
}

#[derive(Debug, Clone)]
pub struct Atribuicao {
    pub agente: &'static Agente,
    pub dispositivo: Option<Dispositivo>,
    pub ferramenta: Option<String>,
    pub disponivel: bool,
    pub motivos: Vec<String>,
}

/// Número como o Python o imprime (int fica sem ".0").
pub fn num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{}", x as i64) } else { comum::py_float(x) }
}

fn achar_ferramenta(nomes: &[&str], extras: &[String]) -> Option<String> {
    for n in nomes {
        if let Some(c) = comum::quem(n) {
            return Some(c);
        }
        for p in extras {
            let c = format!("{}/{}", p.trim_end_matches('/'), n);
            if fs::metadata(&c).map_or(false, |m| m.is_file() && m.mode() & 0o111 != 0) {
                return Some(c);
            }
        }
    }
    None
}

fn casa_glob(nome: &str, padrao: &str) -> bool {
    !(nome.starts_with('.') && !padrao.starts_with('.')) && crate::modelos::casa(nome, padrao)
}

/// `glob.glob(base/padrao)` com `*` e `?` (arquivos ocultos ficam de fora, como no Python).
pub fn glob(base: &str, padrao: &str) -> Vec<String> {
    let mut atuais = vec![base.trim_end_matches('/').to_string()];
    let partes: Vec<&str> = padrao.split('/').filter(|p| !p.is_empty()).collect();
    for (i, parte) in partes.iter().enumerate() {
        let ultimo = i + 1 == partes.len();
        let mut prox = Vec::new();
        for a in &atuais {
            if parte.contains(['*', '?']) {
                let Ok(it) = fs::read_dir(a) else { continue };
                let mut nomes: Vec<String> = it.flatten().map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| casa_glob(n, parte)).collect();
                nomes.sort();
                for n in nomes {
                    let c = format!("{}/{}", a, n);
                    if ultimo || fs::metadata(&c).map_or(false, |m| m.is_dir()) {
                        prox.push(c);
                    }
                }
            } else {
                let c = format!("{}/{}", a, parte);
                if fs::symlink_metadata(&c).is_ok() {
                    prox.push(c);
                }
            }
        }
        atuais = prox;
    }
    atuais
}

/// Pesos que o agente também exige além de `pesos` (o primeiro arquivo de cada um é usado).
/// Gerador: Wan2.2 = modelo de difusão + VAE + codificador de texto UMT5-XXL, cada um na sua pasta.
pub fn pesos_extras(id: &str) -> &'static [&'static str] {
    match id {
        "gerador" => &["video/vae/*", "video/texto/*"],
        _ => &[],
    }
}

pub fn achar_pesos(a: &Agente, pastas: &[String]) -> Vec<String> {
    let Some(p) = a.pesos else { return vec![] };
    let mut r: Vec<String> = pastas.iter().flat_map(|b| glob(b, p)).collect();
    r.sort();
    r
}

fn candidatos(a: &Agente, ds: &[Dispositivo]) -> Vec<Dispositivo> {
    let usaveis: Vec<&Dispositivo> = ds.iter().filter(|d| d.usavel).collect();
    match a.requer {
        "cpu" => usaveis.into_iter().filter(|d| d.tipo == "cpu").cloned().collect(),
        "cuda" => usaveis.into_iter().filter(|d| d.tipo == "cuda").cloned().collect(),
        _ => {
            // vulkan: dGPU AMD primeiro, depois APU, depois NVIDIA (que também tem Vulkan)
            let ordem = |t: &str| ["vulkan-dgpu", "vulkan-apu", "cuda", "vulkan-sw"].iter().position(|x| *x == t);
            let mut gpus: Vec<Dispositivo> = usaveis.iter().filter(|d| ordem(&d.tipo).is_some()).map(|d| (*d).clone()).collect();
            gpus.sort_by_key(|d| ordem(&d.tipo));
            if a.pode_cpu {
                gpus.extend(usaveis.iter().filter(|d| d.tipo == "cpu").map(|d| (*d).clone()));
            }
            gpus
        }
    }
}

pub fn rotear(a: &'static Agente, ds: &[Dispositivo], pastas: &[String], extras: &[String]) -> Atribuicao {
    let mut motivos = Vec::new();
    let ferramenta = achar_ferramenta(a.ferramentas, extras);
    if ferramenta.is_none() {
        motivos.push(format!("ferramenta ausente: {}", a.ferramentas.join(" ou ")));
    }
    let pesos = achar_pesos(a, pastas);
    if a.pesos.is_some() && pesos.is_empty() {
        motivos.push(format!("pesos ausentes em Modelos/{}", a.pesos.unwrap_or("")));
    }
    let mut faltam_extras = false;
    for p in pesos_extras(a.id) {
        if pastas.iter().all(|b| glob(b, p).is_empty()) {
            motivos.push(format!("pesos ausentes em Modelos/{}", p));
            faltam_extras = true;
        }
    }
    let mut escolhido = None;
    for d in candidatos(a, ds) {
        if d.tipo != "cpu" && a.vram_min_mib > 0 {
            if let Some(v) = d.vram_mib {
                // APU usa RAM compartilhada: VRAM dedicada pequena não é limite real.
                if d.tipo != "vulkan-apu" && v < a.vram_min_mib as f64 {
                    motivos.push(format!("{}: {} MiB < {} MiB exigidos", d.id, num(v), a.vram_min_mib));
                    continue;
                }
            }
        }
        escolhido = Some(d);
        break;
    }
    match &escolhido {
        None => {
            let precisa = match a.requer { "cuda" => "GPU NVIDIA com CUDA", "vulkan" => "GPU com Vulkan (RADV)", _ => "CPU" };
            let vram = if a.vram_min_mib > 0 && a.requer == "cuda" { format!(" com ≥{} MiB", a.vram_min_mib) } else { String::new() };
            motivos.push(format!("nenhum dispositivo compatível: requer {}{}", precisa, vram));
        }
        Some(d) if d.tipo == "cpu" && a.requer == "vulkan" => motivos.push("sem GPU Vulkan: rodará na CPU (lento)".into()),
        Some(d) if d.tipo == "vulkan-sw" => motivos.push("Vulkan por software: muito lento, só para teste".into()),
        _ => {}
    }
    let disponivel = ferramenta.is_some() && escolhido.is_some() && !(a.pesos.is_some() && pesos.is_empty()) && !faltam_extras;
    if a.estado == "futuro" && disponivel {
        motivos.push("recurso futuro: exige validação física em GPU CUDA".into());
    }
    if a.estado == "experimental" && disponivel {
        motivos.push("experimental: ainda não validado na RX 580; gera clipes curtos e demora".into());
    }
    Atribuicao { agente: a, dispositivo: escolhido, ferramenta, disponivel, motivos }
}

pub fn rotear_todos(ds: &[Dispositivo], pastas: &[String], extras: &[String]) -> Vec<Atribuicao> {
    AGENTES.iter().map(|a| rotear(a, ds, pastas, extras)).collect()
}

pub fn pastas_de_modelos(raiz: &str) -> Vec<String> {
    vec![format!("{}/Modelos", raiz.trim_end_matches('/')), MODELOS_DO_SISTEMA.to_string()]
}

/// Pastas bin/ das ferramentas atualizadas (tecla U) vão na frente do PATH.
pub fn ativar_path(raiz: &str) {
    let base = format!("{}/Ferramentas", raiz.trim_end_matches('/'));
    let Ok(it) = fs::read_dir(&base) else { return };
    let mut extras: Vec<String> = it.flatten().map(|e| format!("{}/{}/atual/bin", base, e.file_name().to_string_lossy()))
        .filter(|p| fs::metadata(p).map_or(false, |m| m.is_dir())).collect();
    extras.sort();
    let path = std::env::var("PATH").unwrap_or_default();
    let atuais: Vec<&str> = path.split(':').collect();
    extras.retain(|p| !atuais.contains(&p.as_str()));
    if !extras.is_empty() {
        extras.push(path);
        std::env::set_var("PATH", extras.join(":"));
    }
}

// ---------------- planejador ----------------

pub const ORDEM: [&str; 12] = ["gerador", "cortador", "editor_generativo", "silencios", "audio", "cenas",
                               "interpolador", "upscaler", "escala", "transcritor", "legendas", "exportador"];

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Int(i64),
    Real(f64),
    Bool(bool),
    Texto(String),
}

impl Param {
    /// Como o Python formata em f"{v}".
    pub fn py(&self) -> String {
        match self {
            Param::Int(i) => i.to_string(),
            Param::Real(x) => comum::py_float(*x),
            Param::Bool(b) => if *b { "True".into() } else { "False".into() },
            Param::Texto(t) => t.clone(),
        }
    }

    pub fn valor(&self) -> Valor {
        match self {
            Param::Int(i) => Valor::Num(*i as f64),
            Param::Real(x) => Valor::Num(*x),
            Param::Bool(b) => Valor::Bool(*b),
            Param::Texto(t) => Valor::Texto(t.clone()),
        }
    }

    pub fn real(&self) -> Option<f64> {
        match self {
            Param::Int(i) => Some(*i as f64),
            Param::Real(x) => Some(*x),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Etapa {
    pub agente: String,
    pub params: Vec<(String, Param)>,
}

impl Etapa {
    pub fn nova(agente: &str, params: Vec<(&str, Param)>) -> Etapa {
        Etapa { agente: agente.into(), params: params.into_iter().map(|(k, v)| (k.to_string(), v)).collect() }
    }

    pub fn param(&self, k: &str) -> Option<&Param> {
        self.params.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    pub fn real(&self, k: &str, padrao: f64) -> f64 {
        self.param(k).and_then(Param::real).unwrap_or(padrao)
    }

    pub fn bool(&self, k: &str, padrao: bool) -> bool {
        match self.param(k) {
            Some(Param::Bool(b)) => *b,
            Some(p) => p.real().map_or(padrao, |x| x != 0.0),
            None => padrao,
        }
    }

    pub fn texto(&self, k: &str, padrao: &str) -> String {
        self.param(k).map_or(padrao.to_string(), Param::py)
    }

    pub fn json(&self) -> Valor {
        Valor::Obj(vec![
            ("agente".into(), Valor::Texto(self.agente.clone())),
            ("params".into(), Valor::Obj(self.params.iter().map(|(k, v)| (k.clone(), v.valor())).collect())),
        ])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plano {
    pub pedido: String,
    pub etapas: Vec<Etapa>,
    pub avisos: Vec<String>,
}

/// Minúsculas e sem acentos (como NFKD + remover marcas combinantes).
pub fn normalizar(t: &str) -> String {
    t.to_lowercase().chars().filter_map(|c| {
        Some(match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            '\u{300}'..='\u{36f}' => return None,
            x => x,
        })
    }).collect()
}

pub fn segundos(ts: &str) -> f64 {
    let mut partes: Vec<f64> = ts.split(':').map(|p| p.parse().unwrap_or(0.0)).collect();
    while partes.len() < 3 {
        partes.insert(0, 0.0);
    }
    partes[0] * 3600.0 + partes[1] * 60.0 + partes[2]
}

pub const TEMPO: &str = r"(\d{1,2}:\d{2}(?::\d{2})?(?:\.\d+)?)";
const RES: [(&str, i64); 8] = [("480p", 480), ("720p", 720), ("1080p", 1080), ("full hd", 1080), ("1440p", 1440),
                                ("2k", 1440), ("4k", 2160), ("2160p", 2160)];

fn re(p: &str, t: &str) -> bool {
    Regex::de(p).casa(t)
}

pub fn planejar_regras(pedido: &str) -> Plano {
    let t = normalizar(pedido);
    let mut etapas: Vec<Etapa> = Vec::new();
    let mut avisos = Vec::new();
    fn por_em(etapas: &mut Vec<Etapa>, e: Etapa) {
        etapas.retain(|x| x.agente != e.agente);
        etapas.push(e);
    }
    macro_rules! por {
        ($e:expr) => {
            por_em(&mut etapas, $e)
        };
    }
    let m = Regex::de(&format!(r"{}\s*(?:ate|a|-|–)\s*{}", TEMPO, TEMPO)).buscar(&t);
    if re(r"\bcort|trecho|recort", &t) || m.is_some() {
        match &m {
            Some(m) => {
                let (ini, fim) = (segundos(m.grupo(1).unwrap_or("")), segundos(m.grupo(2).unwrap_or("")));
                if fim <= ini {
                    avisos.push("tempo final do corte é menor ou igual ao inicial; corte ignorado".to_string());
                } else {
                    por!(Etapa::nova("cortador", vec![("inicio", Param::Real(ini)), ("fim", Param::Real(fim))]));
                }
            }
            None => avisos.push("pedido de corte sem tempos no formato HH:MM:SS até HH:MM:SS".to_string()),
        }
    }
    if re("silencio|pausa", &t) {
        por!(Etapa::nova("silencios", vec![("margem_s", Param::Real(0.2))]));
    }
    if re(r"ruido|chiado|limp\w* (o )?audio|melhor\w* (o )?audio", &t) {
        por!(Etapa::nova("audio", vec![("reduzir_ruido", Param::Bool(true)), ("normalizar", Param::Bool(true))]));
    } else if re("normaliz|volume", &t) {
        por!(Etapa::nova("audio", vec![("reduzir_ruido", Param::Bool(false)), ("normalizar", Param::Bool(true))]));
    }
    if re(r"\bcenas?\b", &t) {
        por!(Etapa::nova("cenas", vec![("limiar", Param::Real(0.4))]));
    }
    if re(r"camera lenta|slow ?motion|interpol|suaviz|60 ?fps|mais quadros", &t) {
        let fator = if re(r"4x|quatro vezes|super lenta", &t) { 4 } else { 2 };
        por!(Etapa::nova("interpolador", vec![("fator", Param::Int(fator)), ("camera_lenta", Param::Bool(re("lenta|slow", &t)))]));
    }
    let mut altura = RES.iter().find(|(k, _)| t.contains(k)).map(|(_, h)| *h);
    if let Some(m) = Regex::de(r"\b(\d{3,4})p\b").buscar(&t) {
        if let Ok(h) = m.grupo(1).unwrap_or("").parse::<i64>() {
            if (144..=4320).contains(&h) {
                altura = Some(h);
            }
        }
    }
    if altura.is_some() || re(r"upscal|aument\w* (a )?resolucao|melhor\w* (a )?(qualidade|resolucao)", &t) {
        let agente = if re("sem ia|rapido", &t) { "escala" } else { "upscaler" };
        por!(Etapa::nova(agente, vec![("altura", Param::Int(altura.unwrap_or(1080)))]));
    }
    if re("legend", &t) {
        por!(Etapa::nova("transcritor", vec![("idioma", Param::Texto("pt".into()))]));
        por!(Etapa::nova("legendas", vec![("embutir", Param::Bool(true))]));
    } else if re("transcrev|transcri", &t) {
        por!(Etapa::nova("transcritor", vec![("idioma", Param::Texto("pt".into()))]));
    }
    if re(r"\b(gere|gerar|crie|criar)\b.*\bvideo", &t) {
        por!(Etapa::nova("gerador", vec![("prompt", Param::Texto(pedido.into()))]));
    }
    // "remova o carro" é edição generativa; "remova os silêncios/o ruído" não.
    let comuns = Regex::de("silencio|pausa|ruido|chiado|eco|trecho|parte|inicio|final|fim");
    let remove_objeto = Regex::de(r"\bremov\w* (?:a|o|as|os|essa|esse|essas|esses) (\w+)").achar_todos(&t).iter()
        .any(|w| comuns.no_inicio(w).is_none());
    if re(r"troqu\w* o fundo|substitu", &t) || remove_objeto {
        por!(Etapa::nova("editor_generativo", vec![("prompt", Param::Texto(pedido.into()))]));
    }
    if etapas.is_empty() {
        avisos.push("nenhuma tarefa reconhecida; reformule (ex.: 'retire os silêncios e coloque legendas')".into());
    } else {
        por!(Etapa::nova("exportador", vec![("crf", Param::Int(20))]));
    }
    etapas.sort_by_key(|e| ORDEM.iter().position(|a| *a == e.agente));
    Plano { pedido: pedido.into(), etapas, avisos }
}

fn tipos(agente: &str) -> Option<&'static [(&'static str, char)]> {
    // f = real, i = inteiro, b = booleano, s = texto
    Some(match agente {
        "cortador" => &[("inicio", 'f'), ("fim", 'f')],
        "silencios" => &[("margem_s", 'f')],
        "audio" => &[("reduzir_ruido", 'b'), ("normalizar", 'b')],
        "cenas" => &[("limiar", 'f')],
        "interpolador" => &[("fator", 'i'), ("camera_lenta", 'b')],
        "upscaler" | "escala" => &[("altura", 'i')],
        "transcritor" => &[("idioma", 's')],
        "legendas" => &[("embutir", 'b')],
        "exportador" => &[("crf", 'i')],
        "gerador" | "editor_generativo" => &[("prompt", 's')],
        _ => return None,
    })
}

/// Valida etapas propostas por um coordenador LLM (IDs e tipos), como `validate_steps`.
pub fn validar_etapas(bruto: &Valor) -> Result<Vec<Etapa>, String> {
    let Valor::Lista(itens) = bruto else { return Err("etapas devem ser uma lista".into()) };
    let mut out = Vec::new();
    for item in itens {
        let ag = item.get("agente").and_then(Valor::texto);
        let Some(permitidos) = ag.and_then(tipos) else {
            return Err(format!("agente desconhecido: {}", ag.map_or("None".to_string(), |a| format!("'{}'", a))));
        };
        let ag = ag.unwrap_or("");
        let mut params = Vec::new();
        if let Some(Valor::Obj(ps)) = item.get("params") {
            for (k, v) in ps {
                let Some((_, tipo)) = permitidos.iter().find(|(n, _)| n == k) else {
                    return Err(format!("parâmetro não permitido para {}: {}", ag, k));
                };
                let p = match (tipo, v) {
                    ('f', Valor::Num(x)) => Param::Real(*x),
                    ('i', Valor::Num(x)) if x.fract() == 0.0 => Param::Int(*x as i64),
                    ('b', Valor::Bool(b)) => Param::Bool(*b),
                    ('s', Valor::Texto(s)) => Param::Texto(s.clone()),
                    _ => return Err(format!("tipo inválido em {}.{}", ag, k)),
                };
                params.push((k.clone(), p));
            }
        }
        out.push(Etapa { agente: ag.into(), params });
    }
    out.sort_by_key(|e| ORDEM.iter().position(|a| *a == e.agente));
    Ok(out)
}

fn atribuicao<'a>(ats: &'a [Atribuicao], id: &str) -> Option<&'a Atribuicao> {
    ats.iter().find(|a| a.agente.id == id)
}

pub fn explicar(p: &Plano, ats: &[Atribuicao]) -> String {
    let mut l = vec![format!("Pedido: {}", p.pedido), String::new()];
    if p.etapas.is_empty() {
        l.push("Nenhuma etapa planejada.".into());
    }
    for (i, e) in p.etapas.iter().enumerate() {
        let a = atribuicao(ats, &e.agente);
        let ag = agente(&e.agente);
        let onde = a.and_then(|a| a.dispositivo.as_ref()).map_or("sem dispositivo".to_string(), |d| format!("{} ({})", d.id, d.tipo));
        let estado = if a.map_or(false, |a| a.disponivel) { "pronto" } else { "INDISPONÍVEL" };
        let params: Vec<String> = e.params.iter().filter(|(k, _)| k != "prompt").map(|(k, v)| format!("{}={}", k, v.py())).collect();
        l.push(format!("{}. {} — {}", i + 1, ag.map_or(e.agente.as_str(), |a| a.nome), ag.map_or("", |a| a.papel)));
        l.push(format!("   dispositivo: {} · estado: {}{}", onde, estado,
                       if params.is_empty() { String::new() } else { format!(" · {}", params.join(", ")) }));
        for m in a.map(|a| a.motivos.clone()).unwrap_or_default() {
            l.push(format!("   - {}", m));
        }
    }
    for av in &p.avisos {
        l.push(format!("Aviso: {}", av));
    }
    let bloqueados: Vec<&str> = p.etapas.iter().filter(|e| !atribuicao(ats, &e.agente).map_or(false, |a| a.disponivel))
        .map(|e| agente(&e.agente).map_or(e.agente.as_str(), |a| a.nome)).collect();
    l.push(String::new());
    if bloqueados.is_empty() {
        l.push("Nada foi executado. Confirme para executar.".into());
    } else {
        l.push(format!("Bloqueado: {} — o plano não pode rodar inteiro.", bloqueados.join(", ")));
    }
    l.join("\n")
}

pub fn primeiro_indisponivel(p: &Plano, ats: &[Atribuicao]) -> Option<String> {
    p.etapas.iter().find(|e| !atribuicao(ats, &e.agente).map_or(false, |a| a.disponivel)).map(|e| e.agente.clone())
}

/// Texto da tecla A da janela (o mesmo da versão Python).
pub fn painel(ats: &[Atribuicao]) -> String {
    let mut l = Vec::new();
    for a in ats {
        let dev = a.dispositivo.as_ref().map_or("nenhum".to_string(), |d| format!("{} ({})", d.id, d.tipo));
        l.push(format!("{} {} — {}", if a.disponivel { "[OK]" } else { "[--]" }, a.agente.nome, a.agente.papel));
        l.push(format!("      dispositivo: {} · {}", dev, a.agente.estado));
        l.extend(a.motivos.iter().map(|m| format!("      - {}", m)));
    }
    l.join("\n")
}

// ---------------- limpeza de Jobs/ ----------------

pub const MANTER: [&str; 6] = [".json", ".jsonl", ".csv", ".srt", ".txt", ".log"];

#[derive(Debug, Clone)]
pub struct ItemLimpeza {
    pub job: String,
    pub caminho: String,
    pub bytes: u64,
}

fn mais_recente(p: &str) -> f64 {
    let mut m = fs::symlink_metadata(p).map_or(0.0, |x| x.mtime() as f64 + x.mtime_nsec() as f64 / 1e9);
    if let Ok(it) = fs::read_dir(p) {
        for e in it.flatten() {
            let c = e.path().to_string_lossy().into_owned();
            let link = fs::symlink_metadata(&c).map_or(true, |x| x.file_type().is_symlink());
            if !link && e.path().is_dir() {
                m = m.max(mais_recente(&c));
            } else if let Ok(x) = fs::symlink_metadata(&c) {
                m = m.max(x.mtime() as f64 + x.mtime_nsec() as f64 / 1e9);
            }
        }
    }
    m
}

fn coletar(job: &str, dir: &str, itens: &mut Vec<ItemLimpeza>) {
    let Ok(it) = fs::read_dir(dir) else { return };
    let mut entradas: Vec<_> = it.flatten().collect();
    entradas.sort_by_key(|e| e.file_name());
    for e in entradas {
        let c = e.path().to_string_lossy().into_owned();
        let Ok(md) = fs::symlink_metadata(&c) else { continue };
        if md.is_dir() {
            coletar(job, &c, itens);
        } else {
            let nome = e.file_name().to_string_lossy().to_lowercase();
            if !MANTER.iter().any(|x| nome.ends_with(x)) {
                itens.push(ItemLimpeza { job: job.into(), caminho: c, bytes: md.len() });
            }
        }
    }
}

/// O que seria apagado: intermediários de jobs sem mudança há mais de `dias`.
pub fn planejar_limpeza(jobs: &str, dias: f64) -> Vec<ItemLimpeza> {
    let limite = comum::agora_s() - dias * 86400.0;
    let mut nomes: Vec<String> = fs::read_dir(jobs).map(|it| it.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    nomes.sort();
    let mut itens = Vec::new();
    for n in nomes {
        let job = format!("{}/{}", jobs.trim_end_matches('/'), n);
        let Ok(md) = fs::symlink_metadata(&job) else { continue };
        if !md.is_dir() || mais_recente(&job) > limite {
            continue;
        }
        coletar(&n, &job, &mut itens);
    }
    itens
}

fn remover_vazias(dir: &str) {
    if let Ok(it) = fs::read_dir(dir) {
        for e in it.flatten() {
            if fs::symlink_metadata(e.path()).map_or(false, |m| m.is_dir()) {
                remover_vazias(&e.path().to_string_lossy());
            }
        }
    }
    let _ = fs::remove_dir(dir); // só remove se vazia
}

/// Apaga os itens (nunca fora de Jobs/) e as pastas que ficarem vazias. Devolve bytes liberados.
pub fn executar_limpeza(jobs: &str, itens: &[ItemLimpeza]) -> u64 {
    let raiz = fs::canonicalize(jobs).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| jobs.into());
    let mut liberado = 0;
    for it in itens {
        let real = fs::canonicalize(&it.caminho).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        if !real.starts_with(&format!("{}/", raiz)) {
            continue;
        }
        if fs::remove_file(&it.caminho).is_ok() {
            liberado += it.bytes;
        }
    }
    if let Ok(it) = fs::read_dir(jobs) {
        for e in it.flatten() {
            if fs::symlink_metadata(e.path()).map_or(false, |m| m.is_dir()) {
                remover_vazias(&e.path().to_string_lossy());
            }
        }
    }
    liberado
}

#[cfg(test)]
mod testes {
    use super::*;

    fn dev(id: &str, tipo: &str, vram: Option<f64>) -> Dispositivo {
        Dispositivo::novo(id, tipo, id, vram, None)
    }

    fn ids(p: &Plano) -> Vec<&str> {
        p.etapas.iter().map(|e| e.agente.as_str()).collect()
    }

    #[test]
    fn plano_completo_em_ordem() {
        let p = planejar_regras("corte 00:00:15 até 00:00:30, retire os silêncios, coloque legendas e melhore para 1080p");
        assert_eq!(ids(&p), ["cortador", "silencios", "upscaler", "transcritor", "legendas", "exportador"]);
        assert_eq!(p.etapas[0].params, vec![("inicio".to_string(), Param::Real(15.0)), ("fim".to_string(), Param::Real(30.0))]);
        assert_eq!(p.etapas[2].param("altura"), Some(&Param::Int(1080)));
    }

    #[test]
    fn variantes() {
        for (pedido, esperado) in [
            ("reduza o chiado", vec!["audio", "exportador"]),
            ("câmera lenta 4x", vec!["interpolador", "exportador"]),
            ("converta para 720p sem IA", vec!["escala", "exportador"]),
            ("troque o fundo por uma sala de aula", vec!["editor_generativo", "exportador"]),
            ("crie um vídeo de uma floresta", vec!["gerador", "exportador"]),
            ("detecte as cenas", vec!["cenas", "exportador"]),
            ("remova o ruído", vec!["audio", "exportador"]),
            ("remova as pausas", vec!["silencios", "exportador"]),
        ] {
            assert_eq!(ids(&planejar_regras(pedido)), esperado, "{}", pedido);
        }
        assert!(ids(&planejar_regras("remova o carro do fundo")).contains(&"editor_generativo"));
        assert!(!ids(&planejar_regras("remova os silêncios da entrevista e limpe o áudio")).contains(&"editor_generativo"));
        let p = planejar_regras("corte 00:00:30 até 00:00:10");
        assert!(!ids(&p).contains(&"cortador") && !p.avisos.is_empty());
        let p = planejar_regras("faça algo bonito");
        assert!(p.etapas.is_empty() && p.avisos[0].contains("nenhuma tarefa"));
    }

    #[test]
    fn valida_etapas_do_llm() {
        let ok = validar_etapas(&crate::json::ler(r#"[{"agente": "exportador", "params": {"crf": 22}},
            {"agente": "cortador", "params": {"inicio": 1, "fim": 2.5}}]"#).unwrap()).unwrap();
        assert_eq!(ok.iter().map(|e| e.agente.as_str()).collect::<Vec<_>>(), ["cortador", "exportador"]);
        for ruim in [r#"[{"agente": "rm -rf"}]"#, r#"[{"agente": "cortador", "params": {"cmd": "x"}}]"#,
                     r#"[{"agente": "exportador", "params": {"crf": "20"}}]"#, r#"[{"agente": "exportador", "params": {"crf": true}}]"#] {
            assert!(validar_etapas(&crate::json::ler(ruim).unwrap()).is_err(), "{}", ruim);
        }
    }

    #[test]
    fn roteamento() {
        let ds = vec![dev("cpu", "cpu", None), dev("amdgpu:card1", "vulkan-apu", Some(512.0)),
                      dev("amdgpu:card0", "vulkan-dgpu", Some(8192.0)), dev("nvidia:0", "cuda", Some(8192.0))];
        let ger = rotear(agente("editor_generativo").unwrap(), &ds, &[], &[]);
        assert!(!ger.disponivel && ger.motivos.iter().any(|m| m.contains("8192 MiB < 12000 MiB")));
        // gerador (sd-cli, Vulkan): a RX 580 de 8 GB serve; falta ferramenta e pesos
        let g = rotear(agente("gerador").unwrap(), &ds, &[], &[]);
        assert_eq!(g.dispositivo.as_ref().unwrap().id, "amdgpu:card0");
        assert!(!g.disponivel && g.motivos.iter().any(|m| m == "pesos ausentes em Modelos/video/vae/*"));
        let up = rotear(agente("upscaler").unwrap(), &ds, &[], &[]);
        assert_eq!(up.dispositivo.unwrap().id, "amdgpu:card0");
        assert!(up.motivos.iter().any(|m| m.contains("pesos ausentes")));
        let tr = rotear(agente("transcritor").unwrap(), &[dev("cpu", "cpu", None)], &[], &[]);
        assert_eq!(tr.dispositivo.unwrap().id, "cpu");
        assert!(tr.motivos.iter().any(|m| m.contains("rodará na CPU")));
    }
}
