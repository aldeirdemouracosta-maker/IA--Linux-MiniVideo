//! Pastas de trabalho e navegação (mesmas regras de minivideo_agents.workspace e
//! minivideo_ui.model): a navegação nunca sai da raiz do workspace.

use std::fs;
use std::path::{Path, PathBuf};

pub const PASTAS: [&str; 7] = ["Projetos", "Midia", "Modelos", "Ferramentas", "Saidas", "Jobs", "Logs"];
const SESSAO_ENV: &str = "/run/minivideo.env";

extern "C" {
    fn access(caminho: *const std::os::raw::c_char, modo: i32) -> i32;
}

fn gravavel(p: &str) -> bool {
    let c = std::ffi::CString::new(p).unwrap_or_default();
    unsafe { access(c.as_ptr(), 2) == 0 }
}

/// Ponto de montagem e tipo do sistema de arquivos que contém `caminho` (/proc/mounts).
fn montagem(caminho: &str) -> Option<(String, String)> {
    let texto = fs::read_to_string("/proc/mounts").ok()?;
    let mut melhor: Option<(String, String)> = None;
    for linha in texto.lines() {
        let p: Vec<&str> = linha.split_whitespace().collect();
        if p.len() < 3 {
            continue;
        }
        let mnt = p[1];
        let dentro = caminho == mnt || caminho.starts_with(&format!("{}/", mnt.trim_end_matches('/')));
        if dentro && melhor.as_ref().map_or(true, |(m, _)| mnt.len() >= m.len()) {
            melhor = Some((mnt.to_string(), p[2].to_string()));
        }
    }
    melhor
}

pub fn raiz_padrao() -> String {
    if let Ok(v) = std::env::var("MINIVIDEO_HOME") {
        if !v.is_empty() {
            return v;
        }
    }
    if let Ok(t) = fs::read_to_string(SESSAO_ENV) {
        for l in t.lines() {
            if let Some(v) = l.strip_prefix("MINIVIDEO_HOME=") {
                let v = v.trim().trim_matches('"');
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    if montagem("/data").map_or(false, |(m, _)| m == "/data") && gravavel("/data") {
        return "/data/minivideo".into();
    }
    let casa = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    format!("{}/MiniVideo", casa.trim_end_matches('/'))
}

fn absoluto(p: &str) -> String {
    let pb = PathBuf::from(p);
    let pb = if pb.is_absolute() { pb } else { std::env::current_dir().unwrap_or_default().join(pb) };
    // normaliza "." e ".." sem resolver links (como os.path.abspath)
    let mut partes: Vec<String> = Vec::new();
    for c in pb.components() {
        match c {
            std::path::Component::ParentDir => {
                partes.pop();
            }
            std::path::Component::Normal(s) => partes.push(s.to_string_lossy().into()),
            _ => {}
        }
    }
    format!("/{}", partes.join("/"))
}

pub struct Workspace {
    pub raiz: String,
}

impl Workspace {
    pub fn novo(raiz: Option<&str>) -> Workspace {
        let raiz = absoluto(&raiz.map(String::from).unwrap_or_else(raiz_padrao));
        for f in PASTAS {
            let _ = fs::create_dir_all(Path::new(&raiz).join(f));
        }
        Workspace { raiz }
    }

    pub fn pasta(&self, nome: &str) -> String {
        format!("{}/{}", self.raiz, nome)
    }

    /// Falso quando a pasta está em RAM (tmpfs/rootfs do ISO): some ao desligar.
    pub fn persistente(&self) -> bool {
        let real = fs::canonicalize(&self.raiz).map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| self.raiz.clone());
        match montagem(&real) {
            Some((_, tipo)) => !matches!(tipo.as_str(), "tmpfs" | "rootfs" | "ramfs"),
            None => true,
        }
    }

    /// Pastas bin/ das ferramentas atualizadas pela tecla U, na frente do PATH.
    pub fn ativar_path(&self) {
        let base = Path::new(&self.raiz).join("Ferramentas");
        let mut extras: Vec<String> = fs::read_dir(&base).into_iter().flatten().flatten()
            .map(|e| e.path().join("atual").join("bin"))
            .filter(|p| p.is_dir())
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        extras.sort();
        let atual = std::env::var("PATH").unwrap_or_default();
        let ja: Vec<&str> = atual.split(':').collect();
        extras.retain(|e| !ja.contains(&e.as_str()));
        if !extras.is_empty() {
            std::env::set_var("PATH", format!("{}:{}", extras.join(":"), atual));
        }
    }
}

const TIPOS: [(&str, &[&str]); 6] = [
    ("vídeo", &[".mp4", ".mkv", ".mov", ".webm", ".avi", ".m4v", ".ts"]),
    ("áudio", &[".wav", ".mp3", ".flac", ".ogg", ".opus", ".m4a", ".aac"]),
    ("imagem", &[".png", ".jpg", ".jpeg", ".webp", ".bmp"]),
    ("legenda", &[".srt", ".vtt", ".ass"]),
    ("modelo", &[".gguf", ".bin", ".param", ".safetensors"]),
    ("log", &[".jsonl", ".log", ".csv", ".json", ".txt"]),
];

pub fn tipo_de(nome: &str, pasta: bool) -> &'static str {
    if pasta {
        return "pasta";
    }
    // como os.path.splitext: ".bashrc" não tem extensão
    let base = nome.trim_start_matches('.');
    let ext = match base.rfind('.') {
        Some(i) => base[i..].to_lowercase(),
        None => return "arquivo",
    };
    TIPOS.iter().find(|(_, exts)| exts.contains(&ext.as_str())).map(|(k, _)| *k).unwrap_or("arquivo")
}

pub fn tamanho_humano(n: Option<u64>) -> String {
    let Some(n) = n else { return String::new() };
    if n < 1024 {
        return format!("{} B", n);
    }
    let mut v = n as f64 / 1024.0;
    for unidade in ["KB", "MB"] {
        if v < 1024.0 {
            return format!("{:.1} {}", v, unidade);
        }
        v /= 1024.0;
    }
    format!("{:.1} GB", v)
}

#[derive(Clone, Debug)]
pub struct Item {
    pub nome: String,
    pub caminho: String,
    pub pasta: bool,
    pub tamanho: Option<u64>,
}

impl Item {
    pub fn tipo(&self) -> &'static str {
        tipo_de(&self.nome, self.pasta)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Painel {
    Pastas,
    Arquivos,
}

pub struct Navegador {
    pub raiz: String,
    pub painel: Painel,
    pub pasta_idx: usize,
    pub atual: String,
    pub sel: usize,
    pub itens: Vec<Item>,
}

fn real(p: &str) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))
}

fn nome_valido(nome: &str) -> bool {
    let n = nome.chars().count();
    (1..=80).contains(&n) && nome != "." && nome != ".."
        && nome.chars().all(|c| c.is_alphanumeric() || "_ .()-".contains(c))
}

impl Navegador {
    pub fn novo(ws: &Workspace) -> Navegador {
        let mut n = Navegador { raiz: ws.raiz.clone(), painel: Painel::Pastas, pasta_idx: 1,
                                atual: ws.pasta(PASTAS[1]), sel: 0, itens: Vec::new() };
        n.atualizar();
        n
    }

    fn topo(&self) -> String {
        format!("{}/{}", self.raiz, PASTAS[self.pasta_idx])
    }

    pub fn atualizar(&mut self) {
        let mut itens: Vec<Item> = fs::read_dir(&self.atual).into_iter().flatten().flatten().filter_map(|e| {
            let nome = e.file_name().to_string_lossy().to_string();
            if nome.starts_with('.') {
                return None;
            }
            let caminho = format!("{}/{}", self.atual, nome);
            let meta = fs::metadata(&caminho).ok(); // segue links, como os.path.isdir
            let pasta = meta.as_ref().map_or(false, |m| m.is_dir());
            let tamanho = if pasta { None } else { meta.map(|m| m.len()) };
            Some(Item { nome, caminho, pasta, tamanho })
        }).collect();
        itens.sort_by(|a, b| (!a.pasta, a.nome.to_lowercase()).cmp(&(!b.pasta, b.nome.to_lowercase())));
        self.itens = itens;
        self.sel = self.sel.min(self.itens.len().saturating_sub(1));
    }

    pub fn selecionado(&self) -> Option<&Item> {
        if self.painel == Painel::Arquivos { self.itens.get(self.sel) } else { None }
    }

    pub fn relativo(&self) -> String {
        match self.atual.strip_prefix(&format!("{}/", self.raiz)) {
            Some(r) => r.to_string(),
            None => ".".into(),
        }
    }

    pub fn mover(&mut self, delta: i64) {
        if self.painel == Painel::Pastas {
            self.pasta_idx = (self.pasta_idx as i64 + delta).clamp(0, PASTAS.len() as i64 - 1) as usize;
            self.atual = self.topo();
            self.sel = 0;
            self.atualizar();
        } else if !self.itens.is_empty() {
            self.sel = (self.sel as i64 + delta).clamp(0, self.itens.len() as i64 - 1) as usize;
        }
    }

    pub fn alternar(&mut self) {
        self.painel = if self.painel == Painel::Pastas { Painel::Arquivos } else { Painel::Pastas };
    }

    /// Entra na pasta; para arquivo, devolve o item (a tela decide o que fazer).
    pub fn entrar(&mut self) -> Option<Item> {
        if self.painel == Painel::Pastas {
            self.painel = Painel::Arquivos;
            return None;
        }
        let e = self.selecionado()?.clone();
        if e.pasta {
            self.atual = e.caminho;
            self.sel = 0;
            self.atualizar();
            return None;
        }
        Some(e)
    }

    pub fn voltar(&mut self) {
        if real(&self.atual) == real(&self.topo()) {
            self.painel = Painel::Pastas;
            return;
        }
        let p = Path::new(&self.atual);
        let nome = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.atual = p.parent().map(|q| q.to_string_lossy().to_string()).unwrap_or_else(|| self.raiz.clone());
        self.atualizar();
        self.sel = self.itens.iter().position(|e| e.nome == nome).unwrap_or(0);
    }

    pub fn nova_pasta(&mut self, nome: &str) -> Result<String, String> {
        let nome = nome.trim();
        if !nome_valido(nome) {
            return Err("nome inválido: use letras, números, espaço, '.', '-', '_' ou parênteses".into());
        }
        let caminho = format!("{}/{}", self.atual, nome);
        if Path::new(&caminho).exists() {
            return Err("já existe um item com esse nome".into());
        }
        fs::create_dir_all(&caminho).map_err(|e| e.to_string())?;
        self.atualizar();
        self.sel = self.itens.iter().position(|e| e.nome == nome).unwrap_or(0);
        Ok(caminho)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn ws_temp(nome: &str) -> Workspace {
        let d = std::env::temp_dir().join(format!("mv-ui-{}-{}", nome, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        Workspace::novo(Some(d.to_str().unwrap()))
    }

    #[test]
    fn comeca_em_midia_e_nao_sai_da_raiz() {
        let ws = ws_temp("raiz");
        let mut n = Navegador::novo(&ws);
        assert_eq!((n.relativo().as_str(), n.painel), ("Midia", Painel::Pastas));
        n.entrar();
        n.voltar();
        assert_eq!((n.relativo().as_str(), n.painel), ("Midia", Painel::Pastas));
        n.mover(-10);
        assert_eq!(n.relativo(), "Projetos");
        n.mover(10);
        assert_eq!(n.relativo(), "Logs");
        let _ = fs::remove_dir_all(&ws.raiz);
    }

    #[test]
    fn subpastas_e_nova_pasta() {
        let ws = ws_temp("sub");
        let mut n = Navegador::novo(&ws);
        n.alternar();
        n.nova_pasta("Aula 01").unwrap();
        assert_eq!(n.selecionado().map(|e| (e.nome.as_str(), e.tipo())), Some(("Aula 01", "pasta")));
        n.entrar();
        assert_eq!(n.relativo(), "Midia/Aula 01");
        n.voltar();
        assert_eq!((n.relativo().as_str(), n.selecionado().unwrap().nome.as_str()), ("Midia", "Aula 01"));
        for ruim in ["../fora", "a/b", "", ".."] {
            assert!(n.nova_pasta(ruim).is_err(), "{}", ruim);
        }
        let _ = fs::remove_dir_all(&ws.raiz);
    }

    #[test]
    fn tipos_e_tamanhos() {
        assert_eq!(tipo_de("x.MP4", false), "vídeo");
        assert_eq!(tipo_de("m.gguf", false), "modelo");
        assert_eq!(tipo_de("d", true), "pasta");
        assert_eq!(tipo_de("a.xyz", false), "arquivo");
        assert_eq!(tipo_de("semext", false), "arquivo");
        assert_eq!(tamanho_humano(Some(512)), "512 B");
        assert_eq!(tamanho_humano(Some(2048)), "2.0 KB");
        assert_eq!(tamanho_humano(Some(259319)), "253.2 KB");
        assert_eq!(tamanho_humano(Some(5 << 30)), "5.0 GB");
        assert_eq!(tamanho_humano(None), "");
    }
}
