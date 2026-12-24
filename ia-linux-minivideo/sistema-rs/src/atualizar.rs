//! `minivideo-atualizar`: índice de atualizações, instalação atômica e reversão de ferramentas.
//!
//! - Forjas (só leitura): GitHub, GitLab, Gitea/Forgejo/Codeberg e Hugging Face, pelo `curl`,
//!   só HTTPS, com ETag (sem mudança, o servidor responde 304 e não gasta o limite da API).
//! - Índice (o "apt update"): consulta as fontes em paralelo e grava
//!   `Ferramentas/_atualizacoes/indice.json`. Nada é baixado nem instalado ali.
//! - Instalação (cada passo pode recusar): requisitos (glibc, Vulkan); download com limite;
//!   sha256 conferido (sem hash publicado, só com confirmação); extração segura numa pasta
//!   nova `Ferramentas/<id>/<versão>`; teste do binário (SIGILL = instrução que a CPU não tem);
//!   troca atômica do link `atual` (rename(2)). `reverter` aponta o link de volta.
//! - ISO novo: vai para `Saidas/`, conferido pelo SHA256SUMS com assinatura Ed25519
//!   (openssl). O sistema em uso não muda.

use crate::comum::{self, Juntar};
use crate::esquema::repr;
use crate::json::{self, Valor};
use crate::regex::Regex;
use crate::rede;
use crate::zip;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

pub const FONTES: &str = include_str!("../dados/fontes.json");
pub const RELEASE: &str = "/etc/minivideo-release";
pub const CHAVE_PUBLICA: &str = "/usr/share/minivideo/chave-publica.pem";
const LIMITE_MIB: u64 = 1024;
const MANTER_VERSOES: usize = 2;

fn o(p: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(p.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn t(x: &str) -> Valor {
    Valor::Texto(x.to_string())
}

fn s<'a>(v: &'a Valor, k: &str) -> &'a str {
    v.get(k).and_then(Valor::texto).unwrap_or("")
}

fn opt(x: Option<String>) -> Valor {
    x.map_or(Valor::Nulo, Valor::Texto)
}

fn lista(v: &Valor) -> &[Valor] {
    match v {
        Valor::Lista(l) => l,
        _ => &[],
    }
}

// ---------------- forjas ----------------

#[derive(Debug, Clone)]
pub struct Arquivo {
    pub nome: String,
    pub url: String,
    pub tamanho: Option<f64>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Lancamento {
    pub versao: String,
    pub data: String,
    pub pagina: String,
    pub notas: String,
    pub arquivos: Vec<Arquivo>,
}

/// HTTP só leitura com ETag por URL (compartilhado entre as consultas em paralelo).
pub struct Cliente {
    pub limite_s: f64,
    pub etags: Mutex<Valor>,
    pub respostas_304: AtomicUsize,
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

impl Cliente {
    pub fn novo(limite_s: f64) -> Cliente {
        Cliente { limite_s, etags: Mutex::new(Valor::obj()), respostas_304: AtomicUsize::new(0) }
    }

    pub fn carregar_etags(&self, caminho: &str) {
        let v = fs::read_to_string(caminho).ok().and_then(|x| json::ler(&x).ok()).filter(|v| matches!(v, Valor::Obj(_)));
        *self.etags.lock().unwrap() = v.unwrap_or_else(Valor::obj);
    }

    pub fn salvar_etags(&self, caminho: &str) {
        let tmp = format!("{}.tmp", caminho);
        if fs::write(&tmp, self.etags.lock().unwrap().escrever()).is_ok() {
            let _ = fs::rename(&tmp, caminho);
        }
    }

    /// GET: (código HTTP, motivo, ETag, corpo). Token opcional só para api.github.com
    /// (curl não repassa o cabeçalho a outro host num redirecionamento).
    fn get(&self, url: &str, cabecalhos: &[String], limite_b: u64) -> Result<(u32, String, Option<String>, Vec<u8>), String> {
        rede::conferir_url(url)?;
        let hdr = std::env::temp_dir().join(format!("minivideo-atualizar-{}-{}.h", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
        let hdr_s = hdr.to_string_lossy().into_owned();
        let mut cmd = rede::base(url, self.limite_s);
        cmd.retain(|x| x != "--fail");
        cmd.extend(["-H".into(), "Accept: application/json".into(), "-D".into(), hdr_s.clone(), "--max-filesize".into(),
                    limite_b.to_string(), "-w".into(), "\n%{http_code}".into()]);
        for c in cabecalhos {
            cmd.extend(["-H".into(), c.clone()]);
        }
        let token = std::env::var("MINIVIDEO_GITHUB_TOKEN").ok().filter(|x| !x.is_empty())
            .filter(|_| url.starts_with("https://api.github.com/"));
        let config = token.map(|tk| format!("header = \"Authorization: Bearer {}\"\n", tk.replace('"', "")));
        if config.is_some() {
            cmd.extend(["-K".into(), "-".into()]);
        }
        cmd.push(url.into());
        let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
        let saida = executar_bytes(&refs, self.limite_s + 5.0, config.as_deref().map(str::as_bytes));
        let cab = fs::read_to_string(&hdr).unwrap_or_default();
        let _ = fs::remove_file(&hdr);
        let (codigo, stdout, stderr) = saida?;
        if codigo == Some(63) {
            return Err("resposta maior que o limite".into());
        }
        if codigo != Some(0) {
            return Err(format!("URLError: {}", rede::erro_do_curl(&stderr, codigo)));
        }
        let fim = stdout.iter().rposition(|&b| b == b'\n').ok_or("resposta sem código HTTP")?;
        let status: u32 = String::from_utf8_lossy(&stdout[fim + 1..]).trim().parse().map_err(|_| "resposta sem código HTTP")?;
        let corpo = stdout[..fim].to_vec();
        // último bloco de cabeçalhos (depois dos redirecionamentos)
        let bloco = cab.replace('\r', "").split("\n\n").filter(|b| b.starts_with("HTTP/")).last().unwrap_or("").to_string();
        let motivo = bloco.lines().next().and_then(|l| l.splitn(3, ' ').nth(2)).unwrap_or("").trim().to_string();
        let etag = bloco.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("etag").then(|| v.trim().to_string())
        });
        Ok((status, motivo, etag, corpo))
    }

    pub fn json(&self, url: &str) -> Result<Valor, String> {
        let guardado = self.etags.lock().unwrap().get(url).cloned();
        let cab: Vec<String> = guardado.as_ref().and_then(|g| g.get("etag")).and_then(Valor::texto)
            .map(|e| vec![format!("If-None-Match: {}", e)]).unwrap_or_default();
        let (status, motivo, etag, corpo) = self.get(url, &cab, 4 << 20)?;
        if status == 304 {
            if let Some(d) = guardado.and_then(|g| g.get("dados").cloned()) {
                self.respostas_304.fetch_add(1, Ordering::SeqCst);
                return Ok(d);
            }
        }
        if status >= 300 {
            return Err(format!("HTTP {}: {}", status, motivo));
        }
        let dados = json::ler(String::from_utf8_lossy(&corpo).trim()).map_err(|e| format!("JSONDecodeError: {}", e))?;
        if let Some(e) = etag {
            self.etags.lock().unwrap().set(url, o(vec![("etag", t(&e)), ("dados", dados.clone())]));
        }
        Ok(dados)
    }

    pub fn texto(&self, url: &str, limite: u64) -> Result<String, String> {
        let (status, motivo, _, corpo) = self.get(url, &[], limite)?;
        if status >= 300 {
            return Err(format!("HTTPError: HTTP Error {}: {}", status, motivo));
        }
        Ok(String::from_utf8_lossy(&corpo).into_owned())
    }
}

/// Executa e devolve (código, stdout, stderr) em bytes, sem shell, com tempo limite.
fn executar_bytes(cmd: &[&str], limite_s: f64, entrada: Option<&[u8]>) -> Result<(Option<i32>, Vec<u8>, String), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new(cmd[0]);
    c.args(&cmd[1..]).stdout(Stdio::piped()).stderr(Stdio::piped())
        .stdin(if entrada.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut filho = match c.spawn() {
        Ok(f) => f,
        Err(_) => return Ok((None, vec![], String::new())),
    };
    if let (Some(e), Some(mut si)) = (entrada, filho.stdin.take()) {
        let _ = si.write_all(e);
    }
    let pid = filho.id();
    let vigia = std::thread::spawn(move || {
        let fim = std::time::Instant::now() + std::time::Duration::from_secs_f64(limite_s);
        while std::time::Instant::now() < fim {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if !std::path::Path::new(&format!("/proc/{}", pid)).exists() {
                return;
            }
        }
        unsafe {
            extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            kill(pid as i32, 9);
        }
    });
    let out = filho.wait_with_output().map_err(|e| e.to_string())?;
    drop(vigia);
    Ok((out.status.code(), out.stdout, String::from_utf8_lossy(&out.stderr).into_owned()))
}

fn sha_de_digest(d: Option<&str>) -> Option<String> {
    let d = d?;
    let h = d.strip_prefix("sha256:").or_else(|| d.strip_prefix("SHA256:"))?.to_lowercase();
    (h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())).then_some(h)
}

fn num(v: &Valor, k: &str) -> Option<f64> {
    v.get(k).and_then(Valor::num)
}

/// `([0-9a-fA-F]{64})\s+\*?(\S+)` no começo da linha (já sem espaços nas pontas).
fn linha_de_soma(l: &str) -> Option<(String, String)> {
    let l = l.trim();
    let (h, resto) = l.split_at_checked(64)?;
    if !h.chars().all(|c| c.is_ascii_hexdigit()) || !resto.starts_with(char::is_whitespace) {
        return None;
    }
    let resto = resto.trim_start();
    let resto = resto.strip_prefix('*').unwrap_or(resto);
    let nome: String = resto.chars().take_while(|c| !c.is_whitespace()).collect();
    (!nome.is_empty()).then(|| (h.to_lowercase(), nome))
}

fn eh_somas(nome: &str) -> bool {
    let n = nome.to_lowercase();
    ["sha256sums", "sha256sums.txt", "checksums", "checksums.txt", "checksum", "checksum.txt"].iter().any(|s| n.ends_with(s))
        || n.ends_with(".sha256")
}

/// Preenche sha256 a partir de um arquivo de somas publicado no próprio lançamento.
fn completar_somas(cli: &Cliente, l: &mut Lancamento) {
    if l.arquivos.iter().all(|a| a.sha256.is_some()) {
        return;
    }
    let Some(url) = l.arquivos.iter().find(|a| eh_somas(&a.nome)).map(|a| a.url.clone()) else { return };
    let Ok(txt) = cli.texto(&url, 256 * 1024) else { return };
    for linha in txt.lines() {
        if let Some((h, nome)) = linha_de_soma(linha) {
            let base = nome.rsplit('/').next().unwrap_or(&nome).to_string();
            for b in l.arquivos.iter_mut().filter(|b| b.nome == base && b.sha256.is_none()) {
                b.sha256 = Some(h.clone());
            }
        }
    }
}

fn github(cli: &Cliente, repo: &str, host: &str, prefixo: &str) -> Result<Lancamento, String> {
    let d = if !prefixo.is_empty() {
        let l = cli.json(&format!("{}/repos/{}/releases?per_page=30", host, repo))?;
        lista(&l).iter().find(|r| s(r, "tag_name").starts_with(prefixo) && r.get("draft") != Some(&Valor::Bool(true))
                              && r.get("prerelease") != Some(&Valor::Bool(true)))
            .cloned().ok_or_else(|| format!("nenhum lançamento com tag {}*", prefixo))?
    } else {
        cli.json(&format!("{}/repos/{}/releases/latest", host, repo))?
    };
    let tag = d.get("tag_name").and_then(Valor::texto).ok_or("'tag_name'")?;
    let arquivos = lista(d.get("assets").unwrap_or(&Valor::Nulo)).iter().map(|a| Arquivo {
        nome: s(a, "name").into(), url: s(a, "browser_download_url").into(), tamanho: num(a, "size"),
        sha256: sha_de_digest(a.get("digest").and_then(Valor::texto)),
    }).collect();
    Ok(Lancamento { versao: tag.into(), data: s(&d, "published_at").into(), pagina: s(&d, "html_url").into(), notas: s(&d, "body").into(), arquivos })
}

fn quote(x: &str) -> String {
    x.bytes().map(|b| if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) { (b as char).to_string() } else { format!("%{:02X}", b) }).collect()
}

fn gitlab(cli: &Cliente, repo: &str, host: &str) -> Result<Lancamento, String> {
    let l = cli.json(&format!("{}/api/v4/projects/{}/releases?per_page=1", host, quote(repo)))?;
    let d = lista(&l).first().cloned().ok_or("nenhum lançamento publicado")?;
    let links = d.get("assets").and_then(|a| a.get("links")).map(lista).unwrap_or(&[]).to_vec();
    Ok(Lancamento {
        versao: d.get("tag_name").and_then(Valor::texto).ok_or("'tag_name'")?.into(), data: s(&d, "released_at").into(),
        pagina: d.get("_links").map(|x| s(x, "self").to_string()).unwrap_or_default(), notas: s(&d, "description").into(),
        arquivos: links.iter().map(|x| Arquivo {
            nome: s(x, "name").into(), url: x.get("direct_asset_url").and_then(Valor::texto).unwrap_or(s(x, "url")).into(),
            tamanho: None, sha256: None }).collect(),
    })
}

fn gitea(cli: &Cliente, repo: &str, host: &str) -> Result<Lancamento, String> {
    let d = cli.json(&format!("{}/api/v1/repos/{}/releases/latest", host, repo))?;
    Ok(Lancamento {
        versao: d.get("tag_name").and_then(Valor::texto).ok_or("'tag_name'")?.into(), data: s(&d, "published_at").into(),
        pagina: s(&d, "html_url").into(), notas: s(&d, "body").into(),
        arquivos: lista(d.get("assets").unwrap_or(&Valor::Nulo)).iter().map(|a| Arquivo {
            nome: s(a, "name").into(), url: s(a, "browser_download_url").into(), tamanho: num(a, "size"), sha256: None }).collect(),
    })
}

fn huggingface(cli: &Cliente, repo: &str, host: &str) -> Result<Lancamento, String> {
    let d = cli.json(&format!("{}/api/models/{}", host, repo))?;
    let mut arquivos = Vec::new();
    if let Ok(arv) = cli.json(&format!("{}/api/models/{}/tree/main", host, repo)) {
        for e in lista(&arv).iter().filter(|e| s(e, "type") == "file") {
            let lfs = e.get("lfs").cloned().unwrap_or_else(Valor::obj);
            arquivos.push(Arquivo { nome: s(e, "path").into(), url: format!("{}/{}/resolve/main/{}", host, repo, s(e, "path")),
                                    tamanho: num(&lfs, "size").or_else(|| num(e, "size")),
                                    sha256: lfs.get("oid").and_then(Valor::texto).map(String::from) });
        }
    }
    let sha = d.get("sha").and_then(Valor::texto).ok_or("'sha'")?;
    Ok(Lancamento { versao: sha.chars().take(12).collect(), data: s(&d, "lastModified").into(), pagina: format!("{}/{}", host, repo),
                    notas: String::new(), arquivos })
}

pub fn consultar(cli: &Cliente, fonte: &Valor) -> Result<Lancamento, String> {
    let tipo = fonte.get("forja").and_then(Valor::texto).ok_or("'forja'")?;
    let padrao = match tipo {
        "github" => "https://api.github.com",
        "gitlab" => "https://gitlab.com",
        "gitea" | "forgejo" | "codeberg" => "https://codeberg.org",
        "huggingface" => "https://huggingface.co",
        _ => return Err(format!("plataforma desconhecida: {}", tipo)),
    };
    let host = fonte.get("host").and_then(Valor::texto).unwrap_or(padrao).trim_end_matches('/').to_string();
    let repo = fonte.get("repo").and_then(Valor::texto).ok_or("'repo'")?;
    let prefixo = fonte.get("tag_prefixo").and_then(Valor::texto).unwrap_or("");
    let mut l = match tipo {
        "github" => {
            let mut l = github(cli, repo, &host, prefixo)?;
            if !prefixo.is_empty() {
                l.versao = l.versao.chars().skip(prefixo.chars().count()).collect();
            }
            l
        }
        "gitlab" => gitlab(cli, repo, &host)?,
        "huggingface" => huggingface(cli, repo, &host)?,
        _ => gitea(cli, repo, &host)?,
    };
    completar_somas(cli, &mut l);
    Ok(l)
}

#[derive(PartialEq, PartialOrd, Debug)]
enum Token {
    Num(u128),
    Txt(String),
}

fn tokens(v: &str) -> Vec<Token> {
    let v = v.trim().to_lowercase();
    let v = if let Some(r) = v.strip_prefix('v') { r.to_string() } else if let Some(r) = v.strip_prefix('b') { r.to_string() }
            else if let Some(r) = v.strip_prefix("release-") { r.to_string() } else { v.clone() };
    let mut out = Vec::new();
    let cs: Vec<char> = v.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_ascii_digit() || c.is_ascii_lowercase() {
            let dig = c.is_ascii_digit();
            let j = (i..cs.len()).find(|&j| if dig { !cs[j].is_ascii_digit() } else { !cs[j].is_ascii_lowercase() }).unwrap_or(cs.len());
            let p: String = cs[i..j].iter().collect();
            out.push(if dig { Token::Num(p.parse().unwrap_or(u128::MAX)) } else { Token::Txt(p) });
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// Tipo de numeração: build (b8117), data (20221029) ou versão (v1.2.0, 31.6.0).
pub fn esquema_de(v: &str) -> &'static str {
    let v = v.trim().to_lowercase();
    if v.len() > 1 && v.starts_with('b') && v[1..].chars().all(|c| c.is_ascii_digit()) {
        "build"
    } else if v.len() == 8 && v.chars().all(|c| c.is_ascii_digit()) {
        "data"
    } else {
        "versao"
    }
}

/// Comparação natural: 1.10 > 1.9; b8200 > b8117; v0.2.6.0 > v0.2.5.0.
pub fn mais_nova(disponivel: &str, instalada: &str) -> bool {
    let (a, b) = (tokens(disponivel), tokens(instalada));
    if a.is_empty() || b.is_empty() {
        return disponivel != instalada;
    }
    a > b
}

// ---------------- índice ----------------

pub fn pasta(raiz: &str) -> String {
    let p = format!("{}/Ferramentas/_atualizacoes", raiz.trim_end_matches('/'));
    let _ = fs::create_dir_all(&p);
    p
}

/// Fontes do ISO (ou `MINIVIDEO_FONTES`, para testes) + extras da partição de dados.
pub fn carregar_fontes(raiz: Option<&str>) -> Vec<Valor> {
    let base = std::env::var("MINIVIDEO_FONTES").ok().filter(|x| !x.is_empty()).and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_else(|| FONTES.to_string());
    let mut itens = json::ler(&base).ok().and_then(|v| v.get("itens").cloned()).map(|l| lista(&l).to_vec()).unwrap_or_default();
    if let Some(r) = raiz {
        let extra = format!("{}/fontes.json", pasta(r));
        if let Some(v) = fs::read_to_string(&extra).ok().and_then(|x| json::ler(&x).ok()) {
            let ids: Vec<String> = itens.iter().map(|i| s(i, "id").to_string()).collect();
            for i in v.get("itens").map(lista).unwrap_or(&[]) {
                if !ids.iter().any(|x| x == s(i, "id")) {
                    itens.push(i.clone());
                }
            }
        }
    }
    itens
}

pub fn ler_release(caminho: &str) -> Vec<(String, String)> {
    fs::read_to_string(caminho).unwrap_or_default().lines().filter_map(|l| {
        let (k, v) = l.trim().split_once('=').unwrap_or((l.trim(), ""));
        (!k.is_empty()).then(|| (k.to_string(), v.trim().trim_matches('"').to_string()))
    }).collect()
}

fn release(chave: &str) -> Option<String> {
    let arq = std::env::var("MINIVIDEO_RELEASE").ok().filter(|x| !x.is_empty()).unwrap_or_else(|| RELEASE.into());
    ler_release(&arq).into_iter().find(|(k, _)| k == chave).map(|(_, v)| v).filter(|v| !v.is_empty())
}

fn base_do_link(p: &str) -> Option<String> {
    let alvo = fs::read_link(p).ok()?;
    Some(alvo.file_name()?.to_string_lossy().into_owned())
}

/// Versão ativa na partição de dados (Ferramentas/<id>/atual) ou a do ISO.
pub fn versao_atual(raiz: &str, item: &Valor) -> Option<String> {
    let instalada = item.get("instalada").and_then(Valor::texto).map(String::from);
    if s(item, "tipo") == "sistema" {
        return release("VERSION").or(instalada);
    }
    base_do_link(&format!("{}/Ferramentas/{}/atual", raiz.trim_end_matches('/'), s(item, "id"))).or(instalada)
}

fn escolher_arquivo<'a>(item: &Valor, l: &'a Lancamento) -> Option<&'a Arquivo> {
    let mut padrao = item.get("arquivo").and_then(Valor::texto).map(String::from);
    if let Some(cpu) = release("CPU") {
        if let Some(p) = item.get(&format!("arquivo_{}", cpu)).and_then(Valor::texto) {
            padrao = Some(p.into()); // ISO da mesma variante de CPU que está rodando
        }
    }
    let r = Regex::new(&padrao?).ok()?;
    l.arquivos.iter().find(|a| r.buscar(&a.nome).is_some())
}

fn uma(cli: &Cliente, raiz: &str, item: &Valor) -> Valor {
    let atual = versao_atual(raiz, item);
    let fonte = item.get("fonte").cloned().unwrap_or_else(Valor::obj);
    let mut linha = o(vec![("id", t(s(item, "id"))), ("tipo", t(s(item, "tipo"))), ("forja", t(s(&fonte, "forja"))),
                           ("repo", t(s(&fonte, "repo"))), ("instalada", opt(atual.clone())), ("disponivel", Valor::Nulo),
                           ("novo", Valor::Bool(false)), ("pagina", t("")), ("data", t("")), ("arquivo", Valor::Nulo), ("erro", Valor::Nulo)]);
    for chave in ["sugestao", "descricao"] {
        // repositório sugerido, que não vem no ISO
        match item.get(chave) {
            None | Some(Valor::Nulo) | Some(Valor::Bool(false)) => {}
            Some(Valor::Texto(x)) if x.is_empty() => {}
            Some(v) => linha.set(chave, v.clone()),
        }
    }
    let l = match consultar(cli, &fonte) {
        Ok(l) => l,
        Err(e) => {
            linha.set("erro", t(&e));
            return linha;
        }
    };
    linha.set("disponivel", t(&l.versao));
    linha.set("pagina", t(&l.pagina));
    linha.set("data", t(&l.data));
    linha.set("notas", t(&l.notas.chars().take(2000).collect::<String>()));
    let instalada_item = item.get("instalada").and_then(Valor::texto);
    let instalada_data = item.get("instalada_data").and_then(Valor::texto).unwrap_or("");
    let novo = match &atual {
        None => false,
        // commit do HF ou tag sem ordem (master-<commit>): o "latest" da plataforma é o mais novo
        Some(a) if s(&fonte, "forja") == "huggingface" || s(item, "comparar") == "tag" => *a != l.versao,
        Some(a) if esquema_de(a) != esquema_de(&l.versao) && Some(a.as_str()) == instalada_item && !instalada_data.is_empty()
                   && !l.data.is_empty() => {
            // Numerações diferentes (ex.: llama.cpp b8117 no ISO, lançamentos v1.2.0 hoje): compara a data.
            l.data.chars().take(10).collect::<String>().as_str() > instalada_data
        }
        Some(a) => mais_nova(&l.versao, a),
    };
    linha.set("novo", Valor::Bool(novo));
    match escolher_arquivo(item, &l) {
        Some(a) => {
            linha.set("arquivo", o(vec![("nome", t(&a.nome)), ("url", t(&a.url)), ("tamanho", a.tamanho.map_or(Valor::Nulo, Valor::Num)),
                                        ("sha256", opt(a.sha256.clone()))]));
            for chave in ["somas", "assinatura"] {
                if let Some(nome) = item.get(chave).and_then(Valor::texto) {
                    if let Some(x) = l.arquivos.iter().find(|x| x.nome == nome) {
                        linha.set(chave, o(vec![("nome", t(&x.nome)), ("url", t(&x.url)), ("tamanho", x.tamanho.map_or(Valor::Nulo, Valor::Num))]));
                    }
                }
            }
            if item.get("sugestao") == Some(&Valor::Bool(true)) && atual.is_none() && s(item, "tipo") == "ferramenta" {
                linha.set("novo", Valor::Bool(true)); // sugestão ainda não instalada: Enter instala
            }
        }
        None if ["ferramenta", "sistema"].contains(&s(item, "tipo")) => {
            // Sem arquivo instalável não há o que atualizar: mostra o motivo, mas não marca "novo".
            linha.set("erro", t("lançamento sem arquivo para Linux x86_64 com o nome esperado"));
            linha.set("novo", Valor::Bool(false));
        }
        None => {}
    }
    linha
}

fn gravar_atomico(caminho: &str, texto: &str) -> Result<(), String> {
    let tmp = format!("{}.tmp", caminho);
    fs::write(&tmp, texto).map_err(|e| format!("{}: {}", tmp, e))?;
    fs::rename(&tmp, caminho).map_err(|e| format!("{}: {}", caminho, e))
}

pub fn atualizar_indice(raiz: &str, cli: &Cliente, fontes: &[Valor]) -> Result<Valor, String> {
    let etags = format!("{}/etags.json", pasta(raiz));
    cli.carregar_etags(&etags);
    let prox = AtomicUsize::new(0);
    let linhas: Mutex<Vec<Option<Valor>>> = Mutex::new(vec![None; fontes.len()]);
    std::thread::scope(|sc| {
        for _ in 0..6.min(fontes.len().max(1)) {
            sc.spawn(|| loop {
                let i = prox.fetch_add(1, Ordering::SeqCst);
                let Some(item) = fontes.get(i) else { break };
                let l = uma(cli, raiz, item);
                linhas.lock().unwrap()[i] = Some(l);
            });
        }
    });
    cli.salvar_etags(&etags);
    let itens: Vec<Valor> = linhas.into_inner().unwrap().into_iter().flatten().collect();
    let doc = o(vec![("formato", t("minivideo-indice/1")), ("consultado_em", t(&comum::carimbo_local(&comum::hora_local(), true))),
                     ("sem_mudanca_304", Valor::Num(cli.respostas_304.load(Ordering::SeqCst) as f64)), ("itens", Valor::Lista(itens))]);
    gravar_atomico(&format!("{}/indice.json", pasta(raiz)), &doc.escrever_bonito())?;
    Ok(doc)
}

pub fn ler_indice(raiz: &str) -> Option<Valor> {
    json::ler(&fs::read_to_string(format!("{}/indice.json", pasta(raiz))).ok()?).ok()
}

pub fn linhas_indice(doc: &Valor) -> Vec<String> {
    let mut out = vec![format!("Consultado em {}", s(doc, "consultado_em"))];
    let txt = |v: Option<&Valor>| match v {
        Some(Valor::Texto(x)) if !x.is_empty() => Some(x.clone()),
        _ => None,
    };
    for it in doc.get("itens").map(lista).unwrap_or(&[]) {
        let erro = txt(it.get("erro"));
        let disp = txt(it.get("disponivel"));
        if erro.is_some() && disp.is_none() {
            out.push(format!("[erro] {:<24} {}:{} — {}", s(it, "id"), s(it, "forja"), s(it, "repo"), erro.unwrap()));
            continue;
        }
        let novo = it.get("novo") == Some(&Valor::Bool(true));
        let inst = txt(it.get("instalada"));
        let sugestao = it.get("sugestao") == Some(&Valor::Bool(true)) && inst.is_none();
        let seta = if sugestao {
            format!("sugestão: {}", disp.clone().unwrap_or_else(|| "None".into()))
        } else if novo {
            format!("{} -> {}", inst.unwrap_or_else(|| "?".into()), disp.unwrap_or_else(|| "None".into()))
        } else {
            inst.or(disp).unwrap_or_else(|| "None".into())
        };
        let marca = if sugestao { "[sug] " } else if novo { "[novo]" } else { "[ok]  " };
        let mut extra = String::new();
        if let Some(a) = it.get("arquivo").filter(|a| matches!(a, Valor::Obj(_))) {
            extra = if txt(a.get("sha256")).is_some() { " · sha256 publicado".into() } else { " · SEM sha256 publicado".into() };
        }
        if let Some(e) = erro {
            extra.push_str(&format!(" · {}", e));
        }
        out.push(format!("{} {:<24} {:<24} {:<10} {}{}", marca, s(it, "id"), seta, s(it, "tipo"),
                         s(it, "forja"), extra));
    }
    out
}

// ---------------- instalação ----------------

fn raiz_item(raiz: &str, id: &str) -> String {
    format!("{}/Ferramentas/{}", raiz.trim_end_matches('/'), id)
}

fn glibc() -> Option<(u32, u32)> {
    extern "C" {
        fn gnu_get_libc_version() -> *const std::os::raw::c_char;
    }
    let v = unsafe { std::ffi::CStr::from_ptr(gnu_get_libc_version()) }.to_string_lossy().into_owned();
    let mut p = v.split('.');
    Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
}

pub fn conferir_requisitos(item: &Valor) -> Vec<String> {
    let mut problemas = Vec::new();
    let req = item.get("requer").cloned().unwrap_or_else(Valor::obj);
    if let Some(g) = req.get("glibc") {
        let precisa = match g {
            Valor::Texto(x) => x.clone(),
            Valor::Num(x) => crate::agentes::num(*x),
            _ => String::new(),
        };
        let mut pp = precisa.split('.').map(|x| x.parse::<u32>().unwrap_or(0));
        let alvo = (pp.next().unwrap_or(0), pp.next().unwrap_or(0));
        let tem = glibc();
        if tem.map_or(true, |t| t < alvo) {
            problemas.push(format!("precisa de glibc >= {} (tem {})", precisa, tem.map_or("?".into(), |(a, b)| format!("{}.{}", a, b))));
        }
    }
    if req.get("vulkan") == Some(&Valor::Bool(true))
        && !["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"].iter().any(|p| std::path::Path::new(p).exists()) {
        problemas.push("precisa de Vulkan (nenhum driver ICD instalado)".into());
    }
    problemas
}

pub fn historico(raiz: &str) -> Vec<Valor> {
    fs::read_to_string(format!("{}/historico.jsonl", pasta(raiz))).unwrap_or_default().lines()
        .filter(|l| !l.trim().is_empty()).filter_map(|l| json::ler(l).ok()).collect()
}

fn registrar(raiz: &str, evento: Vec<(&str, Valor)>) {
    use std::io::Write;
    let mut ev = vec![("em", t(&comum::carimbo_local(&comum::hora_local(), true)))];
    ev.extend(evento);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(format!("{}/historico.jsonl", pasta(raiz))) {
        let _ = writeln!(f, "{}", o(ev).escrever());
    }
}

/// Baixa para `destino` e devolve o sha256 calculado.
pub fn baixar(arq: &Valor, destino: &str, limite_mib: u64, limite_s: f64) -> Result<String, String> {
    if num(arq, "tamanho").map_or(false, |x| x > (limite_mib * 1024 * 1024) as f64) {
        return Err(format!("arquivo maior que o limite de {} MiB", limite_mib));
    }
    rede::baixar(s(arq, "url"), destino, limite_mib, limite_s).map_err(|e| {
        if e.starts_with("falha no download") || e.starts_with("download passou") { e } else { format!("falha no download: {}", e) }
    })
}

fn achar_binario(pasta: &str, nome: &str) -> Option<String> {
    let mut fila = vec![pasta.to_string()];
    while let Some(d) = fila.pop() {
        let mut ents: Vec<_> = fs::read_dir(&d).ok()?.flatten().collect();
        ents.sort_by_key(|e| e.file_name());
        let mut subs = Vec::new();
        for e in ents {
            let p = e.path().to_string_lossy().into_owned();
            if e.file_type().map_or(false, |t| t.is_dir()) {
                subs.push(p);
            } else if e.file_name().to_string_lossy() == nome {
                return Some(p);
            }
        }
        subs.reverse();
        fila.extend(subs);
    }
    None
}

fn nome_do_sinal(n: i32) -> String {
    match n {
        1 => "SIGHUP", 2 => "SIGINT", 3 => "SIGQUIT", 4 => "SIGILL", 5 => "SIGTRAP", 6 => "SIGABRT", 7 => "SIGBUS", 8 => "SIGFPE",
        9 => "SIGKILL", 11 => "SIGSEGV", 13 => "SIGPIPE", 14 => "SIGALRM", 15 => "SIGTERM",
        _ => return format!("sinal {}", n),
    }.into()
}

pub fn testar(binario: &str, argumentos: &[String]) -> Result<(), String> {
    let mut cmd: Vec<&str> = vec![binario];
    cmd.extend(argumentos.iter().map(String::as_str));
    let r = comum::rodar(&cmd, 60.0, None, Juntar::Sim);
    match r.codigo {
        None => Err(format!("o binário novo não executa: {}", binario)),
        Some(-998) => Err(format!("o binário novo não executa: {}", r.texto.trim())),
        Some(-999) => Ok(()), // executou (só demorou): não é incompatibilidade de CPU
        Some(c) if c < 0 => {
            let sig = nome_do_sinal(-c);
            let dica = if sig == "SIGILL" { " (instrução que esta CPU não tem, ex.: AVX2)" } else { "" };
            Err(format!("o binário novo morreu com {}{}", sig, dica))
        }
        _ => Ok(()),
    }
}

fn trocar_link(raiz_it: &str, versao: &str) -> Result<(), String> {
    let tmp = format!("{}/.atual.novo", raiz_it);
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(versao, &tmp).map_err(|e| format!("{}: {}", tmp, e))?;
    fs::rename(&tmp, format!("{}/atual", raiz_it)).map_err(|e| format!("{}: {}", raiz_it, e))
}

fn limpar(raiz_it: &str, manter: &[&str]) {
    let mut versoes: Vec<(i64, String)> = fs::read_dir(raiz_it).into_iter().flatten().flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let md = fs::metadata(e.path()).ok()?; // segue links, como os.path.isdir
        (!n.starts_with('.') && n != "atual" && md.is_dir()).then(|| (md.mtime() * 1_000_000_000 + md.mtime_nsec(), n))
    }).collect();
    versoes.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, d) in versoes.iter().skip(MANTER_VERSOES) {
        if !manter.contains(&d.as_str()) {
            let _ = fs::remove_dir_all(format!("{}/{}", raiz_it, d));
        }
    }
}

pub fn versao_ativa(raiz: &str, id: &str) -> Option<String> {
    base_do_link(&format!("{}/atual", raiz_item(raiz, id)))
}

fn versao_valida(v: &str) -> bool {
    v.chars().all(|c| c.is_alphanumeric() || "._-+".contains(c))
}

/// Instala a versão do índice (`linha`) do `item`. Devolve a versão ativada (ou o ISO baixado).
pub fn aplicar(raiz: &str, item: &Valor, linha: &Valor, aceitar_sem_hash: bool) -> Result<String, String> {
    let tipo = s(item, "tipo");
    if tipo == "sistema" {
        return baixar_iso(raiz, item, linha, aceitar_sem_hash);
    }
    if tipo == "modelo" && item.get("sugestao") == Some(&Valor::Bool(true)) {
        let repo = item.get("fonte").map(|f| s(f, "repo").to_string()).unwrap_or_default();
        return Err(format!("sugestão de modelo, ainda fora do catálogo da tecla M: baixe à mão de https://huggingface.co/{} para \
                            Modelos/ (nada é baixado sozinho)", repo));
    }
    if tipo != "ferramenta" {
        return Err(match tipo {
            "compilado" => "compilado dentro do ISO: chega com a próxima versão do ISO".into(),
            "modelo" => "modelos não são baixados aqui: use a tecla M (B baixa)".into(),
            x => format!("tipo {} não é instalável", x),
        });
    }
    let arq = linha.get("arquivo").filter(|a| matches!(a, Valor::Obj(_)));
    let versao = linha.get("disponivel").and_then(Valor::texto).filter(|v| !v.is_empty());
    let (Some(arq), Some(versao)) = (arq, versao) else {
        return Err(linha.get("erro").and_then(Valor::texto).filter(|e| !e.is_empty())
            .unwrap_or("índice sem arquivo para instalar; rode 'verificar' antes").into());
    };
    if !versao_valida(versao) {
        return Err(format!("versão com caracteres inválidos: {}", repr(&t(versao))));
    }
    let problemas = conferir_requisitos(item);
    if !problemas.is_empty() {
        return Err(problemas.join("; "));
    }
    let publicado = arq.get("sha256").and_then(Valor::texto).filter(|x| !x.is_empty()).map(String::from);
    if publicado.is_none() && !aceitar_sem_hash {
        return Err("a plataforma não publicou sha256 deste arquivo; confirme para instalar mesmo assim".into());
    }
    let id = s(item, "id");
    let ri = raiz_item(raiz, id);
    let final_ = format!("{}/{}", ri, versao);
    if std::path::Path::new(&final_).exists() {
        trocar_link(&ri, versao)?;
        registrar(raiz, vec![("acao", t("ativar")), ("id", t(id)), ("versao", t(versao))]);
        return Ok(versao.into());
    }
    let cache = format!("{}/cache", pasta(raiz));
    fs::create_dir_all(&cache).map_err(|e| format!("{}: {}", cache, e))?;
    let nome = s(arq, "nome").rsplit('/').next().unwrap_or("").to_string();
    let baixado = format!("{}/{}", cache, nome);
    let sha = baixar(arq, &baixado, LIMITE_MIB, 600.0)?;
    if let Some(p) = &publicado {
        if &sha != p {
            let _ = fs::remove_file(&baixado);
            return Err(format!("sha256 não confere (esperado {}…, obtido {}…)", &p[..16.min(p.len())], &sha[..16]));
        }
    }
    let staging = format!("{}/.staging-{}", ri, versao);
    let _ = fs::remove_dir_all(&staging);
    let binario = s(item, "binario").to_string();
    let teste: Vec<String> = match item.get("teste") {
        Some(Valor::Lista(l)) => l.iter().filter_map(Valor::texto).map(String::from).collect(),
        _ => vec!["--version".into()],
    };
    let r = (|| -> Result<(), String> {
        fs::create_dir_all(format!("{}/bin", staging)).map_err(|e| format!("{}: {}", staging, e))?;
        use std::os::unix::fs::PermissionsExt;
        let exec = |p: &str| fs::set_permissions(p, fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {}", p, e));
        if s(item, "formato") == "zip" {
            let pacote = format!("{}/pacote", staging);
            zip::extrair(&baixado, &pacote)?;
            let alvo = achar_binario(&pacote, &binario).ok_or_else(|| format!("{} não está no zip", binario))?;
            exec(&alvo)?;
            let rel = format!("../{}", alvo.strip_prefix(&format!("{}/", staging)).unwrap_or(&alvo));
            std::os::unix::fs::symlink(&rel, format!("{}/bin/{}", staging, binario)).map_err(|e| e.to_string())?;
        } else {
            let alvo = format!("{}/bin/{}", staging, binario);
            fs::copy(&baixado, &alvo).map_err(|e| format!("{}: {}", alvo, e))?;
            exec(&alvo)?;
        }
        testar(&format!("{}/bin/{}", staging, binario), &teste)?;
        let origem = o(vec![("id", t(id)), ("versao", t(versao)), ("url", t(s(arq, "url"))), ("sha256", t(&sha)),
                            ("sha256_publicado", opt(publicado.clone())), ("fonte", item.get("fonte").cloned().unwrap_or(Valor::Nulo))]);
        fs::write(format!("{}/origem.json", staging), origem.escrever_bonito()).map_err(|e| e.to_string())?;
        fs::rename(&staging, &final_).map_err(|e| format!("{}: {}", final_, e))
    })();
    let _ = fs::remove_file(&baixado);
    if let Err(e) = r {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let anterior = versao_ativa(raiz, id);
    trocar_link(&ri, versao)?;
    registrar(raiz, vec![("acao", t("instalar")), ("id", t(id)), ("versao", t(versao)), ("anterior", opt(anterior.clone())),
                         ("sha256", t(&sha)), ("sha256_publicado", Valor::Bool(publicado.is_some()))]);
    limpar(&ri, &[versao, anterior.as_deref().unwrap_or("")]);
    Ok(versao.into())
}

/// Volta para a versão anterior. Sem anterior na partição: volta para a do ISO.
pub fn reverter(raiz: &str, id: &str) -> Result<String, String> {
    let ri = raiz_item(raiz, id);
    let atual = versao_ativa(raiz, id).ok_or("nenhuma versão instalada na partição: já está usando a do ISO")?;
    let alvo = historico(raiz).iter().rev()
        .filter(|e| s(e, "id") == id && s(e, "acao") == "instalar" && s(e, "versao") == atual)
        .filter_map(|e| e.get("anterior").and_then(Valor::texto).map(String::from))
        .find(|a| !a.is_empty() && std::path::Path::new(&format!("{}/{}", ri, a)).is_dir());
    match &alvo {
        Some(a) => trocar_link(&ri, a)?,
        None => fs::remove_file(format!("{}/atual", ri)).map_err(|e| e.to_string())?, // sem link: vale o binário do ISO
    }
    let para = alvo.unwrap_or_else(|| "ISO".into());
    registrar(raiz, vec![("acao", t("reverter")), ("id", t(id)), ("de", t(&atual)), ("para", t(&para))]);
    Ok(para)
}

/// Pastas bin/ das versões ativas, para ir na frente do PATH.
pub fn caminhos(raiz: &str) -> Vec<String> {
    let base = format!("{}/Ferramentas", raiz.trim_end_matches('/'));
    let mut v: Vec<String> = fs::read_dir(&base).into_iter().flatten().flatten()
        .map(|e| format!("{}/{}/atual/bin", base, e.file_name().to_string_lossy())).filter(|p| std::path::Path::new(p).is_dir()).collect();
    v.sort();
    v
}

pub fn chave_publica() -> Option<String> {
    let c = std::env::var("MINIVIDEO_CHAVE_PUBLICA").ok().filter(|x| !x.is_empty()).unwrap_or_else(|| CHAVE_PUBLICA.into());
    std::path::Path::new(&c).is_file().then_some(c)
}

pub fn verificar_assinatura(arquivo: &str, assinatura: &str, chave: &str) -> Result<bool, String> {
    let r = comum::rodar(&["openssl", "pkeyutl", "-verify", "-pubin", "-inkey", chave, "-rawin", "-in", arquivo, "-sigfile", assinatura],
                         30.0, None, Juntar::Sim);
    match r.codigo {
        None => Err("openssl ausente: não dá para conferir a assinatura".into()),
        Some(c) => Ok(c == 0),
    }
}

fn livre_mib(p: &str) -> f64 {
    comum::uso_do_disco(p).map_or(f64::MAX, |(l, _)| l as f64 / 1048576.0)
}

/// ISO novo → Saidas/, conferido por SHA256SUMS assinado. Devolve o caminho do ISO.
pub fn baixar_iso(raiz: &str, item: &Valor, linha: &Valor, aceitar_sem_assinatura: bool) -> Result<String, String> {
    let arq = linha.get("arquivo").filter(|a| matches!(a, Valor::Obj(_)));
    let versao = linha.get("disponivel").and_then(Valor::texto).filter(|v| !v.is_empty());
    let (Some(arq), Some(versao)) = (arq, versao) else {
        return Err(linha.get("erro").and_then(Valor::texto).filter(|e| !e.is_empty())
            .unwrap_or("índice sem ISO para esta variante; rode 'verificar' antes").into());
    };
    if !versao_valida(versao) {
        return Err(format!("versão com caracteres inválidos: {}", repr(&t(versao))));
    }
    let Some(somas) = linha.get("somas").filter(|a| matches!(a, Valor::Obj(_))) else {
        return Err("o lançamento não publicou SHA256SUMS: download recusado".into());
    };
    let cache = format!("{}/cache", pasta(raiz));
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let somas_arq = format!("{}/SHA256SUMS", cache);
    baixar(somas, &somas_arq, 1, 120.0)?;
    let chave = chave_publica();
    let mut assinado = false;
    match (linha.get("assinatura").filter(|a| matches!(a, Valor::Obj(_))), &chave) {
        (Some(sig), Some(ch)) => {
            let sig_arq = format!("{}/SHA256SUMS.sig", cache);
            baixar(sig, &sig_arq, 1, 120.0)?;
            if !verificar_assinatura(&somas_arq, &sig_arq, ch)? {
                return Err("ASSINATURA INVÁLIDA no SHA256SUMS: o ISO não foi baixado".into());
            }
            assinado = true;
        }
        _ if !aceitar_sem_assinatura => {
            let motivo = if chave.is_some() { "o lançamento não tem SHA256SUMS.sig" } else { "este ISO não tem chave pública para conferir" };
            return Err(format!("{}; confirme para baixar só com o sha256", motivo));
        }
        _ => {}
    }
    let nome = s(arq, "nome");
    let esperado = fs::read_to_string(&somas_arq).unwrap_or_default().lines().filter_map(linha_de_soma)
        .filter(|(_, n)| n.rsplit('/').next() == Some(nome)).map(|(h, _)| h).last()
        .ok_or_else(|| format!("{} não está no SHA256SUMS", nome))?;
    if arq.get("sha256").and_then(Valor::texto).map_or(false, |x| x != esperado) {
        return Err("sha256 do GitHub difere do SHA256SUMS do lançamento".into());
    }
    let saidas = format!("{}/Saidas", raiz.trim_end_matches('/'));
    fs::create_dir_all(&saidas).map_err(|e| e.to_string())?;
    let tam = num(arq, "tamanho").unwrap_or(0.0) / 1048576.0;
    if tam > 0.0 && livre_mib(&saidas) - tam < 1024.0 {
        return Err(format!("espaço insuficiente em Saidas/ para {:.0} MiB", tam));
    }
    let final_ = format!("{}/{}", saidas, nome.replace(".iso", &format!("-{}.iso", versao)));
    let temp = format!("{}.baixando", final_);
    let limite = if tam > 0.0 { (tam * 1.05) as u64 + 16 } else { 4096 };
    let sha = baixar(arq, &temp, limite, 7200.0)?;
    if sha != esperado {
        let _ = fs::remove_file(&temp);
        return Err("sha256 do ISO não confere com o SHA256SUMS".into());
    }
    fs::rename(&temp, &final_).map_err(|e| e.to_string())?;
    registrar(raiz, vec![("acao", t("baixar_iso")), ("id", t(s(item, "id"))), ("versao", t(versao)), ("sha256", t(&sha)),
                         ("assinatura_conferida", Valor::Bool(assinado)), ("arquivo", t(&final_))]);
    Ok(final_)
}

// ---------------- CLI ----------------

const USO: &str = "uso: minivideo-atualizar [-h] [--workspace WORKSPACE] {verificar,listar,aplicar,reverter,historico,caminhos,fontes} ...";

fn erro(msg: &str) -> i32 {
    eprintln!("{}\nminivideo-atualizar: erro: {}", USO, msg);
    2
}

pub fn main(args: Vec<String>) -> i32 {
    let mut ws: Option<String> = None;
    let mut pos: Vec<String> = Vec::new();
    let (mut sem_hash, mut json_) = (false, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        match a.as_str() {
            "-h" | "--help" => {
                println!("{}\n\nminivideo-atualizar: índice, instalação atômica e reversão de ferramentas.\n\n  \
                          verificar          consulta as fontes e grava o índice (só leitura)\n  \
                          listar             mostra o índice salvo (sem rede)\n  \
                          aplicar ID [--aceitar-sem-hash]\n  reverter ID\n  historico\n  \
                          caminhos           pastas que entram na frente do PATH\n  \
                          fontes             repositórios acompanhados (sem rede)", USO);
                return 0;
            }
            "--workspace" => {
                i += 1;
                match args.get(i) {
                    Some(v) => ws = Some(v.clone()),
                    None => return erro("argument --workspace: expected one argument"),
                }
            }
            x if x.starts_with("--workspace=") => ws = Some(x["--workspace=".len()..].into()),
            "--aceitar-sem-hash" => sem_hash = true,
            "--json" => json_ = true,
            x if x.starts_with('-') && x.len() > 1 => return erro(&format!("unrecognized arguments: {}", x)),
            _ => pos.push(a),
        }
        i += 1;
    }
    let Some(cmd) = pos.first().cloned() else { return erro("the following arguments are required: cmd") };
    if !["verificar", "listar", "aplicar", "reverter", "historico", "caminhos", "fontes"].contains(&cmd.as_str()) {
        return erro(&format!("argument cmd: invalid choice: '{}'", cmd));
    }
    let raiz = match comum::preparar_area(ws.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("minivideo-atualizar: {}", e);
            return 1;
        }
    };
    match cmd.as_str() {
        "verificar" => match atualizar_indice(&raiz, &Cliente::novo(10.0), &carregar_fontes(Some(&raiz))) {
            Ok(d) => {
                println!("{}", linhas_indice(&d).join("\n"));
                0
            }
            Err(e) => {
                eprintln!("minivideo-atualizar: {}", e);
                1
            }
        },
        "listar" => match ler_indice(&raiz) {
            None => {
                println!("sem índice: rode 'minivideo-atualizar verificar'");
                1
            }
            Some(d) if json_ => {
                println!("{}", d.escrever());
                0
            }
            Some(d) => {
                println!("{}", linhas_indice(&d).join("\n"));
                0
            }
        },
        "aplicar" => {
            let Some(id) = pos.get(1) else { return erro("the following arguments are required: id") };
            let doc = ler_indice(&raiz).unwrap_or_else(Valor::obj);
            let linha = doc.get("itens").map(lista).unwrap_or(&[]).iter().find(|x| s(x, "id") == id).cloned();
            let item = carregar_fontes(Some(&raiz)).into_iter().find(|x| s(x, "id") == id);
            let (Some(item), Some(linha)) = (item, linha) else {
                eprintln!("{}: não está no índice; rode 'verificar' antes", id);
                return 1;
            };
            match aplicar(&raiz, &item, &linha, sem_hash) {
                Err(e) => {
                    eprintln!("recusado: {}", e);
                    2
                }
                Ok(v) if s(&item, "tipo") == "sistema" => {
                    println!("ISO conferido em {}\nGrave num pendrive: sudo dd if={} of=/dev/sdX bs=4M conv=fsync (confira /dev/sdX com \
                              lsblk; APAGA o pendrive)", v, v);
                    0
                }
                Ok(v) => {
                    println!("{} {} ativo (reverter: minivideo-atualizar reverter {})", id, v, id);
                    0
                }
            }
        }
        "reverter" => {
            let Some(id) = pos.get(1) else { return erro("the following arguments are required: id") };
            match reverter(&raiz, id) {
                Ok(p) => {
                    println!("{}: agora usando {}", id, p);
                    0
                }
                Err(e) => {
                    eprintln!("recusado: {}", e);
                    2
                }
            }
        }
        "historico" => {
            for e in historico(&raiz) {
                println!("{}", if json_ { e.escrever() } else { repr(&e) });
            }
            0
        }
        "fontes" => {
            // repositórios acompanhados (sem rede): id, tipo, forja:repo
            for i in carregar_fontes(Some(&raiz)) {
                let f = i.get("fonte").cloned().unwrap_or_else(Valor::obj);
                println!("{:<24} {:<10} {}:{}", s(&i, "id"), s(&i, "tipo"), s(&f, "forja"), s(&f, "repo"));
            }
            0
        }
        _ => {
            println!("{}", caminhos(&raiz).join(":"));
            0
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn versoes_e_somas() {
        assert!(mais_nova("1.10", "1.9"));
        assert!(mais_nova("b8200", "b8117"));
        assert!(mais_nova("v0.2.6.0", "v0.2.5.0"));
        assert!(mais_nova("20240101", "20221029"));
        assert!(!mais_nova("v1.0.0", "1.0.0"));
        assert!(mais_nova("1.0.0", "1.0.0rc1") == (tokens("1.0.0") > tokens("1.0.0rc1")));
        assert_eq!(esquema_de("b8117"), "build");
        assert_eq!(esquema_de("20221029"), "data");
        assert_eq!(esquema_de("v1.2.0"), "versao");
        let h = "a".repeat(64);
        assert_eq!(linha_de_soma(&format!("{}  *dir/x.iso", h)), Some((h.clone(), "dir/x.iso".into())));
        assert_eq!(linha_de_soma("xyz  a"), None);
        assert!(eh_somas("SHA256SUMS") && eh_somas("x.sha256") && eh_somas("checksums.txt") && !eh_somas("x.zip"));
        assert_eq!(quote("o/repo x"), "o%2Frepo%20x");
        assert!(json::ler(FONTES).unwrap().get("itens").map(lista).unwrap().len() >= 5);
    }
}
