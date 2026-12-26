//! `minivideo-preparar-disco`: cria a partição de dados MV_DADOS.
//!
//! APAGA o disco escolhido. Proteções:
//! - só discos inteiros, graváveis e com pelo menos 8 GiB;
//! - recusa o disco de onde o sistema deu boot (ISO/pendrive MINIVIDEO) e
//!   qualquer disco com partição montada;
//! - mostra modelo, tamanho e partições atuais, e exige digitar
//!   "APAGAR <nome>" (ex.: APAGAR sdb);
//! - exige root (no ISO: sair da interface com Q e escolher [p]);
//! - confere se todas as ferramentas existem antes de começar.
//! Depois: GPT com uma partição ext4 rotulada MV_DADOS, montada em /data.

use crate::comum::{self, py_float, Juntar};
use crate::json::{self, Valor};
use std::io::{BufRead, Write};

pub const ROTULO: &str = "MV_DADOS";
pub const MINIMO_GIB: f64 = 8.0;
const GIB: f64 = 1073741824.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Disco {
    pub nome: String,
    pub caminho: String,
    pub gib: f64,
    pub modelo: String,
    pub conexao: String,
    pub removivel: bool,
    pub ja_mv_dados: bool,
    pub particoes: Vec<String>,
    pub recusa: Vec<String>,
}

/// Executa os comandos que alteram o disco; nos testes, um registro falso.
pub trait Executor {
    fn rodar(&mut self, cmd: &[String], entrada: &[u8]) -> (i32, String);
    fn existe(&self, programa: &str) -> bool;
    fn esperar(&mut self, segundos: u64);
}

pub struct Real;

impl Executor for Real {
    fn rodar(&mut self, cmd: &[String], entrada: &[u8]) -> (i32, String) {
        let c: Vec<&str> = cmd.iter().map(String::as_str).collect();
        let r = comum::rodar(&c, 600.0, Some(entrada), Juntar::Sim);
        (r.codigo.unwrap_or(127), r.texto)
    }
    fn existe(&self, programa: &str) -> bool {
        comum::quem(programa).is_some()
    }
    fn esperar(&mut self, segundos: u64) {
        std::thread::sleep(std::time::Duration::from_secs(segundos));
    }
}

pub fn ler_lsblk() -> Result<Valor, String> {
    let r = comum::rodar(&["lsblk", "-J", "-b", "-o", "NAME,PATH,SIZE,TYPE,RM,RO,MODEL,TRAN,MOUNTPOINTS,LABEL,FSTYPE"],
                         30.0, None, Juntar::Separados);
    match r.codigo {
        Some(0) => json::ler(&r.texto),
        None => Err("lsblk ausente".into()),
        Some(c) => Err(format!("lsblk saiu com {}: {}", c, r.texto.trim())),
    }
}

fn texto(v: &Valor, k: &str) -> String {
    match v.get(k) {
        Some(Valor::Texto(s)) => s.clone(),
        _ => String::new(),
    }
}

/// Liga/desliga: aceita true/false, 0/1 e "0"/"1" (versões antigas do lsblk).
fn ligado(v: &Valor, k: &str) -> bool {
    match v.get(k) {
        Some(Valor::Bool(b)) => *b,
        Some(Valor::Num(n)) => *n != 0.0,
        Some(Valor::Texto(s)) => s == "1" || s == "true",
        _ => false,
    }
}

fn bytes(v: &Valor) -> f64 {
    match v.get("size") {
        Some(Valor::Num(n)) => *n,
        Some(Valor::Texto(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn filhos(v: &Valor) -> &[Valor] {
    match v.get("children") {
        Some(Valor::Lista(l)) => l,
        _ => &[],
    }
}

fn montagens(no: &Valor) -> Vec<String> {
    let mut m: Vec<String> = match no.get("mountpoints") {
        Some(Valor::Lista(l)) => l.iter().filter_map(|x| x.texto()).filter(|x| !x.is_empty()).map(String::from).collect(),
        _ => match no.get("mountpoint") {
            Some(Valor::Texto(s)) if !s.is_empty() => vec![s.clone()],
            _ => vec![],
        },
    };
    for f in filhos(no) {
        m.extend(montagens(f));
    }
    m
}

fn rotulos(no: &Valor) -> Vec<String> {
    let mut r: Vec<String> = ["label", "fstype"].iter().map(|k| texto(no, k)).filter(|x| !x.is_empty()).collect();
    for f in filhos(no) {
        r.extend(rotulos(f));
    }
    r
}

fn arred1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

pub fn discos(lsblk: &Valor) -> Vec<Disco> {
    let lista = match lsblk.get("blockdevices") {
        Some(Valor::Lista(l)) => l.as_slice(),
        _ => &[],
    };
    let mut out = Vec::new();
    for d in lista {
        let nome = texto(d, "name");
        if texto(d, "type") != "disk" || ["zram", "loop", "ram", "sr"].iter().any(|p| nome.starts_with(p)) {
            continue;
        }
        let montado = montagens(d);
        let rot = rotulos(d);
        let mut motivos = Vec::new();
        if ligado(d, "ro") {
            motivos.push("somente leitura".to_string());
        }
        if bytes(d) < MINIMO_GIB * GIB {
            motivos.push(format!("menor que {} GiB", MINIMO_GIB as i64));
        }
        // /live/...: o ISO rodando de um arquivo (Ventoy); VTOYEFI: pendrive Ventoy
        if rot.iter().any(|r| r == "VTOYEFI") {
            motivos.push("é um pendrive Ventoy".into());
        }
        if rot.iter().any(|r| r == "MINIVIDEO" || r == "iso9660")
            || montado.iter().any(|m| m == "/" || m.starts_with("/live/")) {
            motivos.push("é o disco de onde o sistema deu boot".into());
        } else if !montado.is_empty() {
            motivos.push(format!("tem partição montada: {}", montado.join(", ")));
        }
        let caminho = Some(texto(d, "path")).filter(|p| !p.is_empty()).unwrap_or_else(|| format!("/dev/{}", nome));
        let particoes = filhos(d).iter().map(|c| {
            format!("{} {} GiB {} {}", texto(c, "name"), py_float(arred1(bytes(c) / GIB)), texto(c, "fstype"),
                    texto(c, "label")).trim().to_string()
        }).collect();
        out.push(Disco {
            nome: nome.clone(),
            caminho,
            gib: arred1(bytes(d) / GIB),
            modelo: texto(d, "model").trim().to_string(),
            conexao: texto(d, "tran"),
            removivel: ligado(d, "rm"),
            ja_mv_dados: rot.iter().any(|r| r == ROTULO),
            particoes,
            recusa: motivos,
        });
    }
    out
}

/// nvme0n1 → nvme0n1p1; sdb → sdb1
pub fn particao(disco: &str) -> String {
    let p = if disco.ends_with(|c: char| c.is_ascii_digit()) { "p1" } else { "1" };
    format!("{}{}", disco, p)
}

pub fn comandos(disco: &str) -> Vec<(Vec<String>, &'static str)> {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    vec![
        (v(&["wipefs", "-a", disco]), ""),
        (v(&["sfdisk", "--wipe", "always", disco]), "label: gpt\n,,L\n"),
        (v(&["mkfs.ext4", "-F", "-L", ROTULO, &particao(disco)]), ""),
    ]
}

/// Apaga e formata. Toda recusa acontece antes do primeiro comando.
pub fn preparar(nome: &str, confirmacao: &str, ex: &mut dyn Executor, lsblk: &Valor, exigir_root: bool)
    -> Result<String, String> {
    if exigir_root && !comum::eh_root() {
        return Err("precisa de root: saia da interface (Q) e escolha [p]".into());
    }
    let lista = discos(lsblk);
    let alvo = lista.iter().find(|d| d.nome == nome || d.caminho == nome)
        .ok_or_else(|| format!("{} não é um disco inteiro listado (use o nome, ex.: sdb)", nome))?;
    if !alvo.recusa.is_empty() {
        return Err(format!("{}: {}", alvo.nome, alvo.recusa.join("; ")));
    }
    if confirmacao.trim() != format!("APAGAR {}", alvo.nome) {
        return Err(format!("confirmação errada: digite exatamente APAGAR {}", alvo.nome));
    }
    let cmds = comandos(&alvo.caminho);
    let faltam: Vec<&str> = cmds.iter().map(|(c, _)| c[0].as_str()).filter(|p| !ex.existe(p)).collect();
    if !faltam.is_empty() {
        // confere antes de começar: nunca deixa o disco apagado pela metade
        return Err(format!("ferramentas ausentes: {}", faltam.join(", ")));
    }
    for (cmd, entrada) in &cmds {
        let (codigo, saida) = ex.rodar(cmd, entrada.as_bytes());
        if codigo != 0 {
            return Err(format!("{} falhou: {}", cmd.join(" "), comum::cauda(&saida, 400)));
        }
        if cmd[0] == "sfdisk" {
            ex.esperar(2); // o kernel relê a tabela; devtmpfs cria o nó da partição
        }
    }
    Ok(particao(&alvo.caminho))
}

pub fn mostrar(lista: &[Disco]) -> String {
    let mut s = String::new();
    for d in lista {
        let estado = if d.recusa.is_empty() { "PODE PREPARAR".to_string() } else { format!("recusado: {}", d.recusa.join("; ")) };
        let extra = if d.ja_mv_dados { " · já tem MV_DADOS" } else { "" };
        let modelo = if d.modelo.is_empty() { "(sem modelo)" } else { &d.modelo };
        s += &format!("{:<10} {:>8} GiB  {:<6} {}{}{}\n           {}\n", d.nome, py_float(d.gib), d.conexao, modelo,
                      if d.removivel { " · removível" } else { "" }, extra, estado);
        for p in &d.particoes {
            s += &format!("           - {}\n", p);
        }
    }
    s
}

/// Mesmo que o S30minivideo faz no boot: pastas, dono e MINIVIDEO_HOME para a sessão.
pub fn ativar_dados(raiz: &str, env: &str) -> std::io::Result<()> {
    for p in comum::PASTAS {
        std::fs::create_dir_all(format!("{}/{}", raiz, p))?;
    }
    if let Some((uid, gid)) = usuario("minivideo") {
        let mut pilha = vec![raiz.to_string()];
        while let Some(d) = pilha.pop() {
            let _ = std::os::unix::fs::chown(&d, Some(uid), Some(gid));
            if let Ok(it) = std::fs::read_dir(&d) {
                for e in it.flatten() {
                    if e.file_type().map_or(false, |t| t.is_dir()) {
                        pilha.push(e.path().to_string_lossy().into_owned());
                    }
                }
            }
        }
    }
    std::fs::write(env, format!("MINIVIDEO_HOME={}\n", raiz))
}

fn usuario(nome: &str) -> Option<(u32, u32)> {
    comum::ler("/etc/passwd")?.lines().find_map(|l| {
        let p: Vec<&str> = l.split(':').collect();
        (p.len() > 3 && p[0] == nome).then(|| Some((p[2].parse().ok()?, p[3].parse().ok()?)))?
    })
}

const USO: &str = "uso: minivideo-preparar-disco [-h] {listar,preparar} ...";

pub fn main(args: Vec<String>) -> i32 {
    let ajuda = "uso: minivideo-preparar-disco [-h] {listar,preparar} ...\n\n\
                 Cria a partição MV_DADOS (APAGA o disco).\n\n\
                 comandos:\n  listar     discos e se podem ser preparados (não altera nada)\n  \
                 preparar   apaga o disco e cria a partição MV_DADOS\n             \
                 preparar DISCO [--confirmar \"APAGAR <nome>\"]  (sem --confirmar, pede no terminal)";
    let cmd = match args.first().map(String::as_str) {
        Some("-h") | Some("--help") => {
            println!("{}", ajuda);
            return 0;
        }
        Some(c @ ("listar" | "preparar")) => c,
        Some(c) => {
            eprintln!("{}\nminivideo-preparar-disco: erro: comando inválido: {}", USO, c);
            return 2;
        }
        None => {
            eprintln!("{}\nminivideo-preparar-disco: erro: falta o comando (listar ou preparar)", USO);
            return 2;
        }
    };
    let (mut disco, mut conf): (Option<String>, Option<String>) = (None, None);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--confirmar" if cmd == "preparar" => {
                i += 1;
                match args.get(i) {
                    Some(v) => conf = Some(v.clone()),
                    None => {
                        eprintln!("{}\nminivideo-preparar-disco: erro: --confirmar precisa de um texto", USO);
                        return 2;
                    }
                }
            }
            "-h" | "--help" => {
                println!("{}", ajuda);
                return 0;
            }
            a if cmd == "preparar" && disco.is_none() && !a.starts_with('-') => disco = Some(a.to_string()),
            a => {
                if let (Some(v), true) = (a.strip_prefix("--confirmar="), cmd == "preparar") {
                    conf = Some(v.to_string());
                } else {
                    eprintln!("{}\nminivideo-preparar-disco: erro: argumento desconhecido: {}", USO, a);
                    return 2;
                }
            }
        }
        i += 1;
    }
    let lsblk = match ler_lsblk() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("lsblk falhou: {}", e);
            return 1;
        }
    };
    let lista = discos(&lsblk);
    if cmd == "listar" {
        print!("{}", mostrar(&lista));
        return 0;
    }
    let disco = match disco {
        Some(d) => d,
        None => {
            eprintln!("{}\nminivideo-preparar-disco: erro: falta o disco (ex.: sdb)", USO);
            return 2;
        }
    };
    if let Some(alvo) = lista.iter().find(|d| d.nome == disco) {
        print!("{}", mostrar(std::slice::from_ref(alvo)));
    }
    let conf = match conf {
        Some(c) => c,
        None => {
            println!("\nTUDO em {} será APAGADO. Para continuar digite: APAGAR {}", disco, disco);
            print!("> ");
            let _ = std::io::stdout().flush();
            let mut linha = String::new();
            match std::io::stdin().lock().read_line(&mut linha) {
                Ok(0) | Err(_) => {
                    println!(); // sem terminal (ou Ctrl+D): é uma recusa, não um erro
                    String::new()
                }
                Ok(_) => linha.trim_end_matches(['\n', '\r']).to_string(),
            }
        }
    };
    let part = match preparar(&disco, &conf, &mut Real, &lsblk, true) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("recusado: {}", e);
            return 2;
        }
    };
    println!("Pronto: {} (ext4, rótulo {}).", part, ROTULO);
    if !comum::eh_montagem("/data") {
        let _ = std::fs::create_dir_all("/data");
        let r = comum::rodar(&["mount", "-o", "noatime", &part, "/data"], 60.0, None, Juntar::Sim);
        if r.codigo == Some(0) {
            if let Err(e) = ativar_dados("/data/minivideo", "/run/minivideo.env") {
                eprintln!("aviso: /data/minivideo: {}", e);
            }
            println!("Montada em /data. A interface usa /data/minivideo a partir da próxima abertura \
                      (arquivos que estavam na RAM não são movidos).");
        } else {
            eprint!("{}", r.texto);
        }
    }
    0
}

#[cfg(test)]
mod testes {
    use super::*;

    const G: u64 = 1073741824;

    fn lsblk() -> Valor {
        json::ler(&format!(r#"{{"blockdevices": [
          {{"name": "sda", "path": "/dev/sda", "size": {a}, "type": "disk", "rm": false, "ro": false,
           "model": "WDC WD5000", "tran": "sata", "mountpoints": [null], "label": null, "fstype": null,
           "children": [{{"name": "sda1", "size": {a}, "type": "part", "mountpoints": [null],
                          "label": "Windows", "fstype": "ntfs"}}]}},
          {{"name": "sdb", "path": "/dev/sdb", "size": {b}, "type": "disk", "rm": true, "ro": false,
           "model": "SanDisk", "tran": "usb", "mountpoints": [null], "label": null, "fstype": null,
           "children": [{{"name": "sdb1", "size": {c}, "type": "part", "mountpoints": [null],
                          "label": "MINIVIDEO", "fstype": "iso9660"}}]}},
          {{"name": "nvme0n1", "path": "/dev/nvme0n1", "size": {d}, "type": "disk", "rm": false, "ro": false,
           "model": "Samsung 970", "tran": "nvme", "mountpoints": [null], "label": null, "fstype": null,
           "children": [{{"name": "nvme0n1p1", "size": {d}, "type": "part", "mountpoints": ["/mnt/x"],
                          "label": null, "fstype": "ext4"}}]}},
          {{"name": "sdc", "path": "/dev/sdc", "size": {e}, "type": "disk", "rm": true, "ro": false,
           "model": "Velho", "tran": "usb", "mountpoints": [null]}},
          {{"name": "zram0", "path": "/dev/zram0", "size": {f}, "type": "disk", "rm": false, "ro": false}}
        ]}}"#, a = 500 * G, b = 16 * G, c = 2 * G, d = 1000 * G, e = 4 * G, f = 8 * G)).unwrap()
    }

    #[derive(Default)]
    struct Registro {
        chamadas: Vec<(Vec<String>, Vec<u8>)>,
        falhar: Option<&'static str>,
        sem: Option<&'static str>,
    }

    impl Executor for Registro {
        fn rodar(&mut self, cmd: &[String], entrada: &[u8]) -> (i32, String) {
            self.chamadas.push((cmd.to_vec(), entrada.to_vec()));
            if self.falhar == Some(cmd[0].as_str()) { (1, "erro simulado".into()) } else { (0, String::new()) }
        }
        fn existe(&self, p: &str) -> bool {
            self.sem != Some(p)
        }
        fn esperar(&mut self, _: u64) {}
    }

    #[test]
    fn lista_e_motivos_de_recusa() {
        let l = discos(&lsblk());
        let d = |n: &str| l.iter().find(|x| x.nome == n).cloned();
        assert!(d("zram0").is_none());
        assert!(d("sda").unwrap().recusa.is_empty());
        assert_eq!(d("sda").unwrap().particoes, ["sda1 500.0 GiB ntfs Windows"]);
        assert!(d("sdb").unwrap().recusa[0].contains("boot"));
        assert!(d("nvme0n1").unwrap().recusa[0].contains("montada: /mnt/x"));
        assert!(d("sdc").unwrap().recusa[0].contains("menor que 8 GiB"));
        assert_eq!(particao("/dev/nvme0n1"), "/dev/nvme0n1p1");
        assert_eq!(particao("/dev/sda"), "/dev/sda1");
    }

    #[test]
    fn recusa_pendrive_ventoy_e_disco_do_arquivo_iso() {
        let v = json::ler(&format!(r#"{{"blockdevices":[
          {{"name":"sdd","size":{g},"type":"disk","rm":true,"children":[
            {{"name":"sdd1","size":{g},"type":"part","label":"Ventoy","fstype":"exfat","mountpoints":[null]}},
            {{"name":"sdd2","size":33554432,"type":"part","label":"VTOYEFI","fstype":"vfat","mountpoints":[null]}}]}},
          {{"name":"sde","size":{g},"type":"disk","children":[
            {{"name":"sde1","size":{g},"type":"part","fstype":"ntfs","mountpoints":["/live/disco"]}}]}}]}}"#, g = 32 * G)).unwrap();
        let l = discos(&v);
        assert_eq!(l[0].recusa, ["é um pendrive Ventoy"]);
        assert_eq!(l[1].recusa, ["é o disco de onde o sistema deu boot"]);
    }

    #[test]
    fn prepara_com_confirmacao_exata() {
        let mut r = Registro::default();
        assert_eq!(preparar("sda", "APAGAR sda", &mut r, &lsblk(), false), Ok("/dev/sda1".into()));
        let nomes: Vec<&str> = r.chamadas.iter().map(|(c, _)| c[0].as_str()).collect();
        assert_eq!(nomes, ["wipefs", "sfdisk", "mkfs.ext4"]);
        assert_eq!(r.chamadas[1].1, b"label: gpt\n,,L\n");
        assert_eq!(r.chamadas[2].0, ["mkfs.ext4", "-F", "-L", "MV_DADOS", "/dev/sda1"]);
    }

    #[test]
    fn recusas_nao_executam_nada() {
        for (nome, conf, erro) in [("sda", "apagar sda", "confirmação errada"), ("sda", "APAGAR sdb", "confirmação errada"),
                                   ("sdb", "APAGAR sdb", "deu boot"), ("nvme0n1", "APAGAR nvme0n1", "montada"),
                                   ("sda1", "APAGAR sda1", "não é um disco inteiro"),
                                   ("zram0", "APAGAR zram0", "não é um disco inteiro"), ("sda", "", "confirmação errada")] {
            let mut r = Registro::default();
            let e = preparar(nome, conf, &mut r, &lsblk(), false).unwrap_err();
            assert!(e.contains(erro), "{}: {}", nome, e);
            assert!(r.chamadas.is_empty());
        }
    }

    #[test]
    fn falha_no_meio_para_e_informa() {
        let mut r = Registro { falhar: Some("sfdisk"), ..Default::default() };
        let e = preparar("sda", "APAGAR sda", &mut r, &lsblk(), false).unwrap_err();
        assert!(e.starts_with("sfdisk --wipe always /dev/sda falhou: erro simulado"), "{}", e);
        assert_eq!(r.chamadas.len(), 2); // mkfs não roda
    }

    #[test]
    fn ferramenta_ausente_recusa_antes_de_apagar() {
        let mut r = Registro { sem: Some("wipefs"), ..Default::default() };
        assert_eq!(preparar("sda", "APAGAR sda", &mut r, &lsblk(), false).unwrap_err(), "ferramentas ausentes: wipefs");
        assert!(r.chamadas.is_empty());
    }

    #[test]
    fn exige_root() {
        if comum::eh_root() {
            return; // no CI roda sem root; aqui não dá para provar
        }
        let e = preparar("sda", "APAGAR sda", &mut Registro::default(), &lsblk(), true).unwrap_err();
        assert!(e.contains("root"));
    }

    #[test]
    fn ativar_dados_grava_env() {
        let d = std::env::temp_dir().join(format!("mv-dados-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let raiz = d.join("data/minivideo").to_string_lossy().into_owned();
        let env = d.join("minivideo.env").to_string_lossy().into_owned();
        std::fs::create_dir_all(&d).unwrap();
        ativar_dados(&raiz, &env).unwrap();
        assert_eq!(std::fs::read_to_string(&env).unwrap(), format!("MINIVIDEO_HOME={}\n", raiz));
        assert!(d.join("data/minivideo/Ferramentas").is_dir());
    }

    #[test]
    fn lsblk_antigo_com_textos() {
        let v = json::ler(r#"{"blockdevices":[{"name":"sdb","size":"17179869184","type":"disk","rm":"1","ro":"0",
                             "mountpoint":"/media/x"}]}"#).unwrap();
        let d = &discos(&v)[0];
        assert!(d.removivel && d.caminho == "/dev/sdb");
        assert_eq!(d.recusa, ["tem partição montada: /media/x"]);
    }
}
