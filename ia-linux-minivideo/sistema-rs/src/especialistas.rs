//! Especialistas locais de planejamento e edição de vídeo.
//!
//! Papéis (JSON validado pelos schemas embutidos):
//! - Diretor: pedido → cenas e critérios de aceitação;
//! - Editor: cenas → operações e motores cadastrados;
//! - Fiscal de hardware: aprova, reduz ou suspende conforme sensores e limites (só leitura);
//! - Continuísta: fronteiras, áudio e coerência entre trechos.
//! Nenhum papel executa comandos: só `compilar` e o executor transformam JSON validado
//! em argumentos de ferramentas cadastradas, nunca em shell.

use crate::agentes::{self, Atribuicao, Etapa, Param, Plano, ORDEM, TEMPO};
use crate::comum::{self, arred, py_float, Juntar};
use crate::dispositivos::{self, Dispositivo};
use crate::esquema::{self, repr, ErroDeSchema};
use crate::executor::{self, Executor, Limites};
use crate::json::{self, Valor};
use crate::regex::Regex;
use crate::sha256;
use std::fs;
use std::process::{Command, Stdio};

pub const VERSAO: &str = "0.5.0";

fn o(pares: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(pares.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn t(x: &str) -> Valor {
    Valor::Texto(x.to_string())
}

fn n(x: f64) -> Valor {
    Valor::Num(x)
}

fn s<'a>(v: &'a Valor, k: &str) -> &'a str {
    v.get(k).and_then(Valor::texto).unwrap_or("")
}

fn f(v: &Valor, k: &str) -> Option<f64> {
    v.get(k).and_then(Valor::num)
}

fn lista<'a>(v: &'a Valor, k: &str) -> &'a [Valor] {
    match v.get(k) {
        Some(Valor::Lista(l)) => l,
        _ => &[],
    }
}

fn textos(v: &Valor, k: &str) -> Vec<String> {
    lista(v, k).iter().filter_map(Valor::texto).map(String::from).collect()
}

fn corta(x: &str, n: usize) -> String {
    x.chars().take(n).collect()
}

fn erro_schema(e: ErroDeSchema) -> String {
    e.to_string()
}

// ---------------- motores ----------------

pub struct Motor {
    pub id: &'static str,
    pub nome: &'static str,
    pub agentes: &'static [&'static str],
    pub backends: &'static [&'static str],
    pub vram_min_mib: Option<u32>,
    pub estado: &'static str,
    pub no_iso: bool,
    pub licenca: &'static str,
}

const fn m(id: &'static str, nome: &'static str, agentes: &'static [&'static str], backends: &'static [&'static str],
           vram_min_mib: Option<u32>, estado: &'static str, no_iso: bool, licenca: &'static str) -> Motor {
    Motor { id, nome, agentes, backends, vram_min_mib, estado, no_iso, licenca }
}

/// O Editor só escolhe motores deste catálogo, e só para os agentes listados.
/// VRAM "alvo" = limite de projeto, não medição.
pub const MOTORES: [Motor; 12] = [
    m("ffmpeg", "FFmpeg 6.1", &["cortador", "audio", "cenas", "escala", "legendas", "exportador", "montador"], &["cpu"], None,
      "estavel", true, "LGPL/GPL (build GPL com x264)"),
    m("auto-editor", "Auto-Editor 31.13.0", &["silencios"], &["cpu"], None, "estavel", true, "Unlicense"),
    m("whisper.cpp", "whisper.cpp 1.9.6", &["transcritor"], &["cpu", "vulkan", "cuda"], Some(500), "estavel", true, "MIT"),
    m("rife-ncnn-vulkan", "RIFE v4.6 (ncnn)", &["interpolador"], &["vulkan"], Some(1000), "estavel", true, "MIT"),
    m("realesrgan-ncnn-vulkan", "Real-ESRGAN (ncnn)", &["upscaler"], &["vulkan"], Some(1000), "estavel", true, "BSD-3-Clause"),
    m("llama.cpp", "llama.cpp + Qwen3 (GGUF)", &["diretor", "editor"], &["cpu", "vulkan", "cuda"], Some(1500), "estavel", true, "MIT"),
    m("stable-diffusion.cpp", "stable-diffusion.cpp (Wan2.2 TI2V 5B)", &["gerador", "quadro_chave"], &["cpu", "vulkan", "cuda"],
      Some(6000), "experimental", false, "MIT"),
    m("wan2.1-vace-1.3b", "Wan2.1 VACE 1.3B", &["gerador", "editor_generativo"], &["cuda"], Some(12000), "futuro", false,
      "Apache-2.0 (código VACE)"),
    m("editctrl-1.3b", "EditCtrl (Wan2.1 VACE 1.3B)", &["editor_generativo"], &["cuda"], Some(12000), "futuro", false, "Apache-2.0"),
    m("dfvedit-wan-1.3b", "DFVEdit (Wan2.1 1.3B)", &["editor_generativo"], &["cuda"], Some(12000), "futuro", false,
      "verificar no repositório"),
    m("ltx-2", "LTX-2 (ltx-pipelines)", &["gerador"], &["cuda"], Some(16000), "futuro", false,
      "LTX Community License (uso comercial ≥ US$10 mi/ano exige licença paga)"),
    m("wan2.2-ti2v-5b", "Wan2.2 TI2V-5B", &["gerador"], &["cuda"], Some(24000), "futuro", false, "Apache-2.0"),
];

pub fn motor(id: &str) -> Option<&'static Motor> {
    MOTORES.iter().find(|m| m.id == id)
}

pub fn matriz_texto() -> String {
    let cab = format!("{:<24} {:^5} {:^7} {:^5} {:>10}  {:<12} {:<6} licença", "motor", "CPU", "Vulkan", "CUDA", "VRAM mín.", "estado", "no ISO");
    let mut l = vec![cab.clone(), "-".repeat(cab.chars().count())];
    for m in &MOTORES {
        let marca = |b: &str| if m.backends.contains(&b) { "sim" } else { "-" };
        let vram = m.vram_min_mib.map_or("-".to_string(), |v| format!("{} MiB", v));
        l.push(format!("{:<24} {:^5} {:^7} {:^5} {:>10}  {:<12} {:<6} {}", m.id, marca("cpu"), marca("vulkan"), marca("cuda"), vram,
                       m.estado, if m.no_iso { "sim" } else { "não" }, m.licenca));
    }
    l.join("\n")
}

// ---------------- Diretor ----------------

const AGENTE_OBJETIVO: [(&str, &str); 10] = [
    ("cortador", "cortar"), ("silencios", "remover_silencios"), ("cenas", "detectar_cenas"), ("interpolador", "interpolar"),
    ("upscaler", "upscale_ia"), ("escala", "escalar"), ("transcritor", "transcrever"), ("legendas", "legendar"),
    ("gerador", "gerar_video"), ("editor_generativo", "editar_generativo"),
];
const SEPARADORES: &str = r"\bcena\s*\d+\s*:|;|\b(?:depois|em seguida|entao|e por fim|por fim)\b";

pub const PROMPT_DIRETOR: &str = "Você é o Diretor de um editor de vídeo local. Responda SOMENTE com um objeto JSON que obedeça ao \
schema fornecido. Divida o pedido em cenas (id c1, c2, ...), com início e fim em segundos quando o \
pedido indicar tempos, e liste objetivos apenas do enum permitido. Defina critérios de aceitação \
mensuráveis. Não escolha programas, não escreva comandos e não invente recursos.";

pub const PROMPT_EDITOR: &str = "Você é o Editor de um editor de vídeo local. Recebe o plano do Diretor e a lista de agentes e \
motores disponíveis. Responda SOMENTE com JSON no schema fornecido. Use apenas agentes e motores \
listados como disponíveis; o que não puder ser feito vai em 'rejeitados' com o motivo. Cada cena \
termina com o agente 'exportador'. Não escreva comandos de terminal.";

fn por_chave(p: &mut Vec<(String, Valor)>, k: &str, v: Valor) {
    match p.iter_mut().find(|(n, _)| n == k) {
        Some((_, x)) => *x = v,
        None => p.push((k.to_string(), v)),
    }
}

/// Objetivos e parâmetros de um trecho do pedido (reusa o planejador por regras).
fn objetivos(texto: &str) -> (Vec<String>, Vec<(String, Valor)>) {
    let plano = agentes::planejar_regras(texto);
    let mut objs = Vec::new();
    let mut params: Vec<(String, Valor)> = Vec::new();
    for e in &plano.etapas {
        let a = e.agente.as_str();
        if a == "exportador" {
            continue;
        }
        if a == "audio" {
            objs.push(if e.bool("reduzir_ruido", false) { "limpar_audio" } else { "normalizar_audio" }.to_string());
            continue;
        }
        if let Some((_, obj)) = AGENTE_OBJETIVO.iter().find(|(x, _)| *x == a).filter(|_| a != "cortador") {
            objs.push(obj.to_string());
        }
        match a {
            "interpolador" => {
                por_chave(&mut params, "fator_quadros", n(e.real("fator", 2.0)));
                if e.bool("camera_lenta", false) {
                    objs.push("camera_lenta".into());
                }
            }
            "upscaler" | "escala" => por_chave(&mut params, "altura", n(e.real("altura", 1080.0))),
            "transcritor" => por_chave(&mut params, "idioma", t(&e.texto("idioma", "pt"))),
            "gerador" | "editor_generativo" => por_chave(&mut params, "prompt_generativo", t(&corta(texto.trim(), 1000))),
            _ => {}
        }
    }
    (objs, params)
}

fn faixas(texto: &str) -> Vec<(f64, f64)> {
    let tn = agentes::normalizar(texto);
    Regex::de(&format!(r"{}\s*(?:ate|a|-|–)\s*{}", TEMPO, TEMPO)).todos(&tn).iter()
        .map(|m| (agentes::segundos(m.grupo(1).unwrap_or("")), agentes::segundos(m.grupo(2).unwrap_or("")))).collect()
}

fn dividir(texto: &str) -> Vec<String> {
    let cs: Vec<char> = texto.chars().collect();
    let mut partes = Vec::new();
    let mut ult = 0;
    for m in Regex::de(SEPARADORES).todos(texto) {
        partes.push(cs[ult..m.inicio].iter().collect());
        ult = m.fim;
    }
    partes.push(cs[ult..].iter().collect());
    partes
}

/// `info` (opcional) = descrição da entrada: fps, duração, áudio.
pub fn diretor_regras(pedido: &str, info: Option<&Valor>) -> Result<Valor, String> {
    let mut avisos: Vec<String> = Vec::new();
    let norm = agentes::normalizar(pedido);
    let tira = |p: &str| p.trim_matches(|c| c == ' ' || c == ',' || c == '.').to_string();
    let mut partes: Vec<String> = dividir(&norm).iter().map(|p| tira(p)).filter(|p| !p.is_empty()).collect();
    if partes.is_empty() {
        partes = vec![norm.clone()];
    }
    struct Cena {
        descricao: String,
        ini: Option<f64>,
        fim: Option<f64>,
        objetivos: Vec<String>,
        params: Vec<(String, Valor)>,
    }
    let mut cenas: Vec<Cena> = Vec::new();
    let mut globais: Vec<String> = Vec::new();
    let mut gparams: Vec<(String, Valor)> = Vec::new();
    for parte in &partes {
        let fx = faixas(parte);
        let (objs, params) = objetivos(parte);
        if fx.is_empty() {
            globais.extend(objs);
            for (k, v) in params {
                por_chave(&mut gparams, &k, v);
            }
            continue;
        }
        for (ini, fim) in fx {
            if fim <= ini {
                avisos.push(format!("trecho {:.1}–{:.1} s ignorado: fim antes do início", ini, fim));
                continue;
            }
            let mut o = vec!["cortar".to_string()];
            o.extend(objs.iter().cloned());
            cenas.push(Cena { descricao: corta(parte, 300), ini: Some(ini), fim: Some(fim), objetivos: o, params: params.clone() });
        }
    }
    if cenas.is_empty() {
        cenas.push(Cena { descricao: corta(&norm, 300), ini: None, fim: None, objetivos: vec![], params: vec![] });
    }
    let mut out_cenas = Vec::new();
    for (i, c) in cenas.iter_mut().enumerate() {
        for g in &globais {
            if !c.objetivos.contains(g) {
                c.objetivos.push(g.clone());
            }
        }
        let mut p = gparams.clone();
        for (k, v) in &c.params {
            por_chave(&mut p, k, v.clone());
        }
        let opt = |x: Option<f64>| x.map_or(Valor::Nulo, Valor::Num);
        let mut cv = vec![("descricao", t(&c.descricao)), ("inicio_s", opt(c.ini)), ("fim_s", opt(c.fim)),
                          ("objetivos", Valor::textos(c.objetivos.clone()))];
        if !p.is_empty() {
            cv.push(("parametros", Valor::Obj(p)));
        }
        cv.push(("id", t(&format!("c{}", i + 1))));
        out_cenas.push(o(cv));
    }
    if out_cenas.iter().all(|c| lista(c, "objetivos").is_empty()) {
        avisos.push("nenhuma operação reconhecida; reformule (ex.: 'retire os silêncios e coloque legendas')".into());
    }
    let criterios = criterios(&out_cenas, info);
    let out = o(vec![("papel", t("diretor")), ("versao", n(1.0)), ("pedido", t(&corta(pedido, 2000))), ("origem", t("regras")),
                     ("cenas", Valor::Lista(out_cenas)), ("criterios", Valor::Lista(criterios)), ("avisos", Valor::textos(avisos))]);
    validar_diretor(out)
}

fn criterios(cenas: &[Valor], info: Option<&Valor>) -> Vec<Valor> {
    let mut crit: Vec<Valor> = Vec::new();
    let mut add = |cena: &str, tipo: &str, alvo: Valor, tol: f64| {
        let id = format!("k{}", crit.len() + 1);
        crit.push(o(vec![("id", t(&id)), ("cena", t(cena)), ("tipo", t(tipo)), ("alvo", alvo), ("tolerancia", n(tol))]));
    };
    let fps_in = info.and_then(|i| f(i, "fps")).filter(|x| *x != 0.0);
    let tem_audio = info.map_or(false, |i| i.get("audio") == Some(&Valor::Bool(true)));
    for c in cenas {
        let objs = textos(c, "objetivos");
        let tem = |x: &str| objs.iter().any(|o| o == x);
        let p = c.get("parametros").cloned().unwrap_or_else(Valor::obj);
        let id = s(c, "id");
        if let (Some(ini), Some(fim)) = (f(c, "inicio_s"), f(c, "fim_s")) {
            let dur = fim - ini;
            if tem("remover_silencios") {
                add(id, "duracao_max_s", n(arred(dur, 3)), 0.25);
            } else if tem("camera_lenta") {
                add(id, "duracao_s", n(arred(dur * f(&p, "fator_quadros").unwrap_or(2.0), 3)), 0.5);
            } else if !(tem("gerar_video") || tem("editar_generativo")) {
                add(id, "duracao_s", n(arred(dur, 3)), 0.25);
            }
        }
        if tem("upscale_ia") || tem("escalar") {
            add(id, "altura", n(f(&p, "altura").unwrap_or(1080.0)), 0.0);
        }
        if let Some(fps) = fps_in.filter(|_| tem("interpolar") && !tem("camera_lenta")) {
            add(id, "fps_min", n(arred(fps * f(&p, "fator_quadros").unwrap_or(2.0) * 0.98, 2)), 0.0);
        }
        if (tem("limpar_audio") || tem("normalizar_audio")) && tem_audio {
            add(id, "loudness_lufs", n(-16.0), 2.0);
        }
        if tem("legendar") {
            add(id, "legenda_presente", Valor::Bool(true), 0.0);
        }
    }
    if tem_audio && !cenas.iter().any(|c| textos(c, "objetivos").iter().any(|o| o == "camera_lenta")) {
        add("final", "audio_presente", Valor::Bool(true), 0.0);
    }
    if cenas.len() > 1 {
        add("final", "fronteira_suave", Valor::Bool(true), 0.0);
    }
    crit
}

pub fn validar_diretor(plano: Valor) -> Result<Valor, String> {
    esquema::conferir("diretor", &plano).map_err(erro_schema)?;
    let ids: Vec<&str> = lista(&plano, "cenas").iter().map(|c| s(c, "id")).collect();
    let mut unicos = ids.clone();
    unicos.sort();
    unicos.dedup();
    if unicos.len() != ids.len() {
        return Err("#/cenas: ids de cena repetidos".into());
    }
    for c in lista(&plano, "cenas") {
        let (ini, fim) = (f(c, "inicio_s"), f(c, "fim_s"));
        if ini.is_some() != fim.is_some() {
            return Err(format!("#/cenas/{}: início e fim devem vir juntos", s(c, "id")));
        }
        if let (Some(a), Some(b)) = (ini, fim) {
            if b <= a {
                return Err(format!("#/cenas/{}: fim deve ser maior que o início", s(c, "id")));
            }
        }
    }
    for k in lista(&plano, "criterios") {
        if s(k, "cena") != "final" && !ids.contains(&s(k, "cena")) {
            return Err(format!("#/criterios/{}: cena inexistente {}", s(k, "id"), s(k, "cena")));
        }
    }
    Ok(plano)
}

// ---------------- Editor ----------------

fn objetivo_agente(obj: &str) -> Option<&'static str> {
    Some(match obj {
        "cortar" => "cortador",
        "remover_silencios" => "silencios",
        "limpar_audio" | "normalizar_audio" => "audio",
        "detectar_cenas" => "cenas",
        "interpolar" | "camera_lenta" => "interpolador",
        "upscale_ia" => "upscaler",
        "escalar" => "escala",
        "transcrever" => "transcritor",
        "legendar" => "legendas",
        "gerar_video" => "gerador",
        "editar_generativo" => "editor_generativo",
        _ => return None,
    })
}

pub fn motor_de(agente: &str, a: Option<&Atribuicao>) -> String {
    if let Some(fer) = a.and_then(|a| a.ferramenta.as_deref()) {
        let base = fer.rsplit('/').next().unwrap_or(fer);
        let m = match base {
            "ffmpeg" => Some("ffmpeg"),
            "auto-editor" => Some("auto-editor"),
            "whisper-cli" | "whisper-cpp" => Some("whisper.cpp"),
            "rife-ncnn-vulkan" => Some("rife-ncnn-vulkan"),
            "realesrgan-ncnn-vulkan" => Some("realesrgan-ncnn-vulkan"),
            "sd-cli" => Some("stable-diffusion.cpp"),
            _ => None,
        };
        if let Some(m) = m {
            return m.into();
        }
    }
    if agente == "gerador" || agente == "editor_generativo" {
        return "wan2.1-vace-1.3b".into();
    }
    MOTORES.iter().find(|m| m.agentes.contains(&agente)).map_or(String::new(), |m| m.id.to_string())
}

fn params_editor(agente: &str, cena: &Valor) -> Vec<(&'static str, Param)> {
    let p = cena.get("parametros").cloned().unwrap_or_else(Valor::obj);
    let objs = textos(cena, "objetivos");
    let tem = |x: &str| objs.iter().any(|o| o == x);
    match agente {
        "cortador" => vec![("inicio", Param::Real(f(cena, "inicio_s").unwrap_or(0.0))), ("fim", Param::Real(f(cena, "fim_s").unwrap_or(0.0)))],
        "audio" => vec![("reduzir_ruido", Param::Bool(tem("limpar_audio"))), ("normalizar", Param::Bool(true))],
        "cenas" => vec![("limiar", Param::Real(0.4))],
        "interpolador" => vec![("fator", Param::Int(f(&p, "fator_quadros").unwrap_or(2.0) as i64)), ("camera_lenta", Param::Bool(tem("camera_lenta")))],
        "upscaler" | "escala" => vec![("altura", Param::Int(f(&p, "altura").unwrap_or(1080.0) as i64))],
        "transcritor" => vec![("idioma", Param::Texto(p.get("idioma").and_then(Valor::texto).unwrap_or("pt").into()))],
        "legendas" => vec![("embutir", Param::Bool(true))],
        "silencios" => vec![("margem_s", Param::Real(0.2))],
        "gerador" | "editor_generativo" => {
            let pr = p.get("prompt_generativo").and_then(Valor::texto).unwrap_or(s(cena, "descricao"));
            vec![("prompt", Param::Texto(corta(pr, 1000)))]
        }
        "exportador" => vec![("crf", Param::Int(20))],
        _ => vec![],
    }
}

fn params_json(p: Vec<(&str, Param)>) -> Valor {
    Valor::Obj(p.into_iter().map(|(k, v)| (k.to_string(), v.valor())).collect())
}

fn op(cena: &str, agente: &str, motor: &str, params: Valor) -> Valor {
    o(vec![("cena", t(cena)), ("agente", t(agente)), ("motor", t(motor)), ("params", params)])
}

fn pos_ordem(a: &str) -> usize {
    ORDEM.iter().position(|x| *x == a).unwrap_or(usize::MAX)
}

pub fn editor_regras(diretor: &Valor, ats: &[Atribuicao]) -> Result<Valor, String> {
    let at = |id: &str| ats.iter().find(|a| a.agente.id == id);
    let mut ops: Vec<Valor> = Vec::new();
    let mut rejeitados: Vec<Valor> = Vec::new();
    for cena in lista(diretor, "cenas") {
        let cid = s(cena, "id");
        let mut ags: Vec<(&str, String)> = Vec::new();
        for obj in textos(cena, "objetivos") {
            if let Some(a) = objetivo_agente(&obj) {
                if !ags.iter().any(|(x, _)| *x == a) {
                    ags.push((a, obj));
                }
            }
        }
        if !ags.iter().any(|(x, _)| *x == "transcritor") && ags.iter().any(|(x, _)| *x == "legendas") {
            ags.push(("transcritor", "transcrever".into()));
        }
        let obj_de = |a: &str| ags.iter().find(|(x, _)| *x == a).map(|(_, o)| o.clone()).unwrap_or_default();
        let mut rej_cena: Vec<&str> = Vec::new();
        for agente in ORDEM.iter().filter(|a| ags.iter().any(|(x, _)| x == *a)) {
            let a = at(agente);
            if *agente == "legendas" && rej_cena.contains(&"transcritor") {
                rej_cena.push(agente);
                rejeitados.push(o(vec![("cena", t(cid)), ("objetivo", t(&obj_de(agente))),
                                       ("motivo", t("depende do transcritor, que está indisponível"))]));
                continue;
            }
            if !a.map_or(false, |a| a.disponivel) {
                rej_cena.push(agente);
                let motivo = a.map_or("agente desconhecido".to_string(), |a| a.motivos.join("; "));
                rejeitados.push(o(vec![("cena", t(cid)), ("objetivo", t(&obj_de(agente))), ("motivo", t(&corta(&motivo, 300)))]));
                continue;
            }
            ops.push(op(cid, agente, &motor_de(agente, a), params_json(params_editor(agente, cena))));
        }
        if ops.iter().any(|x| s(x, "cena") == cid) || rej_cena.is_empty() {
            ops.push(op(cid, "exportador", "ffmpeg", params_json(vec![("crf", Param::Int(20))])));
        }
    }
    let ops = harmonizar_loudness(ops, diretor);
    let out = o(vec![("papel", t("editor")), ("versao", n(1.0)), ("origem", t("regras")), ("operacoes", Valor::Lista(ops)),
                     ("rejeitados", Valor::Lista(rejeitados)),
                     ("montagem", o(vec![("transicao", t("corte")), ("duracao_transicao_s", n(0.0))]))]);
    validar_editor(out, diretor)
}

/// Com mais de uma cena, se alguma normaliza o áudio, todas normalizam (-16 LUFS):
/// evita salto de volume na fronteira entre trechos.
fn harmonizar_loudness(ops: Vec<Valor>, diretor: &Valor) -> Vec<Valor> {
    let cenas: Vec<&str> = lista(diretor, "cenas").iter().map(|c| s(c, "id")).collect();
    if cenas.len() < 2 || !ops.iter().any(|x| s(x, "agente") == "audio") {
        return ops;
    }
    let mut novas = Vec::new();
    for cid in cenas {
        let mut cena_ops: Vec<Valor> = ops.iter().filter(|x| s(x, "cena") == cid).cloned().collect();
        if !cena_ops.is_empty() && !cena_ops.iter().any(|x| s(x, "agente") == "audio") {
            let pos = cena_ops.iter().position(|x| pos_ordem(s(x, "agente")) > pos_ordem("audio")).unwrap_or(cena_ops.len());
            cena_ops.insert(pos, op(cid, "audio", "ffmpeg", params_json(vec![("reduzir_ruido", Param::Bool(false)),
                                                                             ("normalizar", Param::Bool(true))])));
        }
        novas.extend(cena_ops);
    }
    novas
}

fn etapa_de_op(x: &Valor) -> Result<Etapa, String> {
    let bruto = Valor::Lista(vec![o(vec![("agente", x.get("agente").cloned().unwrap_or(Valor::Nulo)),
                                         ("params", x.get("params").cloned().unwrap_or_else(Valor::obj))])]);
    Ok(agentes::validar_etapas(&bruto)?.remove(0))
}

/// Schema + semântica: cena existe, motor aceita o agente, parâmetros tipados.
pub fn validar_editor(plano: Valor, diretor: &Valor) -> Result<Valor, String> {
    esquema::conferir("editor", &plano).map_err(erro_schema)?;
    let ids: Vec<&str> = lista(diretor, "cenas").iter().map(|c| s(c, "id")).collect();
    let mut erros = Vec::new();
    for (i, x) in lista(&plano, "operacoes").iter().enumerate() {
        if !ids.contains(&s(x, "cena")) {
            erros.push(format!("#/operacoes/{}: cena inexistente {}", i, s(x, "cena")));
        }
        if !motor(s(x, "motor")).map_or(false, |m| m.agentes.contains(&s(x, "agente"))) {
            erros.push(format!("#/operacoes/{}: motor {} não serve ao agente {}", i, s(x, "motor"), s(x, "agente")));
        }
        if s(x, "agente") == "montador" {
            erros.push(format!("#/operacoes/{}: montagem é definida em 'montagem', não como operação", i));
            continue;
        }
        if let Err(e) = etapa_de_op(x) {
            erros.push(format!("#/operacoes/{}: {}", i, e));
        }
    }
    let mut vistos = Vec::new();
    for cid in ids {
        if vistos.contains(&cid) {
            continue;
        }
        vistos.push(cid);
        let ult = lista(&plano, "operacoes").iter().filter(|x| s(x, "cena") == cid).last();
        if ult.map_or(false, |u| s(u, "agente") != "exportador") {
            erros.push(format!("cena {}: a última operação deve ser o exportador", cid));
        }
    }
    if !erros.is_empty() {
        return Err(ErroDeSchema(erros).to_string());
    }
    Ok(plano)
}

// ---------------- tarefas (compilador) ----------------

#[derive(Debug, Clone)]
pub struct Tarefa {
    pub cena: String,
    pub agente: String,
    pub motor: String,
    pub params: Vec<(String, Param)>,
}

impl Tarefa {
    pub fn json(&self) -> Valor {
        o(vec![("cena", t(&self.cena)), ("agente", t(&self.agente)), ("motor", t(&self.motor)),
               ("params", Valor::Obj(self.params.iter().map(|(k, v)| (k.clone(), v.valor())).collect()))])
    }

    fn real(&self, k: &str) -> Option<f64> {
        self.params.iter().find(|(n, _)| n == k).and_then(|(_, v)| v.real())
    }
}

/// Operações do Editor → tarefas tipadas (mesma validação do planejador).
pub fn compilar(editor: &Valor) -> Result<Vec<Tarefa>, String> {
    lista(editor, "operacoes").iter().map(|x| {
        let e = etapa_de_op(x)?;
        Ok(Tarefa { cena: s(x, "cena").into(), agente: e.agente, motor: s(x, "motor").into(), params: e.params })
    }).collect()
}

// ---------------- Fiscal de hardware ----------------

const GPU_KINDS: [&str; 4] = ["vulkan-dgpu", "vulkan-apu", "vulkan-sw", "cuda"];
const REDUZIR: f64 = 2.0;
const PAUSAR: f64 = 3.0;

fn guard_bin() -> Option<String> {
    std::env::var("MINIVIDEO_GUARD_BIN").ok().filter(|x| !x.is_empty()).or_else(|| comum::quem("minivideo-guard"))
}

/// Primeira GPU com sensores e o nível da política do Safety Guard (só leitura).
pub fn leitura_gpu() -> Option<Valor> {
    let g = guard_bin()?;
    let a = comum::rodar(&[&g, "sample", "--json"], 30.0, None, Juntar::Separados);
    let l = match json::ler(a.texto.trim()).ok()? {
        Valor::Lista(l) => l.into_iter().next()?,
        _ => return None,
    };
    let entrada = o(vec![("leitura", l.clone())]).escrever();
    let d = comum::rodar(&[&g, "avaliar"], 30.0, Some(entrada.as_bytes()), Juntar::Separados);
    let dec = json::ler(d.texto.trim()).ok()?.get("decisao")?.clone();
    let m = l.get("metrics").cloned().unwrap_or_else(Valor::obj);
    let pega = |k: &str| m.get(k).cloned().unwrap_or(Valor::Nulo);
    Some(o(vec![("dispositivo", l.get("device_id").cloned().unwrap_or(Valor::Nulo)), ("temp_edge_c", pega("temp_edge_c")),
                ("vram_usada_mib", pega("vram_used_mib")), ("temp_cpu_c", pega("temp_cpu_c")),
                ("nivel", dec.get("nivel").cloned().unwrap_or(Valor::Nulo)), ("nivel_num", dec.get("nivel_num").cloned().unwrap_or(n(0.0))),
                ("motivos", dec.get("motivos").cloned().unwrap_or(Valor::Lista(vec![])))]))
}

/// Estimativa conservadora: PNGs de quadros + intermediários mp4.
pub fn estimar_disco_mib(tarefas: &[Tarefa], info: Option<&Valor>) -> f64 {
    let Some(info) = info.filter(|i| i.get("video").map_or(false, |v| *v != Valor::Nulo)) else { return 256.0 };
    let v = info.get("video").cloned().unwrap_or_else(Valor::obj);
    let w = f(&v, "width").filter(|x| *x != 0.0).unwrap_or(1280.0).trunc();
    let h = f(&v, "height").filter(|x| *x != 0.0).unwrap_or(720.0).trunc();
    let fps = f(info, "fps").filter(|x| *x != 0.0).unwrap_or(30.0);
    let tamanho = f(info, "tamanho_mib").filter(|x| *x != 0.0).unwrap_or(50.0).max(1.0);
    let mut total = 0.0;
    for x in tarefas {
        let dur = if x.agente == "cortador" {
            x.real("fim").unwrap_or(0.0) - x.real("inicio").unwrap_or(0.0)
        } else {
            f(info, "duracao").filter(|d| *d != 0.0).unwrap_or(60.0)
        };
        let quadros = dur * fps;
        let png = w * h * 3.0 * 0.6 / 1048576.0;
        if x.agente == "interpolador" {
            total += quadros * png * (1.0 + x.real("fator").unwrap_or(2.0));
        } else if x.agente == "upscaler" {
            total += quadros * png * (1.0 + 4.0);
        }
        total += tamanho * 1.5;
    }
    arred(total, 1)
}

pub fn limites_json(l: &Limites) -> Valor {
    o(vec![("tempo_max_etapa_s", n(l.tempo_max_etapa_s)), ("tempo_max_job_s", n(l.tempo_max_job_s)),
           ("memoria_max_mib", n(l.memoria_max_mib)), ("disco_reserva_mib", n(l.disco_reserva_mib)),
           ("altura_max_gpu_vulkan_sw", n(l.altura_max_gpu_vulkan_sw)), ("quadros_ram_fracao", n(l.quadros_ram_fracao))])
}

pub fn limites_de(v: &Valor) -> Limites {
    let mut l = Limites::default();
    let g = |k: &str, padrao: f64| f(v, k).unwrap_or(padrao);
    l.tempo_max_etapa_s = g("tempo_max_etapa_s", l.tempo_max_etapa_s);
    l.tempo_max_job_s = g("tempo_max_job_s", l.tempo_max_job_s);
    l.memoria_max_mib = g("memoria_max_mib", l.memoria_max_mib);
    l.disco_reserva_mib = g("disco_reserva_mib", l.disco_reserva_mib);
    l.altura_max_gpu_vulkan_sw = g("altura_max_gpu_vulkan_sw", l.altura_max_gpu_vulkan_sw);
    l.quadros_ram_fracao = g("quadros_ram_fracao", l.quadros_ram_fracao);
    l
}

/// `gpu`: leitura pronta (testes) ou None para ler agora.
pub fn fiscalizar(tarefas: &[Tarefa], ats: &[Atribuicao], info: Option<&Valor>, pasta: &str, lim: &Limites,
                  gpu: Option<Option<Valor>>) -> Result<Valor, String> {
    let gpu = gpu.unwrap_or_else(leitura_gpu);
    let ram = dispositivos::ram_disponivel_mib();
    let livre = comum::uso_do_disco(pasta).map(|(l, _)| l as f64 / 1048576.0);
    let estimativa = estimar_disco_mib(tarefas, info);
    let mut motivos = Vec::new();
    let mut geral = "aprovar";
    if let Some(lv) = livre.filter(|lv| lv - estimativa < lim.disco_reserva_mib) {
        geral = "suspender";
        motivos.push(format!("disco insuficiente: estimativa {:.0} MiB + reserva {:.0} MiB > livre {:.0} MiB", estimativa,
                             lim.disco_reserva_mib, lv));
    }
    if let Some(r) = ram.filter(|r| *r < 1024.0) {
        geral = "suspender";
        motivos.push(format!("RAM disponível baixa: {:.0} MiB (< 1024 MiB)", r));
    }
    if let Some(r) = ram.filter(|r| *r < lim.memoria_max_mib) {
        motivos.push(format!("limite de memória por etapa ({:.0} MiB) acima da RAM disponível ({:.0} MiB): o sistema pode ficar \
                              sem memória antes do limite", lim.memoria_max_mib, r));
    }
    let gnum = gpu.as_ref().and_then(|g| f(g, "nivel_num")).unwrap_or(0.0);
    let gdev = gpu.as_ref().map(|g| s(g, "dispositivo").to_string());
    let mut saida = Vec::new();
    for (i, x) in tarefas.iter().enumerate() {
        let a = ats.iter().find(|a| a.agente.id == x.agente);
        let dev = a.and_then(|a| a.dispositivo.as_ref());
        let mut dec = "aprovar";
        let mut mot: Vec<String> = Vec::new();
        let mut aj: Vec<(String, Valor)> = Vec::new();
        match (a, dev) {
            (None, _) => {
                dec = "suspender";
                mot.push("agente desconhecido".into());
            }
            (Some(a), _) if !a.disponivel => {
                dec = "suspender";
                mot.push(a.motivos.join("; "));
            }
            (Some(_), Some(d)) if GPU_KINDS.contains(&d.tipo.as_str()) => {
                let mesma = gdev.as_deref() == Some(d.id.as_str());
                if let (true, Some(g)) = (mesma, gpu.as_ref()) {
                    if gnum >= PAUSAR {
                        dec = "suspender";
                        mot.push(format!("GPU em nível '{}': aguarde esfriar ({})", s(g, "nivel"), textos(g, "motivos").join("; ")));
                    } else if gnum >= REDUZIR {
                        dec = "reduzir";
                        mot.push(format!("GPU em nível '{}': carga reduzida", s(g, "nivel")));
                        if x.agente == "upscaler" {
                            por_chave(&mut aj, "altura", n((x.real("altura").unwrap_or(1080.0).trunc()).min(720.0)));
                        }
                        if x.agente == "interpolador" {
                            por_chave(&mut aj, "fator", n(2.0));
                        }
                    }
                }
                if d.tipo == "vulkan-sw" && x.agente == "upscaler" {
                    let alvo = x.real("altura").unwrap_or(1080.0).trunc();
                    if alvo > lim.altura_max_gpu_vulkan_sw {
                        if dec == "aprovar" {
                            dec = "reduzir";
                        }
                        let atual = aj.iter().find(|(k, _)| k == "altura").and_then(|(_, v)| v.num()).unwrap_or(alvo);
                        por_chave(&mut aj, "altura", n(atual.min(lim.altura_max_gpu_vulkan_sw.trunc())));
                        mot.push("Vulkan por software: altura limitada para caber no tempo".into());
                    }
                }
                if gpu.is_none() && ["vulkan-dgpu", "vulkan-apu", "cuda"].contains(&d.tipo.as_str()) {
                    mot.push("sem leitura de sensores da GPU: o Safety Guard não poderá proteger esta etapa".into());
                }
            }
            _ => {}
        }
        saida.push(o(vec![("indice", n(i as f64)), ("cena", t(&x.cena)), ("agente", t(&x.agente)),
                          ("dispositivo", dev.map_or(Valor::Nulo, |d| t(&d.id))), ("decisao", t(dec)),
                          ("motivos", Valor::textos(mot)), ("ajustes", Valor::Obj(aj))]));
    }
    if saida.iter().any(|x| s(x, "decisao") == "suspender") {
        geral = "suspender";
    } else if geral == "aprovar" && saida.iter().any(|x| s(x, "decisao") == "reduzir") {
        geral = "reduzir";
    }
    let gpu_json = gpu.map_or(Valor::Nulo, |g| match g {
        Valor::Obj(p) => Valor::Obj(p.into_iter().filter(|(k, _)| k != "nivel_num").collect()),
        outro => outro,
    });
    let lj = limites_json(lim);
    let limites = Valor::Obj(["tempo_max_etapa_s", "tempo_max_job_s", "memoria_max_mib", "disco_reserva_mib", "altura_max_gpu_vulkan_sw"]
        .iter().map(|k| (k.to_string(), lj.get(k).cloned().unwrap_or(Valor::Nulo))).collect());
    let out = o(vec![("papel", t("fiscal")), ("versao", n(1.0)), ("decisao", t(geral)), ("motivos", Valor::textos(motivos)),
                     ("tarefas", Valor::Lista(saida)),
                     ("recursos", o(vec![("ram_disponivel_mib", ram.map_or(Valor::Nulo, |r| n(arred(r, 1)))),
                                         ("disco_livre_mib", livre.map_or(Valor::Nulo, |l| n(arred(l, 1)))),
                                         ("estimativa_disco_mib", n(estimativa)), ("gpu", gpu_json)])),
                     ("limites", limites)]);
    esquema::conferir("fiscal", &out).map_err(erro_schema)?;
    Ok(out)
}

/// Aplica 'reduzir' do Fiscal aos parâmetros (cópia). Nunca aumenta carga.
pub fn aplicar_ajustes(tarefas: &[Tarefa], fiscal: &Valor) -> Vec<Tarefa> {
    tarefas.iter().zip(lista(fiscal, "tarefas")).map(|(x, d)| {
        let mut nova = x.clone();
        if s(d, "decisao") == "reduzir" {
            for k in ["altura", "fator"] {
                if let (Some(aj), Some(atual)) = (d.get("ajustes").and_then(|a| f(a, k)), nova.real(k)) {
                    if let Some((_, v)) = nova.params.iter_mut().find(|(n, _)| n == k) {
                        *v = Param::Int(atual.min(aj) as i64);
                    }
                }
            }
        }
        nova
    }).chain(tarefas.iter().skip(lista(fiscal, "tarefas").len()).cloned()).collect()
}

// ---------------- Continuísta ----------------

const LIMIAR_VISUAL: f64 = 0.35;
const LIMIAR_LOUDNESS_DB: f64 = 6.0;

fn ffmpeg(args: &[&str]) -> Option<std::process::Output> {
    Command::new("ffmpeg").args(["-hide_banner", "-nostats"]).args(args).stdin(Stdio::null()).output().ok()
}

/// Loudness integrado EBU R128 (LUFS); None em silêncio ou falha.
pub fn loudness(caminho: &str, inicio: Option<f64>, duracao: Option<f64>) -> Option<f64> {
    let mut a: Vec<String> = Vec::new();
    if let Some(i) = inicio {
        a.extend(["-ss".into(), format!("{:.3}", i.max(0.0))]);
    }
    a.extend(["-i".into(), caminho.into()]);
    if let Some(d) = duracao {
        a.extend(["-t".into(), format!("{:.3}", d)]);
    }
    a.extend(["-vn", "-af", "ebur128", "-f", "null", "-"].iter().map(|x| x.to_string()));
    let refs: Vec<&str> = a.iter().map(String::as_str).collect();
    let out = ffmpeg(&refs)?;
    let err = String::from_utf8_lossy(&out.stderr);
    let mut ultimo: Option<String> = None;
    for (i, _) in err.match_indices("I:") {
        let resto = err[i + 2..].trim_start_matches([' ', '\t']);
        if resto.len() == err[i + 2..].len() {
            continue; // \s+ exige espaço depois de "I:"
        }
        let tok: String = resto.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == 'i' || *c == 'n' || *c == 'f').collect();
        if resto[tok.len()..].starts_with(" LUFS") && (tok == "-inf" || tok.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')) {
            ultimo = Some(tok);
        }
    }
    let v: f64 = ultimo.filter(|x| x != "-inf")?.parse().ok()?;
    (v > -70.0).then_some(v)
}

fn quadro(caminho: &str, fim: bool) -> Option<Vec<u8>> {
    let pos: [&str; 2] = if fim { ["-sseof", "-0.2"] } else { ["-ss", "0"] };
    let out = ffmpeg(&[pos[0], pos[1], "-i", caminho, "-frames:v", "1", "-vf", "scale=64:36,format=gray", "-f", "rawvideo", "-"])?;
    (out.stdout.len() == 64 * 36).then_some(out.stdout)
}

pub fn diferenca_visual(a: &str, b: &str) -> Option<f64> {
    let (fa, fb) = (quadro(a, true)?, quadro(b, false)?);
    let soma: f64 = fa.iter().zip(&fb).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum();
    Some(arred(soma / (255.0 * fa.len() as f64), 4))
}

fn medir(cena: &str, caminho: &str) -> Result<Valor, String> {
    let i = executor::sondar(caminho)?;
    let v = i.video.clone().unwrap_or_else(Valor::obj);
    let int = |k: &str| f(&v, k).filter(|x| *x != 0.0).map_or(Valor::Nulo, |x| n(x.trunc()));
    Ok(o(vec![("cena", t(cena)), ("duracao_s", n(arred(i.duracao, 3))), ("largura", int("width")), ("altura", int("height")),
              ("fps", i.fps.filter(|x| *x != 0.0).map_or(Valor::Nulo, |x| n(arred(x, 3)))), ("audio", Valor::Bool(i.audio)),
              ("loudness_lufs", if i.audio { loudness(caminho, None, None).map_or(Valor::Nulo, n) } else { Valor::Nulo })]))
}

/// `reducoes`: tarefas que o Fiscal reduziu, por cena (explica critérios não atendidos).
pub fn avaliar(trechos: &[(String, String)], final_: Option<&str>, diretor: &Valor, montagem: &Valor,
               artefatos: &[(String, String)], reducoes: &[Valor]) -> Result<Valor, String> {
    let mut notas: Vec<String> = Vec::new();
    let Some(fin) = final_.filter(|p| std::path::Path::new(p).exists()) else {
        let out = o(vec![("papel", t("continuista")), ("versao", n(1.0)), ("veredito", t("reprovado")), ("trechos", Valor::Lista(vec![])),
                         ("fronteiras", Valor::Lista(vec![])), ("criterios", Valor::Lista(vec![])),
                         ("notas", Valor::textos(["saída final ausente"]))]);
        esquema::conferir("continuista", &out).map_err(erro_schema)?;
        return Ok(out);
    };
    let med: Vec<Valor> = trechos.iter().map(|(c, p)| medir(c, p)).collect::<Result<_, _>>()?;
    let med_final = medir("final", fin)?;
    let mut fronteiras: Vec<Valor> = Vec::new();
    for i in 0..trechos.len().saturating_sub(1) {
        let ((ca, pa), (cb, pb)) = (&trechos[i], &trechos[i + 1]);
        let (ma, mb) = (&med[i], &med[i + 1]);
        let aud = |m: &Valor| m.get("audio") == Some(&Valor::Bool(true));
        let vis = diferenca_visual(pa, pb);
        let la = if aud(ma) { loudness(pa, Some((f(ma, "duracao_s").unwrap_or(0.0) - 1.0).max(0.0)), Some(1.0)) } else { None };
        let lb = if aud(mb) { loudness(pb, Some(0.0), Some(1.0)) } else { None };
        let salto = match (la, lb) {
            (Some(a), Some(b)) => Some(arred((a - b).abs(), 2)),
            _ => None,
        };
        let mesma_res = ma.get("largura") == mb.get("largura") && ma.get("altura") == mb.get("altura");
        let mesmo_fps = match (f(ma, "fps"), f(mb, "fps")) {
            (Some(a), Some(b)) => (a - b).abs() < 0.01,
            _ => false,
        };
        let suave = vis.map_or(true, |v| v <= LIMIAR_VISUAL) || s(montagem, "transicao") == "crossfade";
        let ok = suave && salto.map_or(true, |x| x <= LIMIAR_LOUDNESS_DB) && aud(ma) == aud(mb);
        if !(mesma_res && mesmo_fps) {
            notas.push(format!("{}→{}: formatos diferentes; o montador normalizou resolução/fps na saída final", ca, cb));
        }
        if !suave {
            notas.push(format!("{}→{}: salto visual {:.2} (> {}); considere transição crossfade", ca, cb, vis.unwrap_or(0.0), LIMIAR_VISUAL));
        }
        if let Some(x) = salto.filter(|x| *x > LIMIAR_LOUDNESS_DB) {
            notas.push(format!("{}→{}: salto de loudness {:.1} dB", ca, cb, x));
        }
        if aud(ma) != aud(mb) {
            notas.push(format!("{}→{}: um trecho tem áudio e o outro não", ca, cb));
        }
        fronteiras.push(o(vec![("entre", Valor::textos([ca.clone(), cb.clone()])), ("diferenca_visual", vis.map_or(Valor::Nulo, n)),
                               ("salto_loudness_db", salto.map_or(Valor::Nulo, n)), ("mesma_resolucao", Valor::Bool(mesma_res)),
                               ("mesmo_fps", Valor::Bool(mesmo_fps)), ("ok", Valor::Bool(ok))]));
    }
    let mut criterios: Vec<Valor> = Vec::new();
    for k in lista(diretor, "criterios") {
        let alvo_med = if s(k, "cena") == "final" || trechos.len() == 1 {
            Some(&med_final)
        } else {
            med.iter().find(|m| s(m, "cena") == s(k, "cena"))
        };
        let alvo = k.get("alvo").cloned().unwrap_or(Valor::Nulo);
        let tol = f(k, "tolerancia").unwrap_or(0.0);
        let (mut medido, mut ok) = (Valor::Nulo, false);
        if let Some(am) = alvo_med {
            let a = alvo.num().unwrap_or(0.0);
            match s(k, "tipo") {
                "duracao_s" => {
                    medido = am.get("duracao_s").cloned().unwrap_or(Valor::Nulo);
                    ok = medido.num().map_or(false, |x| (x - a).abs() <= tol);
                }
                "duracao_max_s" => {
                    medido = am.get("duracao_s").cloned().unwrap_or(Valor::Nulo);
                    ok = medido.num().map_or(false, |x| x <= a + tol);
                }
                "altura" => {
                    medido = am.get("altura").cloned().unwrap_or(Valor::Nulo);
                    ok = medido.num().map_or(false, |x| (x - a).abs() <= tol);
                }
                "fps_min" => {
                    medido = am.get("fps").cloned().unwrap_or(Valor::Nulo);
                    ok = medido.num().map_or(false, |x| x >= a - tol);
                }
                "loudness_lufs" => {
                    medido = am.get("loudness_lufs").cloned().unwrap_or(Valor::Nulo);
                    ok = medido.num().map_or(false, |x| (x - a).abs() <= tol);
                }
                "audio_presente" => {
                    medido = med_final.get("audio").cloned().unwrap_or(Valor::Bool(false));
                    ok = medido == alvo;
                }
                "legenda_presente" => {
                    medido = Valor::Bool(artefatos.iter().any(|(k, v)| k == "srt" && !v.is_empty()));
                    ok = medido == alvo;
                }
                "fronteira_suave" => {
                    medido = Valor::Bool(fronteiras.iter().all(|x| x.get("ok") == Some(&Valor::Bool(true))));
                    ok = medido == alvo;
                }
                _ => {}
            }
        }
        criterios.push(o(vec![("id", t(s(k, "id"))), ("tipo", t(s(k, "tipo"))), ("alvo", alvo), ("medido", medido), ("ok", Valor::Bool(ok))]));
    }
    let tudo = |l: &[Valor]| l.iter().all(|x| x.get("ok") == Some(&Valor::Bool(true)));
    let veredito = if tudo(&criterios) && tudo(&fronteiras) { "aprovado" } else { "ressalvas" };
    for c in &criterios {
        if c.get("ok") == Some(&Valor::Bool(true)) {
            continue;
        }
        let cena = lista(diretor, "criterios").iter().find(|k| s(k, "id") == s(c, "id")).map(|k| s(k, "cena")).unwrap_or("");
        let mut causa = String::new();
        if let Some(r) = reducoes.iter().find(|r| s(r, "cena") == cena) {
            if ["altura", "fps_min"].contains(&s(c, "tipo")) {
                causa = format!(" — reduzido pelo Fiscal ({})", textos(r, "motivos").join("; "));
            }
        }
        notas.push(format!("critério {} ({}) não atendido: alvo {}, medido {}{}", s(c, "id"), s(c, "tipo"),
                           valor_py(c.get("alvo"), s(c, "tipo"), false), valor_py(c.get("medido"), s(c, "tipo"), true), causa));
    }
    let mut tre = med.clone();
    if trechos.len() > 1 {
        tre.push(med_final);
    }
    notas.truncate(60);
    let out = o(vec![("papel", t("continuista")), ("versao", n(1.0)), ("veredito", t(veredito)), ("trechos", Valor::Lista(tre)),
                     ("fronteiras", Valor::Lista(fronteiras)), ("criterios", Valor::Lista(criterios)), ("notas", Valor::textos(notas))]);
    esquema::conferir("continuista", &out).map_err(erro_schema)?;
    Ok(out)
}

/// Como o Python imprime alvo/medido de um critério (duração e fps são float; altura e LUFS, int).
/// `medido`: valores medidos de loudness vêm do ffmpeg e são sempre float.
pub fn valor_py(v: Option<&Valor>, tipo: &str, medido: bool) -> String {
    match v {
        Some(Valor::Num(x)) if ["duracao_s", "duracao_max_s", "fps_min"].contains(&tipo) => py_float(*x),
        Some(Valor::Num(x)) if tipo == "loudness_lufs" && (medido || x.fract() != 0.0) => py_float(*x),
        Some(x) => repr(x),
        None => "None".into(),
    }
}

// ---------------- LLM local (opcional) ----------------

pub const ENV_URL: &str = "MINI_IA_VIDEOS_ORCHESTRATOR_URL";
pub const ENV_MODEL: &str = "MINI_IA_VIDEOS_ORCHESTRATOR_MODEL";
pub const ENV_TIMEOUT: &str = "MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT";

/// Qwen3 local por API compatível com OpenAI (llama-server). O modelo só devolve TEXTO JSON,
/// que passa pelo schema e pela validação semântica; nunca vira comando.
pub struct ClienteLlm {
    pub url: String,
    pub modelo: String,
    pub limite_s: f64,
}

impl ClienteLlm {
    pub fn do_ambiente() -> Result<ClienteLlm, String> {
        let env = |k: &str| std::env::var(k).ok().filter(|x| !x.is_empty());
        ClienteLlm::novo(env(ENV_URL).unwrap_or_default(), env(ENV_MODEL).unwrap_or_else(|| "Qwen3-1.7B".into()),
                         env(ENV_TIMEOUT).and_then(|x| x.parse().ok()).unwrap_or(30.0))
    }

    pub fn novo(url: String, modelo: String, limite_s: f64) -> Result<ClienteLlm, String> {
        let url = url.trim_end_matches('/').to_string();
        if !url.is_empty() && !["http://127.", "http://localhost", "http://[::1]"].iter().any(|p| url.starts_with(p)) {
            // Execução local: nenhum serviço externo recebe o pedido do usuário.
            return Err(format!("URL do orquestrador não é local: {}", url));
        }
        Ok(ClienteLlm { url, modelo, limite_s })
    }

    pub fn configurado(&self) -> bool {
        !self.url.is_empty()
    }

    /// (objeto, registro). Não valida semântica: isso é do papel.
    pub fn json_por_schema(&self, sistema: &str, usuario: &str, schema: &Valor) -> (Result<Valor, String>, Valor) {
        let corpo = o(vec![
            ("model", t(&self.modelo)), ("temperature", n(0.0)), ("max_tokens", n(2048.0)),
            ("messages", Valor::Lista(vec![o(vec![("role", t("system")), ("content", t(sistema))]),
                                           o(vec![("role", t("user")), ("content", t(usuario))])])),
            ("response_format", o(vec![("type", t("json_schema")),
                                       ("json_schema", o(vec![("name", t(schema.get("title").and_then(Valor::texto).unwrap_or("saida"))),
                                                              ("schema", schema.clone())]))])),
        ]);
        let mut reg = o(vec![("url", t(&self.url)), ("modelo", t(&self.modelo)), ("sistema", t(sistema)), ("usuario", t(usuario)),
                             ("resposta", Valor::Nulo), ("erro", Valor::Nulo), ("segundos", Valor::Nulo)]);
        let t0 = std::time::Instant::now();
        let r = (|| -> Result<Valor, String> {
            if !self.configurado() {
                return Err(format!("{} não definido", ENV_URL));
            }
            let url = format!("{}/chat/completions", self.url);
            let lim = format!("{}", self.limite_s.max(1.0) as u64);
            let saida = comum::rodar(&["curl", "-sS", "--fail", "--noproxy", "*", "--max-time", &lim, "-H", "Content-Type: application/json",
                                       "--data-binary", "@-", &url], self.limite_s + 5.0, Some(corpo.escrever().as_bytes()),
                                     Juntar::Separados);
            if saida.codigo != Some(0) {
                return Err(format!("URLError: {}", saida.texto.trim()));
            }
            let d = json::ler(saida.texto.trim()).map_err(|e| format!("ValueError: {}", e))?;
            let texto = lista(&d, "choices").first().and_then(|c| c.get("message")).and_then(|m| m.get("content"))
                .and_then(Valor::texto).ok_or("KeyError: 'choices'")?.to_string();
            reg.set("resposta", t(&texto));
            let (i, fim) = (texto.find('{'), texto.rfind('}'));
            match (i, fim) {
                (Some(i), Some(fim)) if fim > i => json::ler(&texto[i..=fim]).map_err(|e| format!("ValueError: {}", e)),
                _ => Err("ValueError: resposta sem objeto JSON".into()),
            }
        })();
        if let Err(e) = &r {
            reg.set("erro", t(e));
        }
        reg.set("segundos", n(arred(t0.elapsed().as_secs_f64(), 3)));
        (r, reg)
    }
}

/// Roda um papel no modo pedido (regras, qwen, auto), registrando cada tentativa do LLM.
pub fn executar_papel(nome: &str, modo: &str, regras: &dyn Fn() -> Result<Valor, String>,
                      validar: &dyn Fn(Valor) -> Result<Valor, String>, sistema: &str, usuario: &str,
                      cliente: Option<&ClienteLlm>, registros: &mut Vec<Valor>) -> Result<Valor, String> {
    if !["regras", "qwen", "auto"].contains(&modo) {
        return Err(format!("modo inválido: {}", modo));
    }
    if modo == "regras" || (modo == "auto" && !cliente.map_or(false, ClienteLlm::configurado)) {
        return regras();
    }
    let tentativa = (|| -> Result<Valor, String> {
        let c = cliente.ok_or("nenhum cliente LLM")?;
        let schema = esquema::carregar(nome)?;
        let (r, mut reg) = c.json_por_schema(sistema, usuario, &schema);
        reg.set("papel", t(nome));
        let idx = registros.len();
        registros.push(reg);
        let mut obj = r?;
        obj.set("origem", t("llm"));
        validar(obj).map_err(|e| {
            let msg = format!("resposta rejeitada pelo schema/semântica: {}", e);
            registros[idx].set("erro", t(&msg));
            msg
        })
    })();
    match tentativa {
        Ok(v) => Ok(v),
        Err(e) => {
            if registros.last().map_or(true, |r| s(r, "papel") != nome) {
                registros.push(o(vec![("papel", t(nome)), ("erro", t(&e)), ("resposta", Valor::Nulo)]));
            }
            if modo == "qwen" {
                return Err(e);
            }
            if let Some(r) = registros.last_mut() {
                r.set("fallback", t("regras"));
            }
            regras()
        }
    }
}

// ---------------- pipeline ----------------

#[derive(Debug)]
pub enum Falha {
    Recusado(String),
    Erro(String),
}

pub struct PlanoEsp {
    pub job_id: String,
    pub pedido: String,
    pub modo: String,
    pub entrada: Option<Valor>,
    pub diretor: Valor,
    pub editor: Valor,
    pub tarefas: Vec<Tarefa>,
    pub fiscal: Valor,
    pub limites: Limites,
    pub llm: Vec<Valor>,
    pub dispositivos: Vec<Valor>,
    pub atribuicoes: Vec<Atribuicao>,
}

pub fn abspath(p: &str) -> String {
    let base = if p.starts_with('/') { String::new() } else { std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default() };
    let mut partes: Vec<&str> = Vec::new();
    let junto = format!("{}/{}", base, p);
    for c in junto.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                partes.pop();
            }
            x => partes.push(x),
        }
    }
    format!("/{}", partes.join("/"))
}

fn descrever_entrada(entrada: &str) -> Result<Valor, String> {
    let i = executor::sondar(entrada)?;
    let v = i.video.clone().unwrap_or_else(Valor::obj);
    let tam = fs::metadata(entrada).map_err(|e| format!("{}: {}", entrada, e))?.len() as f64;
    Ok(o(vec![("caminho", t(&abspath(entrada))), ("sha256", t(&sha256::de_arquivo(entrada).unwrap_or_default())),
              ("tamanho_mib", n(arred(tam / 1048576.0, 3))), ("duracao", n(i.duracao)), ("fps", i.fps.map_or(Valor::Nulo, n)),
              ("largura", v.get("width").cloned().unwrap_or(Valor::Nulo)), ("altura", v.get("height").cloned().unwrap_or(Valor::Nulo)),
              ("audio", Valor::Bool(i.audio))]))
}

fn dispositivos_json(ds: &[Dispositivo]) -> Vec<Valor> {
    ds.iter().map(|d| o(vec![("id", t(&d.id)), ("tipo", t(&d.tipo)), ("nome", t(&d.nome)), ("vram_mib", d.vram_mib.map_or(Valor::Nulo, n)),
                            ("usavel", Valor::Bool(d.usavel))])).collect()
}

fn atribuicoes(raiz: &str, ds: &[Dispositivo]) -> Vec<Atribuicao> {
    let extras: Vec<String> = agentes::PASTAS_DE_FERRAMENTAS.iter().map(|x| x.to_string()).collect();
    agentes::rotear_todos(ds, &agentes::pastas_de_modelos(raiz), &extras)
}

fn novo_job_id(prefixo: &str) -> String {
    format!("{}-{}", prefixo, comum::carimbo_local(&comum::hora_local(), false))
}

pub fn planejar(pedido: &str, entrada: Option<&str>, modo: &str, raiz: &str, ds: Option<Vec<Dispositivo>>,
                gpu: Option<Option<Valor>>) -> Result<PlanoEsp, String> {
    let ds = ds.unwrap_or_else(dispositivos::detectar);
    let ats = atribuicoes(raiz, &ds);
    let lim = Limites::default();
    let ent = match entrada {
        Some(e) => Some(descrever_entrada(e)?),
        None => None,
    };
    let info = ent.as_ref().map(|e| o(vec![
        ("fps", e.get("fps").cloned().unwrap_or(Valor::Nulo)), ("audio", e.get("audio").cloned().unwrap_or(Valor::Bool(false))),
        ("duracao", e.get("duracao").cloned().unwrap_or(Valor::Nulo)), ("tamanho_mib", e.get("tamanho_mib").cloned().unwrap_or(Valor::Nulo)),
        ("video", o(vec![("width", e.get("largura").cloned().unwrap_or(Valor::Nulo)), ("height", e.get("altura").cloned().unwrap_or(Valor::Nulo))])),
    ]));
    let cliente = if modo != "regras" { ClienteLlm::do_ambiente().ok() } else { None };
    let mut registros = Vec::new();
    let usuario_d = o(vec![("pedido", t(pedido)), ("entrada", info.clone().unwrap_or(Valor::Nulo))]).escrever();
    let d = executar_papel("diretor", modo, &|| diretor_regras(pedido, info.as_ref()), &validar_diretor, PROMPT_DIRETOR, &usuario_d,
                           cliente.as_ref(), &mut registros)?;
    let disponiveis: Vec<Valor> = ats.iter().filter(|a| a.disponivel).map(|a| o(vec![
        ("agente", t(a.agente.id)), ("motor", t(&motor_de(a.agente.id, Some(a)))), ("motivos", Valor::textos(a.motivos.clone()))])).collect();
    let usuario_e = o(vec![("diretor", d.clone()), ("agentes_disponiveis", Valor::Lista(disponiveis))]).escrever();
    let e = executar_papel("editor", modo, &|| editor_regras(&d, &ats), &|x| validar_editor(x, &d), PROMPT_EDITOR, &usuario_e,
                           cliente.as_ref(), &mut registros)?;
    let tarefas = compilar(&e)?;
    let fis = fiscalizar(&tarefas, &ats, info.as_ref(), &format!("{}/Jobs", raiz), &lim, gpu)?;
    Ok(PlanoEsp { job_id: novo_job_id("esp"), pedido: pedido.into(), modo: modo.into(), entrada: ent, diretor: d, editor: e, tarefas,
                  fiscal: fis, limites: lim, llm: registros, dispositivos: dispositivos_json(&ds), atribuicoes: ats })
}

/// Junta trechos normalizando resolução, fps e áudio (sem shell).
pub fn montar(trechos: &[String], saida: &str, montagem: &Valor, lim: &Limites) -> Result<(), String> {
    let infos: Vec<executor::Info> = trechos.iter().map(|x| executor::sondar(x)).collect::<Result<_, _>>()?;
    // Alvo = maior resolução e maior fps entre os trechos: não desfaz upscale nem interpolação.
    let mut maior = &infos[0];
    for i in &infos {
        if i.largura * i.altura.unwrap_or(0) > maior.largura * maior.altura.unwrap_or(0) {
            maior = i;
        }
    }
    let (w, h) = (maior.largura, maior.altura.unwrap_or(0));
    let fps = infos.iter().map(|i| i.fps.unwrap_or(0.0)).fold(0.0, f64::max);
    let fps = if fps == 0.0 { 30.0 } else { fps };
    let mut cmd: Vec<String> = vec!["ffmpeg".into(), "-y".into(), "-v".into(), "error".into()];
    for x in trechos {
        cmd.extend(["-i".into(), x.clone()]);
    }
    let mut filtros = Vec::new();
    let qtd = trechos.len();
    for (i, info) in infos.iter().enumerate() {
        filtros.push(format!("[{i}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={:.6},format=yuv420p[v{i}]", fps));
        if info.audio {
            filtros.push(format!("[{i}:a]aresample=48000,aformat=channel_layouts=stereo[a{i}]"));
        } else {
            filtros.push(format!("anullsrc=r=48000:cl=stereo,atrim=0:{:.3}[a{i}]", info.duracao));
        }
    }
    let dur_x = f(montagem, "duracao_transicao_s").unwrap_or(0.0);
    let mapa: [String; 2];
    if s(montagem, "transicao") == "crossfade" && dur_x > 0.0 {
        let (mut vprev, mut aprev, mut offset) = ("v0".to_string(), "a0".to_string(), 0.0);
        for i in 1..qtd {
            offset += infos[i - 1].duracao - dur_x;
            filtros.push(format!("[{}][v{}]xfade=transition=fade:duration={}:offset={:.3}[vx{}]", vprev, i, py_float(dur_x), offset, i));
            filtros.push(format!("[{}][a{}]acrossfade=d={}[ax{}]", aprev, i, py_float(dur_x), i));
            vprev = format!("vx{}", i);
            aprev = format!("ax{}", i);
        }
        mapa = [format!("[{}]", vprev), format!("[{}]", aprev)];
    } else {
        filtros.push(format!("{}concat=n={}:v=1:a=1[vout][aout]", (0..qtd).map(|i| format!("[v{i}][a{i}]")).collect::<String>(), qtd));
        mapa = ["[vout]".into(), "[aout]".into()];
    }
    cmd.extend(["-filter_complex".into(), filtros.join(";"), "-map".into(), mapa[0].clone(), "-map".into(), mapa[1].clone()]);
    cmd.extend(["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].iter().map(|x| x.to_string()));
    cmd.push(saida.into());
    let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
    let r = comum::rodar(&refs, lim.tempo_max_etapa_s, None, Juntar::Separados);
    if r.codigo != Some(0) {
        return Err(format!("montador: {}", comum::cauda(r.texto.trim(), 400)));
    }
    Ok(())
}

fn primeira_linha(cmd: &[&str]) -> Valor {
    let r = comum::rodar(cmd, 10.0, None, Juntar::Sim);
    r.texto.trim().lines().next().filter(|_| r.codigo.is_some()).map_or(Valor::Nulo, |l| t(&corta(l, 200)))
}

fn versoes(ats: &[Atribuicao]) -> Valor {
    use std::os::unix::fs::MetadataExt;
    let mut fer: Vec<(String, Valor)> = Vec::new();
    for a in ats {
        if let Some(p) = &a.ferramenta {
            if !fer.iter().any(|(k, _)| k == p) {
                if let Ok(md) = fs::metadata(p) {
                    fer.push((p.clone(), o(vec![("tamanho", n(md.len() as f64)), ("mtime", n(md.mtime() as f64))])));
                }
            }
        }
    }
    let schemas = Valor::Obj(esquema::NOMES.iter().map(|nm| (nm.to_string(), t(&sha256::de_bytes(esquema::texto(nm).unwrap_or("").as_bytes()))))
        .collect());
    o(vec![("minivideo", t(VERSAO)), ("sistema", t(env!("CARGO_PKG_VERSION"))),
           ("plataforma", t(&format!("Linux-{}-{}", comum::kernel(), std::env::consts::ARCH))),
           ("ffmpeg", primeira_linha(&["ffmpeg", "-version"])),
           ("auto_editor", if comum::quem("auto-editor").is_some() { primeira_linha(&["auto-editor", "--version"]) } else { Valor::Nulo }),
           ("ferramentas", Valor::Obj(fer)), ("schemas_sha256", schemas)])
}

pub fn registro(pl: &PlanoEsp, saida: Option<&str>, resultado: Valor, cont: Option<Valor>) -> Valor {
    o(vec![("formato", t("minivideo-job/1")), ("job_id", t(&pl.job_id)), ("criado_em", t(&comum::agora_utc_iso())),
           ("pedido", t(&corta(&pl.pedido, 2000))), ("entrada", pl.entrada.clone().unwrap_or(Valor::Nulo)),
           ("saida", saida.map_or(Valor::Nulo, |x| t(&abspath(x)))), ("modo_orquestrador", t(&pl.modo)),
           ("llm", Valor::Lista(pl.llm.clone())), ("diretor", pl.diretor.clone()), ("editor", pl.editor.clone()),
           ("tarefas", Valor::Lista(pl.tarefas.iter().map(Tarefa::json).collect())), ("fiscal", pl.fiscal.clone()),
           ("continuista", cont.unwrap_or(Valor::Nulo)), ("limites", limites_json(&pl.limites)), ("versoes", versoes(&pl.atribuicoes)),
           ("dispositivos", Valor::Lista(pl.dispositivos.clone())), ("resultado", resultado)])
}

pub fn gravar_registro(raiz: &str, reg: &Valor, nome: &str) -> Result<String, String> {
    esquema::conferir("job", reg).map_err(erro_schema)?;
    let d = format!("{}/Jobs/{}", raiz, s(reg, "job_id"));
    fs::create_dir_all(&d).map_err(|e| format!("{}: {}", d, e))?;
    let p = format!("{}/{}", d, nome);
    fs::write(&p, reg.escrever_bonito()).map_err(|e| format!("{}: {}", p, e))?;
    Ok(p)
}

pub struct ResultadoEsp {
    pub status: String,
    pub erro: Option<String>,
    pub segundos: f64,
    pub registro: String,
    pub continuista: Option<Valor>,
    pub saida_sha256: Option<String>,
}

pub const SEM_ENTRADA: &str = "sem vídeo de entrada: selecione um vídeo para editar (só a geração de vídeo dispensa entrada)";

/// Toda cena começa gerando o vídeo (stable-diffusion.cpp): o plano não precisa de entrada.
pub fn so_geracao(tarefas: &[Tarefa]) -> bool {
    let mut cenas: Vec<&str> = tarefas.iter().map(|x| x.cena.as_str()).collect();
    cenas.dedup();
    !cenas.is_empty() && cenas.iter().all(|c| tarefas.iter().find(|x| x.cena == *c).map_or(false, |x| x.agente == "gerador"))
}

pub fn executar(pl: &PlanoEsp, saida: &str, raiz: &str, permitir_parcial: bool, guard: bool) -> Result<ResultadoEsp, Falha> {
    let t0 = std::time::Instant::now();
    if pl.entrada.is_none() && !so_geracao(&pl.tarefas) {
        return Err(Falha::Recusado(SEM_ENTRADA.into()));
    }
    if s(&pl.fiscal, "decisao") == "suspender" {
        let mut det = textos(&pl.fiscal, "motivos");
        for x in lista(&pl.fiscal, "tarefas") {
            det.extend(textos(x, "motivos"));
        }
        let reg = registro(pl, None, o(vec![("status", t("recusado")), ("motivo", t("Fiscal suspendeu")), ("detalhes", Valor::textos(det.clone()))]), None);
        gravar_registro(raiz, &reg, "job.json").map_err(Falha::Erro)?;
        return Err(Falha::Recusado(format!("Fiscal de hardware suspendeu a execução: {}", corta(&det.join("; "), 600))));
    }
    let rej = lista(&pl.editor, "rejeitados");
    if !rej.is_empty() && !permitir_parcial {
        let motivos: Vec<String> = rej.iter().map(|r| format!("{}/{}: {}", s(r, "cena"), s(r, "objetivo"), s(r, "motivo"))).collect();
        let reg = registro(pl, None, o(vec![("status", t("recusado")), ("motivo", t("plano parcial")), ("detalhes", Valor::textos(motivos.clone()))]), None);
        gravar_registro(raiz, &reg, "job.json").map_err(Falha::Erro)?;
        return Err(Falha::Recusado(format!("plano parcial (use --permitir-parcial): {}", corta(&motivos.join("; "), 600))));
    }
    let tarefas = aplicar_ajustes(&pl.tarefas, &pl.fiscal);
    let mut ex = Executor::novo(raiz, pl.atribuicoes.clone(), guard);
    ex.limites = pl.limites.clone();
    let cenas: Vec<String> = lista(&pl.diretor, "cenas").iter().map(|c| s(c, "id").to_string())
        .filter(|c| tarefas.iter().any(|x| &x.cena == c)).collect();
    let job_dir = format!("{}/Jobs/{}", raiz, pl.job_id);
    fs::create_dir_all(&job_dir).map_err(|e| Falha::Erro(format!("{}: {}", job_dir, e)))?;
    let mut trechos: Vec<(String, String)> = Vec::new();
    let mut etapas: Vec<Valor> = Vec::new();
    let mut artefatos: Vec<(String, String)> = Vec::new();
    let caminho = pl.entrada.as_ref().map_or(String::new(), |e| s(e, "caminho").to_string());
    let passo = (|| -> Result<Valor, String> {
        for cid in &cenas {
            let bruto = Valor::Lista(tarefas.iter().filter(|x| &x.cena == cid)
                .map(|x| o(vec![("agente", t(&x.agente)), ("params", x.json().get("params").cloned().unwrap_or_else(Valor::obj))])).collect());
            let steps = agentes::validar_etapas(&bruto)?;
            let destino = format!("{}/{}.mp4", job_dir, cid);
            let r = ex.executar(&Plano { pedido: pl.pedido.clone(), etapas: steps, avisos: vec![] }, &caminho, &destino,
                                Some(&format!("{}.{}", pl.job_id, cid)));
            etapas.push(o(vec![("cena", t(cid)), ("job", t(&r.job_id)), ("ok", Valor::Bool(r.ok)), ("erro", r.erro.clone().map_or(Valor::Nulo, Valor::Texto)),
                               ("etapas", Valor::Lista(r.etapas.iter().map(|(a, sd, sg)| o(vec![("agente", t(a)), ("saida", t(sd)), ("segundos", n(*sg))])).collect()))]));
            for (k, v) in &r.artefatos {
                artefatos.retain(|(x, _)| x != k);
                artefatos.push((k.clone(), v.clone()));
            }
            if !r.ok {
                return Err(format!("cena {}: {}", cid, r.erro.unwrap_or_default()));
            }
            trechos.push((cid.clone(), destino));
        }
        if trechos.len() > 1 {
            montar(&trechos.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(), saida, pl.editor.get("montagem").unwrap_or(&Valor::obj()), &pl.limites)?;
        } else if let Some((_, p)) = trechos.first() {
            fs::copy(p, saida).map_err(|e| format!("{}: {}", saida, e))?;
        } else {
            return Err("nenhuma cena para executar".into());
        }
        let reducoes: Vec<Valor> = lista(&pl.fiscal, "tarefas").iter().filter(|x| s(x, "decisao") == "reduzir").cloned().collect();
        avaliar(&trechos, Some(saida), &pl.diretor, pl.editor.get("montagem").unwrap_or(&Valor::obj()), &artefatos, &reducoes)
    })();
    let seg = arred(t0.elapsed().as_secs_f64(), 2);
    let art = Valor::Obj(artefatos.iter().map(|(k, v)| (k.clone(), t(v))).collect());
    let (resultado, cont, sha) = match passo {
        Ok(c) => {
            let sha = sha256::de_arquivo(saida).unwrap_or_default();
            (o(vec![("status", t("concluido")), ("saida_sha256", t(&sha)), ("etapas", Valor::Lista(etapas)), ("artefatos", art), ("segundos", n(seg))]),
             Some(c), Some(sha))
        }
        Err(e) => (o(vec![("status", t("falhou")), ("erro", t(&corta(&e, 1000))), ("etapas", Valor::Lista(etapas)), ("segundos", n(seg))]), None, None),
    };
    let ok = sha.is_some();
    let reg = registro(pl, if ok { Some(saida) } else { None }, resultado.clone(), cont.clone());
    let caminho_reg = gravar_registro(raiz, &reg, "job.json").map_err(Falha::Erro)?;
    Ok(ResultadoEsp { status: s(&resultado, "status").into(), erro: resultado.get("erro").and_then(Valor::texto).map(String::from),
                      segundos: seg, registro: caminho_reg, continuista: cont, saida_sha256: sha })
}

/// Reconstrói um plano gravado (sem LLM). `reproducao`: job novo na máquina atual, com o
/// Fiscal de agora; senão é o plano mostrado ao usuário (tecla T), executado como foi aprovado.
pub fn plano_de_registro(reg: &Valor, raiz: &str, reproducao: bool) -> Result<PlanoEsp, Falha> {
    esquema::conferir("job", reg).map_err(|e| Falha::Erro(e.to_string()))?;
    let d = validar_diretor(reg.get("diretor").cloned().unwrap_or(Valor::Nulo)).map_err(Falha::Erro)?;
    let e = validar_editor(reg.get("editor").cloned().unwrap_or(Valor::Nulo), &d).map_err(Falha::Erro)?;
    let ds = dispositivos::detectar();
    let ats = atribuicoes(raiz, &ds);
    let tarefas = compilar(&e).map_err(Falha::Erro)?;
    let entrada = reg.get("entrada").filter(|x| **x != Valor::Nulo).cloned();
    let ent = match entrada {
        None if so_geracao(&tarefas) => None,
        None => return Err(Falha::Recusado("entrada original não encontrada".into())),
        Some(ent) => {
            if !std::path::Path::new(s(&ent, "caminho")).exists() {
                return Err(Falha::Recusado("entrada original não encontrada".into()));
            }
            if sha256::de_arquivo(s(&ent, "caminho")).unwrap_or_default() != s(&ent, "sha256") {
                return Err(Falha::Recusado("a entrada mudou desde o job original (sha256 diferente)".into()));
            }
            Some(ent)
        }
    };
    let lim = limites_de(reg.get("limites").unwrap_or(&Valor::obj()));
    let job = s(reg, "job_id").to_string();
    let (job_id, fiscal, llm, modo) = if reproducao {
        let tm = comum::hora_local();
        (format!("{}-rep-{:02}{:02}{:02}", job, tm.hora, tm.min, tm.seg),
         fiscalizar(&tarefas, &ats, None, &format!("{}/Jobs", raiz), &lim, None).map_err(Falha::Erro)?,
         vec![o(vec![("papel", t("reproducao")), ("origem", t(&job))])], "regras".to_string())
    } else {
        (job, reg.get("fiscal").cloned().unwrap_or(Valor::Nulo), lista(reg, "llm").to_vec(), s(reg, "modo_orquestrador").to_string())
    };
    Ok(PlanoEsp { job_id, pedido: s(reg, "pedido").into(), modo, entrada: ent, diretor: d, editor: e, tarefas, fiscal, limites: lim,
                  llm, dispositivos: dispositivos_json(&ds), atribuicoes: ats })
}

/// Texto do plano dos quatro papéis (o mesmo da versão Python).
pub fn resumo(pl: &PlanoEsp, executar: bool) -> String {
    let (d, e, fi) = (&pl.diretor, &pl.editor, &pl.fiscal);
    let mut l = vec![format!("Job {} · orquestrador: {} (Diretor={}, Editor={})", pl.job_id, pl.modo, s(d, "origem"), s(e, "origem")),
                     String::new(), "DIRETOR — cenas e critérios".to_string()];
    for c in lista(d, "cenas") {
        let faixa = match (f(c, "inicio_s"), f(c, "fim_s")) {
            (Some(a), Some(b)) => format!("{:.2}–{:.2} s", a, b),
            _ => "vídeo inteiro".into(),
        };
        let objs = textos(c, "objetivos");
        l.push(format!("  {}: {} · objetivos: {}", s(c, "id"), faixa, if objs.is_empty() { "(nenhum)".into() } else { objs.join(", ") }));
    }
    for k in lista(d, "criterios") {
        l.push(format!("  critério {} [{}] {} = {} (±{})", s(k, "id"), s(k, "cena"), s(k, "tipo"), valor_py(k.get("alvo"), s(k, "tipo"), false),
                       agentes::num(f(k, "tolerancia").unwrap_or(0.0))));
    }
    l.extend(textos(d, "avisos").iter().map(|a| format!("  aviso: {}", a)));
    l.push(String::new());
    l.push("EDITOR — operações e motores cadastrados".into());
    for x in lista(e, "operacoes") {
        let ps = etapa_de_op(x).map(|et| et.params.iter().filter(|(k, _)| k != "prompt").map(|(k, v)| format!("{}={}", k, v.py()))
            .collect::<Vec<_>>().join(", ")).unwrap_or_default();
        l.push(format!("  {}: {:<14} motor={:<24} {}", s(x, "cena"), s(x, "agente"), s(x, "motor"), ps));
    }
    for r in lista(e, "rejeitados") {
        l.push(format!("  REJEITADO {}/{}: {}", s(r, "cena"), s(r, "objetivo"), s(r, "motivo")));
    }
    l.push(String::new());
    l.push(format!("FISCAL DE HARDWARE — decisão: {}", s(fi, "decisao").to_uppercase()));
    let rec = fi.get("recursos").cloned().unwrap_or_else(Valor::obj);
    let pf = |k: &str| f(&rec, k).map_or("None".to_string(), py_float);
    let gpu = rec.get("gpu").filter(|g| **g != Valor::Nulo).map_or("sem sensores".to_string(), |g| repr_texto(g.get("dispositivo")));
    l.push(format!("  RAM disponível: {} MiB · disco livre: {} MiB · estimativa de disco: {} MiB · GPU: {}", pf("ram_disponivel_mib"),
                   pf("disco_livre_mib"), pf("estimativa_disco_mib"), gpu));
    l.extend(textos(fi, "motivos").iter().map(|m| format!("  - {}", m)));
    for x in lista(fi, "tarefas") {
        let aj = x.get("ajustes").cloned().unwrap_or_else(Valor::obj);
        let extra = if aj == Valor::obj() { String::new() } else { format!(" ajustes={}", repr(&aj)) };
        let dev = x.get("dispositivo").and_then(Valor::texto).unwrap_or("None");
        l.push(format!("  [{}] {}/{} em {}{}", s(x, "decisao"), s(x, "cena"), s(x, "agente"), dev, extra));
        l.extend(textos(x, "motivos").iter().map(|m| format!("      - {}", m)));
    }
    for r in &pl.llm {
        if let Some(er) = r.get("erro").and_then(Valor::texto).filter(|x| !x.is_empty()) {
            l.push(format!("  LLM ({}): {}{}", r.get("papel").and_then(Valor::texto).unwrap_or("None"), er,
                           if r.get("fallback").is_some() { " → regras" } else { "" }));
        }
    }
    l.extend(["".to_string(), "CONTINUÍSTA — conferirá após a execução: fronteiras (visual/loudness/formato) e os critérios acima.".into(),
              String::new(), if executar { "Executando (confirmado)..." } else { "Nada foi executado." }.into()]);
    l.join("\n")
}

fn repr_texto(v: Option<&Valor>) -> String {
    match v {
        Some(Valor::Texto(x)) => x.clone(),
        Some(x) => repr(x),
        None => "sem sensores".into(),
    }
}

/// Texto depois da execução (veredito do Continuísta).
pub fn mostrar_resultado(r: &ResultadoEsp) -> (i32, String, String) {
    if r.status != "concluido" {
        return (1, "\n".into(), format!("Falhou: {}\nRegistro: {}\n", r.erro.clone().unwrap_or_else(|| "None".into()), r.registro));
    }
    let mut l = vec![String::new(), format!("Concluído em {} s · registro: {}", py_float(r.segundos), r.registro)];
    if let Some(c) = &r.continuista {
        l.push(format!("CONTINUÍSTA — veredito: {}", s(c, "veredito").to_uppercase()));
        for k in lista(c, "criterios") {
            l.push(format!("  {} {} {}: alvo {} · medido {}", if k.get("ok") == Some(&Valor::Bool(true)) { "ok " } else { "NÃO" }, s(k, "id"),
                           s(k, "tipo"), valor_py(k.get("alvo"), s(k, "tipo"), false), valor_py(k.get("medido"), s(k, "tipo"), true)));
        }
        for x in lista(c, "fronteiras") {
            let e = textos(x, "entre");
            let num = |k: &str| x.get(k).and_then(Valor::num).map_or("None".to_string(), py_float);
            l.push(format!("  fronteira {}→{}: visual={} loudness={} dB · {}", e.first().map_or("", |s| s.as_str()),
                           e.get(1).map_or("", |s| s.as_str()), num("diferenca_visual"), num("salto_loudness_db"),
                           if x.get("ok") == Some(&Valor::Bool(true)) { "ok" } else { "atenção" }));
        }
        l.extend(textos(c, "notas").iter().map(|nt| format!("  nota: {}", nt)));
    }
    (0, l.join("\n") + "\n", String::new())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn especialistas_geram_sem_entrada() {
        let _trava = executor::TRAVA_SD_CLI.lock().unwrap_or_else(|e| e.into_inner());
        if comum::quem("ffmpeg").is_none() {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("mv-esp-gera-{}", std::process::id())).to_string_lossy().into_owned();
        let _ = fs::remove_dir_all(&d);
        let raiz = comum::preparar_area(Some(&format!("{}/ws", d))).unwrap();
        let bin = format!("{}/bin", d);
        fs::create_dir_all(&bin).unwrap();
        fs::write(format!("{}/sd-cli", bin), "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) O=\"$2\";; esac; shift; done\n\
exec ffmpeg -v error -y -f lavfi -i testsrc2=size=64x36:rate=16 -frames:v 33 -c:v mjpeg \"$O\"\n").unwrap();
        fs::set_permissions(format!("{}/sd-cli", bin), fs::Permissions::from_mode(0o755)).unwrap();
        for p in ["difusao", "vae", "texto"] {
            fs::create_dir_all(format!("{}/Modelos/video/{}", raiz, p)).unwrap();
            fs::write(format!("{}/Modelos/video/{}/x.gguf", raiz, p), "x").unwrap();
        }
        // uma pasta na frente do PATH (os outros testes continuam achando o ffmpeg); devolvida no fim
        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{}", bin, path));
        let ds = vec![Dispositivo::novo("cpu", "cpu", "CPU", None, None),
                      Dispositivo::novo("amdgpu:card0", "vulkan-dgpu", "RX 580", Some(8192.0), Some("amdgpu"))];
        let pl = planejar("gere um vídeo de um barco no mar", None, "regras", &raiz, Some(ds.clone()), Some(None)).unwrap();
        assert!(pl.entrada.is_none() && so_geracao(&pl.tarefas), "{:?}", pl.tarefas.iter().map(|x| &x.agente).collect::<Vec<_>>());
        assert_eq!(pl.tarefas[0].motor, "stable-diffusion.cpp");
        // o plano gravado (o que a janela executa com E) volta sem pedir entrada
        let reg = registro(&pl, None, o(vec![("status", t("simulado"))]), None);
        let arq = gravar_registro(&raiz, &reg, "plano.json").unwrap();
        let lido = json::ler(&fs::read_to_string(&arq).unwrap()).unwrap();
        assert!(matches!(plano_de_registro(&lido, &raiz, false), Ok(p) if p.entrada.is_none()));
        let saida = format!("{}/barco.mp4", d);
        let r = executar(&pl, &saida, &raiz, false, false).unwrap_or_else(|_| panic!("recusado"));
        assert_eq!(r.status, "concluido", "{:?}", r.erro);
        assert!(executor::sondar(&saida).unwrap().duracao > 1.5);
        // pedido de edição sem entrada: recusado com a mensagem nova
        let pl = planejar("normalize o volume", None, "regras", &raiz, Some(ds), Some(None)).unwrap();
        assert!(matches!(executar(&pl, &saida, &raiz, false, false), Err(Falha::Recusado(m)) if m == SEM_ENTRADA));
        std::env::set_var("PATH", path);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn so_geracao_dispensa_entrada() {
        let tf = |c: &str, a: &str| Tarefa { cena: c.into(), agente: a.into(), motor: String::new(), params: vec![] };
        assert!(so_geracao(&[tf("c1", "gerador"), tf("c1", "exportador"), tf("c2", "gerador"), tf("c2", "exportador")]));
        assert!(!so_geracao(&[tf("c1", "gerador"), tf("c1", "exportador"), tf("c2", "audio"), tf("c2", "exportador")]));
        assert!(!so_geracao(&[tf("c1", "cortador"), tf("c1", "exportador")]));
        assert!(!so_geracao(&[]));
    }

    #[test]
    fn diretor_divide_cenas_e_cria_criterios() {
        let info = o(vec![("fps", n(12.0)), ("audio", Valor::Bool(true)), ("duracao", n(4.0))]);
        let d = diretor_regras("cena 1: 00:00:00 até 00:00:01.5 limpe o áudio; cena 2: 00:00:02 até 00:00:03.5 converta para 144p sem IA",
                               Some(&info)).unwrap();
        let cenas = lista(&d, "cenas");
        assert_eq!(cenas.len(), 2);
        assert_eq!(textos(&cenas[0], "objetivos"), ["cortar", "limpar_audio"]);
        assert_eq!(textos(&cenas[1], "objetivos"), ["cortar", "escalar"]);
        let tipos: Vec<&str> = lista(&d, "criterios").iter().map(|k| s(k, "tipo")).collect();
        assert_eq!(tipos, ["duracao_s", "loudness_lufs", "duracao_s", "altura", "audio_presente", "fronteira_suave"]);
        let d = diretor_regras("faça algo bonito", None).unwrap();
        assert!(textos(&d, "avisos")[0].contains("nenhuma operação"));
    }

    #[test]
    fn fiscal_reage_ao_nivel_da_gpu_e_nunca_aumenta_carga() {
        let gpu = Dispositivo::novo("gpu0", "vulkan-dgpu", "RX 580", Some(8192.0), Some("amdgpu"));
        let at = |id: &str| Atribuicao { agente: agentes::agente(id).unwrap(), dispositivo: Some(gpu.clone()),
                                          ferramenta: Some("/usr/bin/x".into()), disponivel: true, motivos: vec![] };
        let ats = vec![at("upscaler"), at("interpolador")];
        let tarefas = vec![
            Tarefa { cena: "c1".into(), agente: "upscaler".into(), motor: "realesrgan-ncnn-vulkan".into(),
                     params: vec![("altura".into(), Param::Int(1080))] },
            Tarefa { cena: "c1".into(), agente: "interpolador".into(), motor: "rife-ncnn-vulkan".into(),
                     params: vec![("fator".into(), Param::Int(4)), ("camera_lenta".into(), Param::Bool(false))] },
        ];
        let leitura = |nivel: &str, num: f64| Some(o(vec![("dispositivo", t("gpu0")), ("temp_edge_c", n(90.0)), ("vram_usada_mib", n(100.0)),
                                                         ("temp_cpu_c", Valor::Nulo), ("nivel", t(nivel)), ("nivel_num", n(num)),
                                                         ("motivos", Valor::textos(["quente"]))]));
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let mut lim = Limites::default();
        lim.disco_reserva_mib = 0.0;
        let f = fiscalizar(&tarefas, &ats, None, &dir, &lim, Some(leitura("REDUZIR", 2.0))).unwrap();
        assert_eq!(s(&f, "decisao"), "reduzir");
        let aj = aplicar_ajustes(&tarefas, &f);
        assert_eq!(aj[0].real("altura"), Some(720.0));
        assert_eq!(aj[1].real("fator"), Some(2.0));
        assert!(f.get("recursos").unwrap().get("gpu").unwrap().get("nivel_num").is_none());
        let f = fiscalizar(&tarefas, &ats, None, &dir, &lim, Some(leitura("PAUSAR", 3.0))).unwrap();
        assert_eq!(s(&f, "decisao"), "suspender");
        let f = fiscalizar(&tarefas, &ats, None, &dir, &lim, Some(None)).unwrap();
        assert!(textos(&lista(&f, "tarefas")[0], "motivos")[0].contains("sem leitura de sensores"));
        // ajuste nunca aumenta: alvo menor que o ajuste fica como está
        let menor = vec![Tarefa { params: vec![("altura".into(), Param::Int(480))], ..tarefas[0].clone() }];
        let f = fiscalizar(&menor, &ats, None, &dir, &lim, Some(leitura("REDUZIR", 2.0))).unwrap();
        assert_eq!(aplicar_ajustes(&menor, &f)[0].real("altura"), Some(480.0));
        // Vulkan por software: altura limitada a 480
        let sw = Dispositivo::novo("llvmpipe", "vulkan-sw", "llvmpipe", None, None);
        let ats_sw = vec![Atribuicao { dispositivo: Some(sw), ..at("upscaler") }];
        let f = fiscalizar(&tarefas[..1], &ats_sw, None, &dir, &lim, Some(None)).unwrap();
        assert_eq!(s(&f, "decisao"), "reduzir");
        assert_eq!(aplicar_ajustes(&tarefas[..1], &f)[0].real("altura"), Some(480.0));
    }

    #[test]
    fn matriz_e_validadores() {
        assert!(matriz_texto().lines().nth(2).unwrap().starts_with("ffmpeg "));
        let d = diretor_regras("corte 00:00:01 até 00:00:03 e coloque legendas", None).unwrap();
        let mut ruim = d.clone();
        if let Some(Valor::Lista(c)) = ruim.get("cenas").cloned().as_ref() {
            let mut c = c.clone();
            c[0].set("fim_s", n(0.5));
            ruim.set("cenas", Valor::Lista(c));
        }
        assert!(validar_diretor(ruim).unwrap_err().contains("fim deve ser maior"));
        let e = editor_regras(&d, &[]).unwrap();
        assert_eq!(lista(&e, "operacoes").len(), 0);
        assert!(lista(&e, "rejeitados").len() >= 2);
    }
}
