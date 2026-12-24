//! `minivideo-modelos`: catálogo, inventário, organização, verificação,
//! recomendação por hardware, calibração do llama.cpp e download pedido.
//!
//! Regra: NENHUM download automático. `instrucoes` só imprime o que o usuário
//! pode executar; `baixar` só baixa com `--confirmar` (ou B na tecla M), e
//! confere o sha256 publicado pelo Hugging Face antes de dar o nome final.

use crate::comum::{self, arred, Juntar};
use crate::dispositivos::{self, Dispositivo};
use crate::json::{self, Valor};
use crate::{rede, sha256};
use std::fs;

pub const CATALOGO: &str = include_str!("../dados/catalogo.json");
const EXTENSOES: [&str; 8] = [".gguf", ".bin", ".param", ".safetensors", ".onnx", ".pth", ".ckpt", ".pt"];
const CACHE: &str = ".inventario.json";
pub const HF: &str = "https://huggingface.co";
const RESERVA_MIB: f64 = 2048.0;

pub fn catalogo() -> Vec<Valor> {
    match json::ler(CATALOGO).ok().and_then(|c| c.get("modelos").cloned()) {
        Some(Valor::Lista(l)) => l,
        _ => vec![],
    }
}

fn s<'a>(v: &'a Valor, k: &str) -> &'a str {
    v.get(k).and_then(Valor::texto).unwrap_or("")
}

fn n(v: &Valor, k: &str) -> f64 {
    v.get(k).and_then(Valor::num).unwrap_or(0.0)
}

fn verdade(v: &Valor, k: &str) -> bool {
    matches!(v.get(k), Some(Valor::Bool(true)))
}

fn textos(v: &Valor, k: &str) -> Vec<String> {
    match v.get(k) {
        Some(Valor::Lista(l)) => l.iter().filter_map(Valor::texto).map(String::from).collect(),
        _ => vec![],
    }
}

fn obj(pares: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(pares.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn t(x: &str) -> Valor {
    Valor::Texto(x.to_string())
}

fn opt(x: Option<String>) -> Valor {
    x.map(Valor::Texto).unwrap_or(Valor::Nulo)
}

/// `fnmatch` com `*` e `?` (os padrões do catálogo), sensível a maiúsculas como no Linux.
pub fn casa(nome: &str, padrao: &str) -> bool {
    let (n, p): (Vec<char>, Vec<char>) = (nome.chars().collect(), padrao.chars().collect());
    let (mut i, mut j, mut estrela, mut marca) = (0usize, 0usize, None::<usize>, 0usize);
    while i < n.len() {
        if j < p.len() && (p[j] == '?' || p[j] == n[i]) {
            i += 1;
            j += 1;
        } else if j < p.len() && p[j] == '*' {
            estrela = Some(j);
            marca = i;
            j += 1;
        } else if let Some(e) = estrela {
            j = e + 1;
            marca += 1;
            i = marca;
        } else {
            return false;
        }
    }
    p[j..].iter().all(|c| *c == '*')
}

/// Formato pelos primeiros bytes (não confia só na extensão).
pub fn formato_por_cabecalho(caminho: &str) -> String {
    use std::io::Read;
    let mut cab = Vec::with_capacity(16);
    match fs::File::open(caminho) {
        Ok(f) => {
            if f.take(16).read_to_end(&mut cab).is_err() {
                return "ilegivel".into();
            }
        }
        Err(_) => return "ilegivel".into(),
    }
    if cab.len() < 8 {
        return "vazio".into();
    }
    if &cab[..4] == b"GGUF" {
        return "gguf".into();
    }
    if &cab[..4] == b"lmgg" || &cab[..4] == b"ggml" {
        return "ggml-whisper".into(); // 0x67676d6c em little-endian (whisper.cpp)
    }
    if cab.starts_with(b"7767517") {
        return "ncnn".into();
    }
    let tam = u64::from_le_bytes(cab[..8].try_into().unwrap_or([0; 8]));
    if (2..100_000_000).contains(&tam) && cab.get(8) == Some(&b'{') {
        return "safetensors".into();
    }
    if &cab[..2] == b"PK" {
        return "zip/pytorch".into();
    }
    if caminho.ends_with(".bin") && std::path::Path::new(&format!("{}.param", &caminho[..caminho.len() - 4])).exists() {
        return "ncnn".into(); // pesos .bin do ncnn não têm assinatura; o par .param identifica
    }
    "desconhecido".into()
}

pub fn identificar<'a>(nome: &str, fmt: &str, cat: &'a [Valor]) -> Option<&'a Valor> {
    cat.iter().find(|m| casa(nome, s(m, "arquivo")) && (fmt == s(m, "formato") || fmt == "desconhecido"))
}

#[derive(Debug, Clone)]
pub struct Item {
    pub caminho: String,
    pub relativo: String,
    pub tamanho_mib: f64,
    pub formato: String,
    pub modelo: Option<String>,
    pub destino_correto: Option<String>,
    pub problemas: Vec<String>,
}

impl Item {
    pub fn json(&self) -> Valor {
        obj(vec![
            ("caminho", t(&self.caminho)),
            ("relativo", t(&self.relativo)),
            ("tamanho_mib", Valor::Num(self.tamanho_mib)),
            ("formato", t(&self.formato)),
            ("modelo", opt(self.modelo.clone())),
            ("destino_correto", opt(self.destino_correto.clone())),
            ("problemas", Valor::textos(self.problemas.clone())),
        ])
    }
}

/// Normaliza "a/./b//c" e "a/x/../b" como os.path.normpath (para comparar caminhos relativos).
fn normal(p: &str) -> String {
    let mut partes: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if partes.last().map_or(true, |x| *x == "..") {
                    partes.push("..");
                } else {
                    partes.pop();
                }
            }
            x => partes.push(x),
        }
    }
    partes.join("/")
}

/// Arquivos de modelo em ordem estável (pastas ocultas ficam de fora), até `profundidade` níveis.
fn percorrer(base: &str, profundidade: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut pilha = vec![(base.trim_end_matches('/').to_string(), 0usize)];
    while let Some((atual, prof)) = pilha.pop() {
        let Ok(it) = fs::read_dir(&atual) else { continue };
        let mut arquivos = Vec::new();
        let mut pastas = Vec::new();
        for e in it.flatten() {
            let nome = e.file_name().to_string_lossy().into_owned();
            let dir = fs::metadata(e.path()).map_or(false, |m| m.is_dir());
            if dir {
                if !nome.starts_with('.') && prof < profundidade {
                    pastas.push(nome);
                }
            } else {
                arquivos.push(nome);
            }
        }
        arquivos.sort();
        pastas.sort();
        out.extend(arquivos.into_iter().map(|a| format!("{}/{}", atual, a)));
        pilha.extend(pastas.into_iter().rev().map(|p| (format!("{}/{}", atual, p), prof + 1)));
    }
    out
}

pub fn inventario(modelos_dir: &str) -> Vec<Item> {
    let cat = catalogo();
    let base = modelos_dir.trim_end_matches('/');
    let mut itens = Vec::new();
    for p in percorrer(base, 5) {
        let f = p.rsplit('/').next().unwrap_or(&p).to_string();
        let baixo = f.to_lowercase();
        if !EXTENSOES.iter().any(|e| baixo.ends_with(e)) {
            continue;
        }
        let rel = p[base.len() + 1..].to_string();
        let fmt = formato_por_cabecalho(&p);
        let tam = fs::metadata(&p).map_or(0.0, |m| m.len() as f64) / 1048576.0;
        let mut m = identificar(&f, &fmt, &cat);
        if m.is_none() && fmt == "ncnn" && f.ends_with(".bin") {
            m = identificar(&format!("{}.param", &f[..f.len() - 4]), "ncnn", &cat); // pesos do par .param/.bin
        }
        let mut problemas = Vec::new();
        if fmt == "vazio" {
            problemas.push("arquivo vazio ou truncado".to_string());
        }
        if f.ends_with(".gguf") && fmt != "gguf" {
            problemas.push(format!("extensão .gguf mas cabeçalho é '{}' (download incompleto?)", fmt));
        }
        if let Some(m) = m {
            let esperado = n(m, "tamanho_mib");
            if esperado > 0.0 && ["gguf", "ggml-whisper", "safetensors"].contains(&fmt.as_str()) && tam < 0.9 * esperado {
                problemas.push(format!("menor que o esperado (~{} MiB): download incompleto?", audit_num(m.get("tamanho_mib"))));
            }
        }
        let destino = m.map(|m| format!("{}/{}", s(m, "destino"), f));
        if let Some(d) = &destino {
            if normal(&rel) != normal(d) {
                problemas.push(format!("fora da pasta padrão: mover para Modelos/{}", d));
            }
        }
        itens.push(Item { caminho: p.clone(), relativo: rel, tamanho_mib: arred(tam, 2), formato: fmt,
                          modelo: m.map(|m| s(m, "id").to_string()), destino_correto: destino, problemas });
    }
    itens
}

/// Número que no Python é float (round(x, 2)): 155.0; nulo vira None.
fn flt(v: Option<&Valor>) -> String {
    v.and_then(Valor::num).map_or("None".into(), comum::py_float)
}

fn audit_num(v: Option<&Valor>) -> String {
    crate::audit::py(v)
}

/// Move modelos reconhecidos para Modelos/<destino>/. Sem `aplicar` só mostra.
pub fn organizar(modelos_dir: &str, aplicar: bool) -> Vec<Valor> {
    let mut acoes = Vec::new();
    for it in inventario(modelos_dir) {
        let Some(dest) = &it.destino_correto else { continue };
        if normal(&it.relativo) == normal(dest) {
            continue;
        }
        let alvo = format!("{}/{}", modelos_dir.trim_end_matches('/'), dest);
        let mut feito = false;
        let mut motivo = Valor::Nulo;
        if std::path::Path::new(&alvo).exists() {
            motivo = t("já existe um arquivo no destino; nada foi sobrescrito");
        } else if aplicar {
            if let Some(pai) = std::path::Path::new(&alvo).parent() {
                let _ = fs::create_dir_all(pai);
            }
            match fs::rename(&it.caminho, &alvo) {
                Ok(_) => feito = true,
                Err(e) => motivo = t(&format!("não foi possível mover: {}", e)),
            }
        }
        acoes.push(obj(vec![("de", t(&it.relativo)), ("para", t(dest)), ("feito", Valor::Bool(feito)), ("motivo", motivo)]));
    }
    acoes
}

/// sha256 de cada modelo, com cache por (tamanho, mtime) em Modelos/.inventario.json.
pub fn verificar(modelos_dir: &str) -> Vec<Valor> {
    use std::os::unix::fs::MetadataExt;
    let caminho_cache = format!("{}/{}", modelos_dir.trim_end_matches('/'), CACHE);
    let mut cache = comum::ler(&caminho_cache).and_then(|t| json::ler(&t).ok()).filter(|v| matches!(v, Valor::Obj(_)))
        .unwrap_or_else(Valor::obj);
    let mut out = Vec::new();
    for it in inventario(modelos_dir) {
        let Ok(m) = fs::metadata(&it.caminho) else { continue };
        let chave = format!("{}:{}", m.len(), m.mtime());
        let ent = cache.get(&it.relativo).cloned();
        let (digest, reusado) = match ent.filter(|e| s(e, "chave") == chave) {
            Some(e) => (s(&e, "sha256").to_string(), true),
            None => {
                let d = sha256::de_arquivo(&it.caminho).unwrap_or_default();
                cache.set(&it.relativo, obj(vec![("chave", t(&chave)), ("sha256", t(&d))]));
                (d, false)
            }
        };
        let mut v = it.json();
        v.set("sha256", t(&digest));
        v.set("hash_do_cache", Valor::Bool(reusado));
        out.push(v);
    }
    let _ = fs::write(&caminho_cache, cache.escrever_bonito());
    out
}

/// Modelos que cabem neste hardware, com justificativa.
pub fn recomendar(ds: &[Dispositivo], ram_mib: Option<f64>) -> Vec<Valor> {
    let cat = catalogo();
    let m = |id: &str| cat.iter().find(|x| s(x, "id") == id).cloned().unwrap_or_else(Valor::obj);
    let vk: Vec<&Dispositivo> = ds.iter().filter(|d| (d.tipo == "vulkan-dgpu" || d.tipo == "vulkan-apu") && d.usavel).collect();
    let cuda: Vec<&Dispositivo> = ds.iter().filter(|d| d.tipo == "cuda" && d.usavel).collect();
    let vram_vk = vk.iter().map(|d| d.vram_mib.unwrap_or(0.0)).fold(0.0, f64::max);
    let vram_cuda = cuda.iter().map(|d| d.vram_mib.unwrap_or(0.0)).fold(0.0, f64::max);
    let ram = ram_mib.unwrap_or(0.0);
    let mut rec: Vec<(Valor, String)> = Vec::new();
    if !vk.is_empty() && vram_vk >= 4000.0 {
        rec.push((m("whisper-small"), format!("GPU Vulkan com {} MiB: small roda rápido; medium se quiser mais precisão",
                                              vram_vk as i64)));
    } else if !vk.is_empty() || !cuda.is_empty() {
        rec.push((m("whisper-base"), "GPU com pouca VRAM: base".into()));
    } else {
        rec.push((m(if ram < 8000.0 { "whisper-base" } else { "whisper-small" }), "sem GPU: modelo leve na CPU".into()));
    }
    if (!vk.is_empty() && vram_vk >= 4000.0) || ram >= 8000.0 || !cuda.is_empty() {
        rec.push((m("qwen3-1.7b"), "Diretor/Editor por LLM: 1.7B cabe na RX 580 (quantização Q4_K_M ou Q8_0)".into()));
    } else {
        rec.push((m("qwen3-0.6b"), "pouca memória: 0.6B".into()));
    }
    for id in ["wan2.1-vace-1.3b", "editctrl-1.3b", "ltx-2.3", "wan2.2-ti2v-5b"] {
        let x = m(id);
        if vram_cuda >= n(&x, "vram_mib") {
            rec.push((x.clone(), format!("GPU CUDA com {} MiB atende o alvo de {} MiB (validar fisicamente)", vram_cuda as i64,
                                         n(&x, "vram_mib") as i64)));
        }
    }
    let mut out: Vec<Valor> = rec.into_iter().map(|(x, porque)| obj(vec![
        ("id", t(s(&x, "id"))), ("agente", t(s(&x, "agente"))), ("porque", t(&porque)), ("licenca", t(s(&x, "licenca"))),
        ("destino", t(&format!("Modelos/{}/", s(&x, "destino")))),
    ])).collect();
    let indisp: Vec<&str> = cat.iter().filter(|x| {
        let r = textos(x, "requer");
        r == ["cuda"] && vram_cuda < n(x, "vram_mib")
    }).map(|x| s(x, "id")).collect();
    if !indisp.is_empty() {
        out.push(obj(vec![("id", Valor::Nulo), ("agente", t("gerador/editor_generativo")),
                          ("porque", t(&format!("indisponíveis sem NVIDIA CUDA com VRAM suficiente: {}", indisp.join(", ")))),
                          ("licenca", Valor::Nulo), ("destino", Valor::Nulo)]));
    }
    out
}

pub fn instrucoes(id: &str) -> Result<String, String> {
    let cat = catalogo();
    let m = cat.iter().find(|x| s(x, "id") == id).ok_or_else(|| format!("'modelo desconhecido: {}'", id))?;
    let mut l = vec![
        format!("{} — agente {} · motor {} · requer {}", s(m, "id"), s(m, "agente"), s(m, "motor"), textos(m, "requer").join(", ")),
        format!("Licença: {}  (leia antes de baixar)", s(m, "licenca")),
        format!("Página oficial: {}", s(m, "pagina")),
        format!("Destino: Modelos/{}/", s(m, "destino")),
    ];
    let embutido = verdade(m, "embutido");
    if !s(m, "repo_hf").is_empty() && !embutido {
        l.push(format!("Pela interface: tecla M → B. No shell: minivideo-modelos baixar {} --confirmar", s(m, "id")));
    }
    if embutido {
        l.push("Já vem no ISO em /usr/share/minivideo/modelos/ — nada a baixar.".into());
    } else if !s(m, "url_arquivo").is_empty() {
        l.push("Ou manualmente:".into());
        l.push(format!("  mkdir -p \"$MINIVIDEO_HOME/Modelos/{}\"", s(m, "destino")));
        l.push(format!("  curl -L --fail -o \"$MINIVIDEO_HOME/Modelos/{}/{}\" \\", s(m, "destino"), s(m, "arquivo")));
        l.push(format!("       {}", s(m, "url_arquivo")));
        l.push("Depois: minivideo-modelos verificar (calcula e guarda o sha256).".into());
    } else {
        l.push(format!("Escolha o arquivo ({}) na página oficial e salve em Modelos/{}/.", s(m, "arquivo"), s(m, "destino")));
        l.push("Depois: minivideo-modelos organizar --aplicar && minivideo-modelos verificar".into());
    }
    if !s(m, "nota").is_empty() {
        l.push(format!("Nota: {}", s(m, "nota")));
    }
    Ok(l.join("\n"))
}

/// llama-bench (só quando o usuário pede): guarda a melhor combinação de threads e camadas na GPU.
pub fn calibrar(gguf: &str, bench: &str, saida: Option<&str>) -> Result<Valor, String> {
    let exe = comum::quem(bench).or_else(|| std::path::Path::new(bench).is_file().then(|| bench.to_string()))
        .ok_or("llama-bench não encontrado")?;
    if formato_por_cabecalho(gguf) != "gguf" {
        return Err(format!("{} não é um arquivo GGUF válido", gguf));
    }
    let cmd = [exe.as_str(), "-m", gguf, "-t", "4,6,8,10,12", "-ngl", "0,8,16,24,32,99", "-p", "256", "-n", "64", "-o", "json"];
    let t0 = std::time::Instant::now();
    let r = comum::rodar(&cmd, 1800.0, None, Juntar::Separados);
    if r.codigo != Some(0) {
        return Err(format!("llama-bench falhou: {}", comum::cauda(r.texto.trim(), 400)));
    }
    let ini = r.texto.find('[').unwrap_or(0);
    let fim = r.texto.rfind(']').map_or(r.texto.len(), |i| i + 1);
    let linhas = match json::ler(&r.texto[ini..fim]) {
        Ok(Valor::Lista(l)) => l,
        _ => return Err("llama-bench não retornou JSON".into()),
    };
    let geracao: Vec<&Valor> = linhas.iter().filter(|x| n(x, "n_gen") > 0.0 && n(x, "n_prompt") == 0.0).collect();
    let prompt: Vec<&Valor> = linhas.iter().filter(|x| n(x, "n_prompt") > 0.0 && n(x, "n_gen") == 0.0).collect();
    let mut melhor = *geracao.first().ok_or("llama-bench não retornou medições de geração")?;
    for g in &geracao {
        if n(g, "avg_ts") > n(melhor, "avg_ts") {
            melhor = g;
        }
    }
    let par = prompt.iter().find(|p| n(p, "n_threads") == n(melhor, "n_threads") && n(p, "n_gpu_layers") == n(melhor, "n_gpu_layers"));
    let abs = fs::canonicalize(gguf).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| gguf.to_string());
    let res = obj(vec![
        ("modelo", t(&abs)),
        ("comando", Valor::textos(cmd.iter().copied())),
        ("segundos", Valor::Num(arred(t0.elapsed().as_secs_f64(), 1))),
        ("melhor", obj(vec![
            ("threads", Valor::Num(n(melhor, "n_threads"))),
            ("ngl", Valor::Num(n(melhor, "n_gpu_layers"))),
            ("geracao_tok_s", Valor::Num(arred(n(melhor, "avg_ts"), 2))),
            ("prompt_tok_s", par.map_or(Valor::Nulo, |p| Valor::Num(arred(n(p, "avg_ts"), 2)))),
        ])),
        ("medicoes", Valor::Lista(linhas.iter().map(|x| obj(vec![
            ("threads", Valor::Num(n(x, "n_threads"))), ("ngl", Valor::Num(n(x, "n_gpu_layers"))),
            ("n_prompt", Valor::Num(n(x, "n_prompt"))), ("n_gen", Valor::Num(n(x, "n_gen"))),
            ("tok_s", Valor::Num(arred(n(x, "avg_ts"), 2))),
        ])).collect())),
    ]);
    if let Some(f) = saida {
        fs::write(f, res.escrever_bonito()).map_err(|e| format!("{}: {}", f, e))?;
    }
    Ok(res)
}

// ---------- download pedido pelo usuário ----------

pub fn host_hf() -> String {
    std::env::var("MINIVIDEO_HF_HOST").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| HF.into())
}

pub fn entrada(id: &str) -> Result<Valor, String> {
    let m = catalogo().into_iter().find(|x| s(x, "id") == id).ok_or_else(|| format!("modelo desconhecido: {}", id))?;
    if verdade(&m, "embutido") {
        return Err("já vem no ISO: nada a baixar".into());
    }
    if s(&m, "repo_hf").is_empty() {
        return Err(format!("modelo com vários arquivos ou só para CUDA: use 'minivideo-modelos instrucoes {}'", id));
    }
    Ok(m)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arquivo {
    pub nome: String,
    pub url: String,
    pub tamanho: Option<f64>,
    pub sha256: Option<String>,
}

/// Arquivo do repositório que casa com `arquivo` do catálogo (preferências na ordem; o menor).
pub fn escolher(m: &Valor, lista: &Valor, host: &str) -> Result<Arquivo, String> {
    let todos: &[Valor] = match lista {
        Valor::Lista(l) => l,
        _ => &[],
    };
    let nome = |e: &Valor| s(e, "path").rsplit('/').next().unwrap_or("").to_string();
    let mut cand: Vec<&Valor> = todos.iter().filter(|e| s(e, "type") == "file" && casa(&nome(e), s(m, "arquivo"))).collect();
    if cand.is_empty() {
        return Err(format!("nenhum arquivo {} em {}", s(m, "arquivo"), s(m, "repo_hf")));
    }
    for pref in textos(m, "preferir") {
        let achados: Vec<&Valor> = cand.iter().copied().filter(|e| s(e, "path").to_lowercase().contains(&pref.to_lowercase())).collect();
        if !achados.is_empty() {
            cand = achados;
            break;
        }
    }
    let tamanho = |e: &Valor| -> Option<f64> {
        e.get("lfs").and_then(|l| l.get("size")).and_then(Valor::num).filter(|x| *x > 0.0)
            .or_else(|| e.get("size").and_then(Valor::num).filter(|x| *x > 0.0))
    };
    cand.sort_by(|a, b| tamanho(a).unwrap_or(0.0).partial_cmp(&tamanho(b).unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    let e = cand[0];
    let sha = e.get("lfs").and_then(|l| l.get("oid")).and_then(Valor::texto).map(String::from);
    Ok(Arquivo { nome: nome(e), url: format!("{}/{}/resolve/main/{}", host, s(m, "repo_hf"), s(e, "path")),
                 tamanho: tamanho(e), sha256: sha })
}

pub fn consultar(id: &str) -> Result<Arquivo, String> {
    let m = entrada(id)?;
    let host = host_hf();
    let lista = rede::json(&format!("{}/api/models/{}/tree/main", host, s(&m, "repo_hf")), 60.0)?;
    escolher(&m, &lista, &host)
}

/// Baixa, confere e instala em Modelos/<destino>/. Devolve o caminho final.
pub fn baixar(modelos_dir: &str, id: &str, arq: &Arquivo, aceitar_sem_hash: bool) -> Result<String, String> {
    let m = entrada(id)?;
    let destino_dir = format!("{}/{}", modelos_dir.trim_end_matches('/'), s(&m, "destino"));
    let final_ = format!("{}/{}", destino_dir, arq.nome.rsplit('/').next().unwrap_or(&arq.nome));
    if std::path::Path::new(&final_).exists() {
        return Err(format!("já existe: {}", final_));
    }
    if arq.sha256.is_none() && !aceitar_sem_hash {
        return Err("o Hugging Face não informou sha256 deste arquivo; confirme para baixar mesmo assim".into());
    }
    fs::create_dir_all(&destino_dir).map_err(|e| format!("{}: {}", destino_dir, e))?;
    let tam_mib = arq.tamanho.unwrap_or(0.0) / 1048576.0;
    let livre = comum::uso_do_disco(&destino_dir).map_or(f64::MAX, |(l, _)| l as f64 / 1048576.0);
    if tam_mib > 0.0 && livre - tam_mib < RESERVA_MIB {
        return Err(format!("espaço insuficiente: {:.0} MiB livres, o arquivo tem {:.0} MiB (reserva de {} MiB)", livre,
                           tam_mib, RESERVA_MIB as i64));
    }
    let limite = if tam_mib > 0.0 { (tam_mib * 1.05) as u64 + 16 } else { 8192 };
    let temp = format!("{}.baixando", final_);
    let sha = rede::baixar(&arq.url, &temp, limite, 6.0 * 3600.0)?;
    if let Some(esperado) = &arq.sha256 {
        if &sha != esperado {
            let _ = fs::remove_file(&temp);
            return Err(format!("sha256 não confere (esperado {}…, obtido {}…)", &esperado[..16.min(esperado.len())], &sha[..16]));
        }
    }
    fs::rename(&temp, &final_).map_err(|e| format!("{}: {}", final_, e))?;
    Ok(final_)
}

// ---------- CLI ----------

fn presentes(raiz: &str) -> Vec<String> {
    let mut p: Vec<String> = inventario(&format!("{}/Modelos", raiz)).into_iter().filter_map(|i| i.modelo).collect();
    if std::path::Path::new(comum::MODELOS_DO_SISTEMA).is_dir() {
        p.extend(inventario(comum::MODELOS_DO_SISTEMA).into_iter().filter_map(|i| i.modelo));
    }
    p
}

/// Texto da tecla M da janela (o mesmo da versão Python).
pub fn painel(raiz: &str) -> String {
    let mut l = vec!["Recomendados para esta máquina:".to_string()];
    for r in recomendar(&dispositivos::detectar(), dispositivos::ram_disponivel_mib()) {
        let id = r.get("id").and_then(Valor::texto).unwrap_or("(indisponível)");
        l.push(format!("  - {}: {}", id, s(&r, "porque")));
    }
    l.push(String::new());
    l.push("Em Modelos/:".into());
    let itens = inventario(&format!("{}/Modelos", raiz));
    for it in &itens {
        l.push(format!("  {} ({:.1} MiB, {}, {})", it.relativo, it.tamanho_mib, it.formato,
                       it.modelo.as_deref().unwrap_or("desconhecido")));
        l.extend(it.problemas.iter().map(|p| format!("      - {}", p)));
    }
    if itens.is_empty() {
        l.push("  (vazio)".into());
    }
    l.push(String::new());
    l.push("Catálogo (B baixa os marcados com *, com sha256 conferido; nada é baixado sozinho):".into());
    for m in catalogo() {
        let marca = if !s(&m, "repo_hf").is_empty() && !verdade(&m, "embutido") { "*" } else { " " };
        l.push(format!(" {}{:<18} {:<18} requer {} · {}", marca, s(&m, "id"), s(&m, "agente"), textos(&m, "requer").join("/"),
                       s(&m, "licenca")));
    }
    l.join("\n")
}

pub fn baixaveis() -> Vec<String> {
    catalogo().iter().filter(|m| !s(m, "repo_hf").is_empty() && !verdade(m, "embutido")).map(|m| s(m, "id").to_string()).collect()
}

const USO: &str = "uso: minivideo-modelos [-h] [--workspace WORKSPACE] \
{catalogo,inventario,organizar,verificar,recomendar,instrucoes,baixar,calibrar,painel} ...";

fn erro(msg: &str) -> i32 {
    eprintln!("{}\nminivideo-modelos: erro: {}", USO, msg);
    2
}

pub fn main(args: Vec<String>) -> i32 {
    let mut ws: Option<String> = None;
    let mut pos: Vec<String> = Vec::new();
    let (mut json_, mut aplicar, mut confirmar, mut sem_hash) = (false, false, false, false);
    let (mut bench, mut saida) = ("llama-bench".to_string(), None::<String>);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let valor = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match a.as_str() {
            "-h" | "--help" => {
                println!("{}\n\nCatálogo, organização, verificação e download (só quando pedido) de modelos.\n\n\
                          comandos:\n  catalogo [--json]       modelos conhecidos, requisitos, licença e se estão instalados\n  \
                          inventario [--json]     o que há em Modelos/ (formato pelo cabeçalho do arquivo)\n  \
                          organizar [--aplicar]   move modelos reconhecidos para as pastas padrão\n  \
                          verificar               sha256 de cada modelo (com cache)\n  \
                          recomendar              modelos que cabem neste hardware\n  \
                          instrucoes MODELO       como obter um modelo manualmente\n  \
                          baixar MODELO [--confirmar] [--aceitar-sem-hash]  baixa do Hugging Face com sha256 conferido\n  \
                          calibrar MODELO.gguf [--llama-bench B] [--saida F]  melhores threads e camadas na GPU", USO);
                return 0;
            }
            "--workspace" => match valor(&mut i) {
                Some(v) => ws = Some(v),
                None => return erro("--workspace precisa de uma pasta"),
            },
            "--json" => json_ = true,
            "--aplicar" => aplicar = true,
            "--confirmar" => confirmar = true,
            "--aceitar-sem-hash" => sem_hash = true,
            "--llama-bench" => match valor(&mut i) {
                Some(v) => bench = v,
                None => return erro("--llama-bench precisa de um caminho"),
            },
            "--saida" => match valor(&mut i) {
                Some(v) => saida = Some(v),
                None => return erro("--saida precisa de um arquivo"),
            },
            x if x.starts_with("--workspace=") => ws = Some(x["--workspace=".len()..].into()),
            x if x.starts_with('-') => return erro(&format!("opção desconhecida: {}", x)),
            _ => pos.push(a),
        }
        i += 1;
    }
    let Some(cmd) = pos.first().cloned() else { return erro("falta o comando") };
    let arg1 = pos.get(1).cloned();
    let precisa = |nome: &str| -> Result<String, i32> { arg1.clone().ok_or_else(|| erro(&format!("{} precisa do modelo", nome))) };
    let raiz = || comum::preparar_area(ws.as_deref()).unwrap_or_else(|_| ws.clone().unwrap_or_else(comum::raiz_padrao));
    match cmd.as_str() {
        "catalogo" => {
            let p = presentes(&raiz());
            if json_ {
                let l: Vec<Valor> = catalogo().into_iter().map(|mut m| {
                    let inst = p.iter().any(|x| x == s(&m, "id"));
                    m.set("instalado", Valor::Bool(inst));
                    m
                }).collect();
                println!("{}", Valor::Lista(l).escrever_bonito());
                return 0;
            }
            println!("{:<18} {:<18} {:<18} {:>7}  {:<11} licença", "modelo", "agente", "requer", "VRAM", "estado");
            for m in catalogo() {
                let estado = if p.iter().any(|x| x == s(&m, "id")) { "instalado" } else if verdade(&m, "embutido") { "embutido" } else { "ausente" };
                println!("{:<18} {:<18} {:<18} {:>5} M  {:<11} {}", s(&m, "id"), s(&m, "agente"), textos(&m, "requer").join("/"),
                         n(&m, "vram_mib") as i64, estado, s(&m, "licenca"));
            }
            0
        }
        "inventario" => {
            let r = raiz();
            let itens = inventario(&format!("{}/Modelos", r));
            if json_ {
                println!("{}", Valor::Lista(itens.iter().map(Item::json).collect()).escrever_bonito());
                return 0;
            }
            if itens.is_empty() {
                println!("Nenhum modelo em {}/Modelos.", r);
            }
            for it in &itens {
                println!("{:<50} {:>9.1} MiB  {:<13} {}", it.relativo, it.tamanho_mib, it.formato,
                         it.modelo.as_deref().unwrap_or("desconhecido"));
                for p in &it.problemas {
                    println!("    - {}", p);
                }
            }
            0
        }
        "organizar" => {
            let acoes = organizar(&format!("{}/Modelos", raiz()), aplicar);
            if acoes.is_empty() {
                println!("Tudo já está nas pastas padrão.");
            }
            for a in &acoes {
                let estado = if verdade(a, "feito") {
                    "movido".to_string()
                } else {
                    a.get("motivo").and_then(Valor::texto).unwrap_or("seria movido (use --aplicar)").to_string()
                };
                println!("{} -> {}: {}", s(a, "de"), s(a, "para"), estado);
            }
            0
        }
        "verificar" => {
            for r in verificar(&format!("{}/Modelos", raiz())) {
                let origem = if verdade(&r, "hash_do_cache") { "cache" } else { "calculado" };
                println!("{:<50} {}… ({})", s(&r, "relativo"), &s(&r, "sha256")[..16.min(s(&r, "sha256").len())], origem);
                for p in textos(&r, "problemas") {
                    println!("    - {}", p);
                }
            }
            0
        }
        "recomendar" => {
            for r in recomendar(&dispositivos::detectar(), dispositivos::ram_disponivel_mib()) {
                match r.get("id").and_then(Valor::texto) {
                    Some(id) => println!("- {} [{}]: {}\n    destino: {} · licença: {}", id, s(&r, "agente"), s(&r, "porque"),
                                         s(&r, "destino"), s(&r, "licenca")),
                    None => println!("- (indisponível) [{}]: {}", s(&r, "agente"), s(&r, "porque")),
                }
            }
            println!("\nPara instalar: minivideo-modelos instrucoes <modelo>  (nada é baixado automaticamente)");
            0
        }
        "instrucoes" => {
            let id = match precisa("instrucoes") { Ok(x) => x, Err(c) => return c };
            match instrucoes(&id) {
                Ok(t) => {
                    println!("{}", t);
                    0
                }
                Err(e) => {
                    eprintln!("{}", e);
                    2
                }
            }
        }
        "painel" => {
            println!("{}", painel(&raiz()));
            0
        }
        "baixar" => {
            let id = match precisa("baixar") { Ok(x) => x, Err(c) => return c };
            let r = raiz();
            let arq = match consultar(&id) {
                Ok(a) => a,
                Err(e) => {
                    eprintln!("recusado: {}", e);
                    return 2;
                }
            };
            let tam = arq.tamanho.map_or("tamanho desconhecido".to_string(), |t| format!("{:.0} MiB", t / 1048576.0));
            println!("{} ({}) · sha256 {}\n  {}", arq.nome, tam, arq.sha256.as_deref().unwrap_or("NÃO publicado"), arq.url);
            if !confirmar {
                println!("Nada foi baixado. Use --confirmar para baixar.");
                return 0;
            }
            match baixar(&format!("{}/Modelos", r), &id, &arq, sem_hash) {
                Ok(f) => {
                    println!("Baixado e conferido: {}", f);
                    0
                }
                Err(e) => {
                    eprintln!("recusado: {}", e);
                    2
                }
            }
        }
        "calibrar" => {
            let gguf = match precisa("calibrar") { Ok(x) => x, Err(c) => return c };
            let destino = saida.unwrap_or_else(|| format!("{}/Modelos/llm/calibracao.json", raiz()));
            if let Some(p) = std::path::Path::new(&destino).parent() {
                let _ = fs::create_dir_all(p);
            }
            match calibrar(&gguf, &bench, Some(&destino)) {
                Ok(r) => {
                    let b = r.get("melhor").cloned().unwrap_or_else(Valor::obj);
                    println!("Melhor: -t {} -ngl {} → geração {} tok/s, prompt {} tok/s ({} s). Salvo em {}",
                             crate::audit::py(b.get("threads")), crate::audit::py(b.get("ngl")), flt(b.get("geracao_tok_s")),
                             flt(b.get("prompt_tok_s")), comum::py_float(n(&r, "segundos")), destino);
                    0
                }
                Err(e) => {
                    eprintln!("Calibração falhou: {}", e);
                    1
                }
            }
        }
        outro => erro(&format!("comando inválido: {}", outro)),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn pasta(nome: &str) -> String {
        let d = std::env::temp_dir().join(format!("mv-modelos-{}-{}", nome, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.to_string_lossy().into_owned()
    }

    fn w(p: &str, dados: &[u8]) -> String {
        fs::create_dir_all(std::path::Path::new(p).parent().unwrap()).unwrap();
        fs::write(p, dados).unwrap();
        p.to_string()
    }

    #[test]
    fn padroes_e_catalogo_embutido() {
        assert!(casa("Qwen3-1.7B-Q8_0.gguf", "Qwen3-1.7B*.gguf"));
        assert!(!casa("qwen3-1.7b-q8_0.gguf", "Qwen3-1.7B*.gguf"));
        assert!(casa("realesr-animevideov3-x2.param", "realesr*.param"));
        assert!(casa("a.safetensors", "*.safetensors") && !casa("a.safetensors.part", "*.safetensors"));
        assert!(casa("ab", "a?") && !casa("abc", "a?"));
        assert_eq!(catalogo().len(), 11);
    }

    #[test]
    fn cabecalhos() {
        let d = pasta("cab");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/a.gguf", d), &[b"GGUF".as_slice(), &[0; 20]].concat())), "gguf");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/b.bin", d), &[b"lmgg".as_slice(), &[0; 20]].concat())), "ggml-whisper");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/c.param", d), b"7767517\n1 2\n")), "ncnn");
        let mut st = 10u64.to_le_bytes().to_vec();
        st.extend_from_slice(b"{\"a\":1}   ");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/d.safetensors", d), &st)), "safetensors");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/e.gguf", d), b"<html>404</html>")), "desconhecido");
        assert_eq!(formato_por_cabecalho(&w(&format!("{}/f.bin", d), b"ab")), "vazio");
    }

    #[test]
    fn inventario_aponta_problemas_e_organiza() {
        let m = format!("{}/Modelos", pasta("inv"));
        w(&format!("{}/downloads/Qwen3-1.7B-Q8_0.gguf", m), &[b"GGUF".as_slice(), &[0; 64]].concat());
        w(&format!("{}/ggml-small.bin", m), &[b"lmgg".as_slice(), &[0; 1024]].concat());
        w(&format!("{}/llm/quebrado.gguf", m), b"<!DOCTYPE html>");
        let itens = inventario(&m);
        let i = |r: &str| itens.iter().find(|x| x.relativo == r).unwrap().clone();
        assert_eq!(i("downloads/Qwen3-1.7B-Q8_0.gguf").modelo.as_deref(), Some("qwen3-1.7b"));
        assert!(i("downloads/Qwen3-1.7B-Q8_0.gguf").problemas.iter().any(|p| p.contains("fora da pasta padrão")));
        assert!(i("ggml-small.bin").problemas.iter().any(|p| p.contains("incompleto")));
        assert!(i("llm/quebrado.gguf").problemas.iter().any(|p| p.contains("cabeçalho")));
        let previa = organizar(&m, false);
        assert!(previa.iter().all(|a| !verdade(a, "feito")) && std::path::Path::new(&format!("{}/ggml-small.bin", m)).exists());
        let feito = organizar(&m, true);
        let mut para: Vec<&str> = feito.iter().filter(|a| verdade(a, "feito")).map(|a| s(a, "para")).collect();
        para.sort();
        assert_eq!(para, ["llm/Qwen3-1.7B-Q8_0.gguf", "whisper/ggml-small.bin"]);
        w(&format!("{}/outro/ggml-small.bin", m), &[b"lmgg".as_slice(), &[0; 10]].concat());
        let conflito = organizar(&m, true);
        assert!(!verdade(&conflito[0], "feito") && s(&conflito[0], "motivo").contains("sobrescrito"));
    }

    #[test]
    fn verificar_usa_cache() {
        let m = format!("{}/Modelos", pasta("ver"));
        w(&format!("{}/llm/Qwen3-0.6B-Q8_0.gguf", m), &[b"GGUF".as_slice(), &[b'x'; 100]].concat());
        let (r1, r2) = (verificar(&m), verificar(&m));
        assert_eq!(s(&r1[0], "sha256"), s(&r2[0], "sha256"));
        assert!(!verdade(&r1[0], "hash_do_cache") && verdade(&r2[0], "hash_do_cache"));
        assert_eq!(s(&r1[0], "sha256"), sha256::de_bytes(&[b"GGUF".as_slice(), &[b'x'; 100]].concat()));
    }

    #[test]
    fn recomenda_pelo_hardware() {
        let rx580 = vec![Dispositivo::novo("cpu", "cpu", "Xeon", None, None),
                         Dispositivo::novo("amdgpu:card0", "vulkan-dgpu", "RX 580", Some(8192.0), Some("amdgpu"))];
        let ids = |r: Vec<Valor>| r.iter().map(|x| x.get("id").and_then(Valor::texto).map(String::from)).collect::<Vec<_>>();
        let a = ids(recomendar(&rx580, Some(12000.0)));
        assert_eq!(a[..2], [Some("whisper-small".into()), Some("qwen3-1.7b".into())]);
        assert!(a.contains(&None));
        let fraco = vec![Dispositivo::novo("cpu", "cpu", "CPU", None, None)];
        assert_eq!(ids(recomendar(&fraco, Some(4000.0)))[..2], [Some("whisper-base".into()), Some("qwen3-0.6b".into())]);
        let mut cuda16 = rx580.clone();
        cuda16.push(Dispositivo::novo("nvidia:0", "cuda", "RTX", Some(16376.0), Some("nvidia")));
        let c = ids(recomendar(&cuda16, Some(32000.0)));
        assert!(c.contains(&Some("wan2.1-vace-1.3b".into())) && c.contains(&Some("editctrl-1.3b".into())));
        assert!(!c.contains(&Some("wan2.2-ti2v-5b".into())));
    }

    #[test]
    fn instrucoes_nunca_baixam() {
        let w = instrucoes("whisper-small").unwrap();
        assert!(w.contains("curl -L --fail") && w.contains("tecla M → B"));
        let q = instrucoes("qwen3-1.7b").unwrap();
        assert!(!q.contains("curl") && q.contains("baixar qwen3-1.7b --confirmar"));
        assert!(instrucoes("rife-v4.6").unwrap().contains("Já vem no ISO"));
        assert!(instrucoes("inexistente").is_err());
    }

    #[test]
    fn escolhe_pela_lista_e_preferencia() {
        let m = entrada("qwen3-1.7b").unwrap();
        let lista = json::ler(r#"[{"type": "file", "path": "README.md", "size": 10},
            {"type": "file", "path": "Qwen3-1.7B-Q8_0.gguf", "size": 1, "lfs": {"oid": "aa", "size": 600}},
            {"type": "file", "path": "Qwen3-1.7B-Q4_K_M.gguf", "size": 1, "lfs": {"oid": "bb", "size": 300}}]"#).unwrap();
        let a = escolher(&m, &lista, "https://hf").unwrap();
        assert_eq!(a, Arquivo { nome: "Qwen3-1.7B-Q4_K_M.gguf".into(), url: "https://hf/Qwen/Qwen3-1.7B-GGUF/resolve/main/Qwen3-1.7B-Q4_K_M.gguf".into(),
                                tamanho: Some(300.0), sha256: Some("bb".into()) });
        assert!(entrada("wan2.2-ti2v-5b").unwrap_err().contains("CUDA"));
        assert!(entrada("rife-v4.6").unwrap_err().contains("já vem no ISO"));
    }

    #[test]
    fn calibra_com_llama_bench_falso() {
        let d = pasta("cal");
        let gguf = w(&format!("{}/m.gguf", d), &[b"GGUF".as_slice(), &[0; 32]].concat());
        let mut linhas = Vec::new();
        for t in [6, 12] {
            for ngl in [0, 99] {
                linhas.push(format!(r#"{{"n_threads": {t}, "n_gpu_layers": {ngl}, "n_prompt": 256, "n_gen": 0, "avg_ts": {}}}"#,
                                    50.0 + ngl as f64 + t as f64));
                linhas.push(format!(r#"{{"n_threads": {t}, "n_gpu_layers": {ngl}, "n_prompt": 0, "n_gen": 64, "avg_ts": {}}}"#,
                                    5.0 + ngl as f64 / 10.0 + if t == 6 { 1.0 } else { 0.0 }));
            }
        }
        let bench = format!("{}/llama-bench", d);
        w(&bench, format!("#!/bin/sh\ncat <<'EOF'\n[{}]\nEOF\n", linhas.join(",")).as_bytes());
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bench, fs::Permissions::from_mode(0o755)).unwrap();
        let r = calibrar(&gguf, &bench, Some(&format!("{}/cal.json", d))).unwrap();
        let m = r.get("melhor").unwrap();
        assert_eq!((n(m, "threads"), n(m, "ngl"), n(m, "geracao_tok_s"), n(m, "prompt_tok_s")), (6.0, 99.0, 15.9, 155.0));
        let x = w(&format!("{}/x.gguf", d), b"nao gguf!!");
        assert!(calibrar(&x, &bench, None).is_err());
    }
}
