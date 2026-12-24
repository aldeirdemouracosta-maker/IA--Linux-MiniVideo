//! Peças comuns: executar comandos com tempo limite, ler arquivos, procurar no PATH,
//! pasta de trabalho, datas e números no mesmo formato do Python.

use std::fs;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PASTAS: [&str; 7] = ["Projetos", "Midia", "Modelos", "Ferramentas", "Saidas", "Jobs", "Logs"];
pub const MODELOS_DO_SISTEMA: &str = "/usr/share/minivideo/modelos";
const SESSAO_ENV: &str = "/run/minivideo.env";

#[repr(C)]
pub struct Tm {
    pub seg: i32,
    pub min: i32,
    pub hora: i32,
    pub dia: i32,
    pub mes: i32,
    pub ano: i32,
    pub dsem: i32,
    pub dano: i32,
    pub dst: i32,
    pub gmtoff: i64,
    pub zona: *const i8,
}

#[repr(C)]
struct Statvfs {
    f_bsize: u64,
    f_frsize: u64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_favail: u64,
    f_fsid: u64,
    f_flag: u64,
    f_namemax: u64,
    spare: [i32; 6],
}

extern "C" {
    fn pipe(fds: *mut i32) -> i32;
    fn kill(pid: i32, sinal: i32) -> i32;
    fn access(caminho: *const i8, modo: i32) -> i32;
    fn geteuid() -> u32;
    fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
    fn statvfs(caminho: *const i8, buf: *mut Statvfs) -> i32;
}

pub fn eh_root() -> bool {
    unsafe { geteuid() == 0 }
}

pub fn gravavel(p: &str) -> bool {
    let c = std::ffi::CString::new(p).unwrap_or_default();
    unsafe { access(c.as_ptr(), 2) == 0 }
}

/// (livre, total) em bytes, como `shutil.disk_usage`.
pub fn uso_do_disco(p: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(p).ok()?;
    let mut s: Statvfs = unsafe { std::mem::zeroed() };
    if unsafe { statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some((s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))
}

pub fn ler(caminho: &str) -> Option<String> {
    fs::read(caminho).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Conteúdo sem espaços nas pontas; vazio se não der para ler.
pub fn ler_limpo(caminho: &str) -> String {
    ler(caminho).map(|t| t.trim().to_string()).unwrap_or_default()
}

/// Caminho do executável no PATH (como `shutil.which`).
pub fn quem(nome: &str) -> Option<String> {
    if nome.contains('/') {
        return executavel(nome).then(|| nome.to_string());
    }
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':').filter(|d| !d.is_empty()).map(|d| format!("{}/{}", d.trim_end_matches('/'), nome))
        .find(|c| executavel(c))
}

fn executavel(c: &str) -> bool {
    fs::metadata(c).map_or(false, |m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `basename(realpath(p))`, se `p` existir.
pub fn nome_do_destino(p: &str) -> Option<String> {
    let r = fs::canonicalize(p).ok()?;
    r.file_name().map(|n| n.to_string_lossy().into_owned())
}

#[derive(Debug, Clone)]
pub struct Saida {
    /// `None`: o programa não existe. -999: tempo limite. -998: não abriu. Sinal: negativo (como no Python).
    pub codigo: Option<i32>,
    pub texto: String,
    pub segundos: f64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Juntar {
    /// stdout e stderr no mesmo cano, na ordem em que saem.
    Sim,
    /// stdout inteiro e depois stderr (como `out.stdout + out.stderr`).
    Separados,
}

fn cano() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    unsafe { Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

fn ler_tudo(fd: OwnedFd) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut f = fs::File::from(fd);
        let mut v = Vec::new();
        let _ = f.read_to_end(&mut v);
        v
    })
}

/// Executa sem shell, com tempo limite; nunca entra em pânico nem trava.
/// O comando roda num grupo de processos próprio: no tempo limite, o grupo inteiro é encerrado.
pub fn rodar(cmd: &[&str], limite_s: f64, entrada: Option<&[u8]>, juntar: Juntar) -> Saida {
    let t0 = Instant::now();
    let seg = |t0: Instant| (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    if cmd.is_empty() || quem(cmd[0]).is_none() {
        let nome = cmd.first().copied().unwrap_or("");
        return Saida { codigo: None, texto: format!("{} ausente", nome), segundos: 0.0 };
    }
    let mut c = Command::new(cmd[0]);
    c.args(&cmd[1..]).process_group(0);
    c.stdin(if entrada.is_some() { Stdio::piped() } else { Stdio::null() });
    let (leitores, falhou) = match juntar {
        Juntar::Sim => match cano() {
            Some((l, e)) => {
                let e2 = e.try_clone();
                match e2 {
                    Ok(e2) => {
                        c.stdout(Stdio::from(e)).stderr(Stdio::from(e2));
                        (vec![l], false)
                    }
                    Err(_) => (vec![], true),
                }
            }
            None => (vec![], true),
        },
        Juntar::Separados => match (cano(), cano()) {
            (Some((l1, e1)), Some((l2, e2))) => {
                c.stdout(Stdio::from(e1)).stderr(Stdio::from(e2));
                (vec![l1, l2], false)
            }
            _ => (vec![], true),
        },
    };
    if falhou {
        return Saida { codigo: Some(-998), texto: "sem cano para a saída".into(), segundos: 0.0 };
    }
    let mut filho = match c.spawn() {
        Ok(f) => f,
        Err(e) => return Saida { codigo: Some(-998), texto: e.to_string(), segundos: seg(t0) },
    };
    drop(c); // fecha as pontas de escrita que ficaram neste processo
    let fios: Vec<_> = leitores.into_iter().map(ler_tudo).collect();
    if let (Some(dados), Some(mut sin)) = (entrada, filho.stdin.take()) {
        let dados = dados.to_vec();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = sin.write_all(&dados);
        });
    }
    let limite = Duration::from_secs_f64(limite_s.max(0.0));
    let pid = filho.id() as i32;
    let mut esgotou = false;
    let status = loop {
        match filho.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(_) => break None,
        }
        if t0.elapsed() >= limite {
            unsafe { kill(-pid, 9) };
            esgotou = true;
            break filho.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // Um neto que herdou o cano (ex.: "cmd &") seguraria a leitura: o limite vale até o fim da saída.
    while !esgotou && !fios.iter().all(|f| f.is_finished()) {
        if t0.elapsed() >= limite {
            unsafe { kill(-pid, 9) };
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut bytes = Vec::new();
    for f in fios {
        bytes.extend(f.join().unwrap_or_default());
    }
    let mut texto = String::from_utf8_lossy(&bytes).into_owned();
    let codigo = if esgotou {
        texto.push_str(&format!("\n(tempo limite de {:.0} s)", limite_s));
        -999
    } else {
        match status {
            Some(st) => st.code().unwrap_or_else(|| -st.signal().unwrap_or(0)),
            None => -998,
        }
    };
    Saida { codigo: Some(codigo), texto, segundos: seg(t0) }
}

/// Últimos `n` caracteres (como `texto[-n:]`).
pub fn cauda(texto: &str, n: usize) -> String {
    let total = texto.chars().count();
    if total <= n { texto.to_string() } else { texto.chars().skip(total - n).collect() }
}

/// Primeiros `n` caracteres (como `texto[:n]`).
pub fn inicio(texto: &str, n: usize) -> String {
    texto.chars().take(n).collect()
}

/// Pasta de trabalho: MINIVIDEO_HOME, depois /run/minivideo.env, depois /data/minivideo, senão ~/MiniVideo.
pub fn raiz_padrao() -> String {
    if let Ok(v) = std::env::var("MINIVIDEO_HOME") {
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(t) = ler(SESSAO_ENV) {
        for l in t.lines() {
            if let Some(v) = l.strip_prefix("MINIVIDEO_HOME=") {
                let v = v.trim().trim_matches('"');
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    if eh_montagem("/data") && gravavel("/data") {
        return "/data/minivideo".into();
    }
    let casa = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    format!("{}/MiniVideo", casa.trim_end_matches('/'))
}

pub fn eh_montagem(p: &str) -> bool {
    ler("/proc/mounts").map_or(false, |t| t.lines().any(|l| l.split_whitespace().nth(1) == Some(p)))
}

/// Cria as pastas da área de trabalho e devolve a raiz absoluta.
pub fn preparar_area(raiz: Option<&str>) -> std::io::Result<String> {
    let raiz = raiz.map(String::from).unwrap_or_else(raiz_padrao);
    let raiz = if raiz.starts_with('/') {
        raiz
    } else {
        std::env::current_dir()?.join(&raiz).to_string_lossy().into_owned()
    };
    for p in PASTAS {
        fs::create_dir_all(format!("{}/{}", raiz, p))?;
    }
    Ok(raiz)
}

pub fn agora_s() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Data e hora local (TZ do sistema).
pub fn hora_local() -> Tm {
    let t = agora_s() as i64;
    let mut tm: Tm = unsafe { std::mem::zeroed() };
    unsafe { localtime_r(&t, &mut tm) };
    tm
}

pub fn carimbo_local(tm: &Tm, iso: bool) -> String {
    if iso {
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.ano + 1900, tm.mes + 1, tm.dia, tm.hora, tm.min, tm.seg)
    } else {
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", tm.ano + 1900, tm.mes + 1, tm.dia, tm.hora, tm.min, tm.seg)
    }
}

/// Agora em UTC no formato de `datetime.now(timezone.utc).isoformat()`.
pub fn agora_utc_iso() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let s = d.as_secs() as i64;
    let (dias, resto) = (s.div_euclid(86400), s.rem_euclid(86400));
    let (a, m, dia) = civil(dias);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}+00:00", a, m, dia, resto / 3600, resto % 3600 / 60, resto % 60,
            d.subsec_micros())
}

/// Dias desde 1970-01-01 → (ano, mês, dia) — algoritmo de Howard Hinnant.
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// `round(x, casas)` com o resultado impresso como o `repr` do Python (16.0, 15.6, 0.25).
pub fn arred(x: f64, casas: i32) -> f64 {
    // pela formatação decimal exata, como o round() do Python (e não (x*10^n).round())
    format!("{:.*}", casas.max(0) as usize, x).parse().unwrap_or(x)
}

pub fn py_float(x: f64) -> String {
    if x.is_finite() && x == x.trunc() && x.abs() < 1e16 {
        format!("{:.1}", x)
    } else {
        format!("{}", x)
    }
}

/// Versão do kernel (como `platform.release()`).
pub fn kernel() -> String {
    ler_limpo("/proc/sys/kernel/osrelease")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn rodar_nunca_falha() {
        assert_eq!(rodar(&["comando-que-nao-existe-xyz"], 5.0, None, Juntar::Sim).codigo, None);
        let r = rodar(&["sh", "-c", "echo oi; echo erro >&2; exit 3"], 5.0, None, Juntar::Separados);
        assert_eq!(r.codigo, Some(3));
        assert_eq!(r.texto, "oi\nerro\n");
        let t0 = Instant::now();
        let r = rodar(&["sh", "-c", "sleep 5; echo nunca"], 0.5, None, Juntar::Sim);
        assert_eq!(r.codigo, Some(-999));
        assert!(t0.elapsed() < Duration::from_secs(3), "o neto (sleep) segurou o cano");
        let r = rodar(&["cat"], 5.0, Some(b"entrada\n"), Juntar::Sim);
        assert_eq!((r.codigo, r.texto.as_str()), (Some(0), "entrada\n"));
    }

    #[test]
    fn datas_e_numeros() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20811), (2026, 12, 24));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(py_float(16.0), "16.0");
        assert_eq!(py_float(arred(15.63, 1)), "15.6");
        assert_eq!(cauda("abcdef", 2), "ef");
        assert_eq!(inicio("ação", 2), "aç");
    }
}
