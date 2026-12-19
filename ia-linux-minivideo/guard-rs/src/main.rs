//! `minivideo-guard` — Hardware Safety Guard do IA-Linux MiniVideo (somente leitura, sem root).
//!
//! Comandos (os mesmos da versão Python, mais `config` e `avaliar`, usados pela camada Python):
//!   detect | sample [--json]          GPUs e sensores (AMD pelo sysfs, NVIDIA pelo nvidia-smi)
//!   watch [--interval s] [--count n]  monitora e mostra decisões, sem agir
//!   run --job-id X [...] -- cmd ...   executa um job protegido (pausa/encerra o job, nunca o hardware)
//!   default-config                    configuração padrão (JSON)
//!   config [--arquivo F | --stdin]    junta um JSON ao padrão e valida
//!   avaliar                           stdin {config, estado, leitura:{metrics}} → {decisao, estado}

mod acoes;
mod json;
mod politica;
mod sensores;

use acoes::{ControleProcesso, Despachante, LogJob};
use json::Valor;
use politica::{Estado, Politica, NIVEIS};
use sensores::{Amdgpu, Backend, Dispositivo, Leitura, Nvidia, METRICAS};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static INTERROMPIDO: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn signal(sinal: i32, tratador: usize) -> usize;
}

extern "C" fn ao_interromper(_: i32) {
    INTERROMPIDO.store(true, Ordering::SeqCst);
}

fn tratar_ctrl_c() {
    unsafe {
        signal(2, ao_interromper as extern "C" fn(i32) as usize); // SIGINT
        signal(15, ao_interromper as extern "C" fn(i32) as usize); // SIGTERM
    }
}

#[derive(Default)]
struct Opcoes {
    backend: String,
    device: Option<String>,
    sysfs: String,
    json: bool,
    interval: f64,
    count: Option<u64>,
    config: Option<String>,
    job_id: Option<String>,
    log_dir: String,
    permitir_sem_gpu: bool,
    verbose: bool,
    arquivo: Option<String>,
    stdin: bool,
    comando: Vec<String>,
}

const AJUDA: &str = "uso: minivideo-guard {detect|sample|watch|run|default-config|config|avaliar} [opções]
  --backend auto|amdgpu|nvidia   --device amdgpu:card0|card0|nvidia:0   --json
  watch: --interval S --count N --config F --job-id X --log-dir D
  run:   --job-id X [--interval S] [--config F] [--log-dir D] [--permitir-sem-gpu] [--verbose] -- comando ...
  config: [--arquivo F | --stdin]     avaliar: JSON na entrada padrão
Hardware Safety Guard do IA-Linux MiniVideo: só lê sensores; age sobre o job, nunca sobre o hardware.";

fn ler_opcoes(args: &[String]) -> Result<Opcoes, String> {
    let mut o = Opcoes { backend: "auto".into(), sysfs: "/sys".into(), interval: 2.0, log_dir: "guard-logs".into(),
                         ..Default::default() };
    let mut i = 0;
    let valor = |i: &mut usize, nome: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| format!("{} precisa de um valor", nome))
    };
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--" => {
                o.comando = args[i + 1..].to_vec();
                break;
            }
            "--backend" => {
                o.backend = valor(&mut i, a)?;
                if !["auto", "amdgpu", "nvidia"].contains(&o.backend.as_str()) {
                    return Err(format!("--backend inválido: {}", o.backend));
                }
            }
            "--device" => o.device = Some(valor(&mut i, a)?),
            "--sysfs-root" => o.sysfs = valor(&mut i, a)?,
            "--json" => o.json = true,
            "--interval" => o.interval = valor(&mut i, a)?.parse().map_err(|_| "--interval precisa ser número")?,
            "--count" => o.count = Some(valor(&mut i, a)?.parse().map_err(|_| "--count precisa ser inteiro")?),
            "--config" => o.config = Some(valor(&mut i, a)?),
            "--job-id" => o.job_id = Some(valor(&mut i, a)?),
            "--log-dir" => o.log_dir = valor(&mut i, a)?,
            "--permitir-sem-gpu" => o.permitir_sem_gpu = true,
            "--verbose" => o.verbose = true,
            "--arquivo" => o.arquivo = Some(valor(&mut i, a)?),
            "--stdin" => o.stdin = true,
            outro => return Err(format!("opção desconhecida: {}", outro)),
        }
        i += 1;
    }
    if o.interval < 0.0 {
        return Err("--interval não pode ser negativo".into());
    }
    Ok(o)
}

fn pares(o: &Opcoes) -> Vec<(Box<dyn Backend>, Dispositivo)> {
    let mut backends: Vec<Box<dyn Backend>> = Vec::new();
    if o.backend == "auto" || o.backend == "amdgpu" {
        backends.push(Box::new(Amdgpu { sysfs: PathBuf::from(&o.sysfs) }));
    }
    if o.backend == "auto" || o.backend == "nvidia" {
        backends.push(Box::new(Nvidia::novo()));
    }
    let mut out = Vec::new();
    for b in backends {
        for d in b.descobrir() {
            let escolhido = match &o.device {
                None => true,
                Some(x) => d.id == *x || d.id.ends_with(&format!(":{}", x)),
            };
            if escolhido {
                // cada par precisa do próprio backend: recria (é barato, só guarda caminhos)
                let b2: Box<dyn Backend> = match b.nome() {
                    "amdgpu" => Box::new(Amdgpu { sysfs: PathBuf::from(&o.sysfs) }),
                    _ => Box::new(Nvidia::novo()),
                };
                out.push((b2, d));
            }
        }
    }
    out
}

fn unidade(k: &str) -> &'static str {
    for (sufixo, u) in [("_c", "°C"), ("_pct", "%"), ("_mib", "MiB"), ("_w", "W"), ("_rpm", "RPM"), ("_mhz", "MHz")] {
        if k.ends_with(sufixo) {
            return u;
        }
    }
    ""
}

fn ler_config(o: &Opcoes) -> Result<Valor, String> {
    let base = politica::config_padrao();
    match &o.config {
        None => Ok(base),
        Some(f) => {
            let t = std::fs::read_to_string(f).map_err(|e| format!("{}: {}", f, e))?;
            politica::mesclar(base, &json::ler(&t)?)
        }
    }
}

fn cmd_detect(o: &Opcoes) -> u8 {
    let ps = pares(o);
    if o.json {
        let lista = ps.iter().map(|(b, d)| {
            let mut v = d.json();
            v.set("sensores_indisponiveis", Valor::textos(b.ler(d).indisponiveis()));
            v
        }).collect();
        println!("{}", Valor::Lista(lista).escrever_bonito());
        return 0;
    }
    if ps.is_empty() {
        println!("Nenhuma GPU AMD (sysfs) ou NVIDIA (nvidia-smi) encontrada.");
        return 1;
    }
    for (b, d) in &ps {
        let l = b.ler(d);
        let o = |v: &Option<String>| v.clone().unwrap_or_else(|| "None".into());
        println!("{}: vendor={} device={} slot={} driver={} {}", d.id, d.vendor, o(&d.pci_device), o(&d.pci_slot),
                 o(&d.driver), d.name.clone().unwrap_or_default());
        let ind = l.indisponiveis();
        let disp: Vec<&str> = METRICAS.iter().copied().filter(|k| !ind.contains(k)).collect();
        println!("  sensores disponíveis:   {}", if disp.is_empty() { "nenhum".into() } else { disp.join(", ") });
        println!("  sensores indisponíveis: {}", if ind.is_empty() { "nenhum".into() } else { ind.join(", ") });
        for e in &l.erros {
            println!("  aviso: {}", e);
        }
    }
    0
}

fn imprimir_leitura(l: &Leitura) {
    println!("[{}]", l.device_id);
    for (k, v) in &l.metricas {
        let mostrado = match v {
            None => "indisponível".to_string(),
            Some(x) => format!("{:.1} {}", x, unidade(k)).trim_end().to_string(),
        };
        println!("  {:<16} {}", k, mostrado);
    }
    for e in &l.erros {
        println!("  aviso: {}", e);
    }
}

fn cmd_sample(o: &Opcoes) -> u8 {
    let ps = pares(o);
    if ps.is_empty() {
        eprintln!("Nenhuma GPU encontrada.");
        return 1;
    }
    let leituras: Vec<Leitura> = ps.iter().map(|(b, d)| b.ler(d)).collect();
    if o.json {
        println!("{}", Valor::Lista(leituras.iter().map(Leitura::json).collect()).escrever_bonito());
    } else {
        leituras.iter().for_each(imprimir_leitura);
    }
    0
}

fn um_par(o: &Opcoes) -> Option<(Box<dyn Backend>, Dispositivo)> {
    let mut ps = pares(o);
    if ps.len() > 1 && o.device.is_none() {
        eprintln!("Várias GPUs; monitorando {}. Use --device para escolher.", ps[0].1.id);
    }
    if ps.is_empty() { None } else { Some(ps.remove(0)) }
}

fn relatar(l: &Leitura, d: &politica::Decisao, eventos: &[Valor]) {
    let borda = l.get("temp_edge_c").map(|t| format!("{:.0}°C", t)).unwrap_or_else(|| "n/d".into());
    let mut linha = format!("nível={:<8} borda={}", NIVEIS[d.nivel], borda);
    if !d.motivos.is_empty() {
        linha += &format!("  {}", d.motivos.join("; "));
    }
    for e in eventos {
        let ok = e.get("ok") == Some(&Valor::Bool(true));
        linha += &format!("  [ação {} ok={}]", e.get("acao").and_then(Valor::texto).unwrap_or("?"), if ok { "True" } else { "False" });
    }
    println!("{}", linha);
}

/// Uma amostra: lê, decide, age (se houver controle) e registra no log do job.
fn passo(b: &dyn Backend, dev: &Dispositivo, pol: &mut Politica, controle: Option<(&mut Despachante, &mut dyn acoes::ControleJob)>,
         log: Option<&LogJob>) -> (Leitura, politica::Decisao, Vec<Valor>) {
    let l = b.ler(dev);
    let d = pol.avaliar(&l);
    let eventos = match controle {
        Some((desp, c)) => desp.aplicar(c, &d),
        None => Vec::new(),
    };
    if let Some(log) = log {
        log.escrever("amostra", vec![("leitura".into(), l.json()), ("decisao".into(), d.json())]);
        if d.mudou() {
            if let Valor::Obj(p) = d.json() {
                log.escrever("transicao", p);
            }
        }
        for e in &eventos {
            if let Valor::Obj(p) = e.clone() {
                log.escrever("acao", p);
            }
        }
    }
    (l, d, eventos)
}

fn cmd_watch(o: &Opcoes) -> Result<u8, String> {
    let Some((b, dev)) = um_par(o) else {
        eprintln!("Nenhuma GPU encontrada.");
        return Ok(1);
    };
    let log = match &o.job_id {
        Some(id) => Some(LogJob::novo(&o.log_dir, id)?),
        None => None,
    };
    let mut pol = Politica::nova(ler_config(o)?)?;
    tratar_ctrl_c();
    let mut n = 0u64;
    while !INTERROMPIDO.load(Ordering::SeqCst) && o.count.map_or(true, |c| n < c) {
        let (l, d, ev) = passo(b.as_ref(), &dev, &mut pol, None, log.as_ref());
        relatar(&l, &d, &ev);
        n += 1;
        if o.count.map_or(false, |c| n >= c) {
            break;
        }
        std::thread::sleep(Duration::from_secs_f64(o.interval));
    }
    Ok(0)
}

fn cmd_run(o: &Opcoes) -> Result<u8, String> {
    if o.comando.is_empty() {
        eprintln!("Informe o comando do job após '--'.");
        return Ok(2);
    }
    let job_id = o.job_id.clone().ok_or("run precisa de --job-id")?;
    let mut pol = Politica::nova(ler_config(o)?)?;
    let par = um_par(o);
    let log = LogJob::novo(&o.log_dir, &job_id)?;
    if par.is_none() && !o.permitir_sem_gpu {
        eprintln!("Nenhuma GPU monitorável; use --permitir-sem-gpu para executar sem proteção.");
        return Ok(2);
    }
    let mut filho = Command::new(&o.comando[0]).args(&o.comando[1..]).process_group(0).spawn()
        .map_err(|e| format!("não foi possível executar {}: {}", o.comando[0], e))?;
    log.escrever("inicio", vec![
        ("comando".into(), Valor::textos(o.comando.clone())),
        ("pid".into(), Valor::Num(filho.id() as f64)),
        ("dispositivo".into(), par.as_ref().map(|(_, d)| Valor::Texto(d.id.clone())).unwrap_or(Valor::Nulo)),
    ]);
    let fim = |log: &LogJob, st: std::process::ExitStatus, pelo_guard: bool| -> u8 {
        let codigo = st.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0));
        log.escrever("fim", vec![("codigo".into(), Valor::Num(codigo as f64)),
                                 ("encerrado_pelo_guard".into(), Valor::Bool(pelo_guard))]);
        codigo as u8
    };
    let Some((b, dev)) = par else {
        log.escrever("evento", vec![("mensagem".into(), Valor::Texto("executado sem monitor: nenhuma GPU encontrada".into()))]);
        let st = filho.wait().map_err(|e| e.to_string())?;
        return Ok(fim(&log, st, false));
    };
    tratar_ctrl_c();
    let mut desp = Despachante::default();
    loop {
        if !matches!(filho.try_wait(), Ok(None)) {
            break;
        }
        if INTERROMPIDO.load(Ordering::SeqCst) {
            acoes::ControleJob::encerrar(&mut ControleProcesso { filho: &mut filho, carencia: Duration::from_secs(10) },
                                         "interrompido pelo usuário");
            break;
        }
        let (l, d, ev) = {
            let mut ctl = ControleProcesso { filho: &mut filho, carencia: Duration::from_secs(10) };
            passo(b.as_ref(), &dev, &mut pol, Some((&mut desp, &mut ctl)), Some(&log))
        };
        if o.verbose {
            relatar(&l, &d, &ev);
        }
        if desp.encerrado {
            break;
        }
        // dorme em pedaços para perceber logo o fim do job
        let mut resta = o.interval;
        while resta > 0.0 && matches!(filho.try_wait(), Ok(None)) && !INTERROMPIDO.load(Ordering::SeqCst) {
            let p = resta.min(0.05);
            std::thread::sleep(Duration::from_secs_f64(p));
            resta -= p;
        }
    }
    let st = filho.wait().map_err(|e| e.to_string())?;
    let codigo = fim(&log, st, desp.encerrado);
    if desp.encerrado {
        eprintln!("Job encerrado pelo Safety Guard (condição crítica). Veja o log.");
        return Ok(3);
    }
    Ok(codigo)
}

fn cmd_config(o: &Opcoes) -> Result<u8, String> {
    let cfg = if o.stdin {
        let mut t = String::new();
        std::io::stdin().read_to_string(&mut t).map_err(|e| e.to_string())?;
        politica::mesclar(politica::config_padrao(), &json::ler(&t)?)?
    } else if let Some(f) = &o.arquivo {
        let t = std::fs::read_to_string(f).map_err(|e| format!("{}: {}", f, e))?;
        politica::mesclar(politica::config_padrao(), &json::ler(&t)?)?
    } else {
        politica::config_padrao()
    };
    println!("{}", cfg.escrever_bonito());
    Ok(0)
}

/// Avaliação sem estado próprio: o estado vem e volta no JSON (a camada Python guarda).
fn cmd_avaliar() -> Result<u8, String> {
    let mut t = String::new();
    std::io::stdin().read_to_string(&mut t).map_err(|e| e.to_string())?;
    let entrada = json::ler(&t)?;
    let config = match entrada.get("config") {
        None | Some(Valor::Nulo) => politica::config_padrao(),
        Some(c) => politica::mesclar(politica::config_padrao(), c)?,
    };
    let mut pol = Politica::nova(config)?;
    if let Some(e) = entrada.get("estado").filter(|e| **e != Valor::Nulo) {
        pol.estado = Estado::de_json(e)?;
    }
    let metricas = entrada.get("leitura").and_then(|l| l.get("metrics")).cloned().unwrap_or_else(Valor::obj);
    let d = pol.avaliar(&Leitura::de_metricas(&metricas));
    let mut dj = d.json();
    dj.set("nivel_num", Valor::Num(d.nivel as f64));
    dj.set("anterior_num", Valor::Num(d.anterior as f64));
    println!("{}", Valor::Obj(vec![("decisao".into(), dj), ("estado".into(), pol.estado.json())]).escrever());
    Ok(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().cloned() else {
        eprintln!("{}", AJUDA);
        return ExitCode::from(2);
    };
    if cmd == "-h" || cmd == "--help" {
        println!("{}", AJUDA);
        return ExitCode::SUCCESS;
    }
    let o = match ler_opcoes(&args[1..]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("minivideo-guard: {}\n{}", e, AJUDA);
            return ExitCode::from(2);
        }
    };
    let r: Result<u8, String> = match cmd.as_str() {
        "detect" => Ok(cmd_detect(&o)),
        "sample" => Ok(cmd_sample(&o)),
        "watch" => cmd_watch(&o),
        "run" => cmd_run(&o),
        "default-config" => {
            println!("{}", politica::config_padrao().escrever_bonito());
            Ok(0)
        }
        "config" => cmd_config(&o),
        "avaliar" => cmd_avaliar(),
        outro => Err(format!("comando desconhecido: {}\n{}", outro, AJUDA)),
    };
    match r {
        Ok(c) => ExitCode::from(c),
        Err(e) => {
            eprintln!("minivideo-guard: {}", e);
            ExitCode::from(2)
        }
    }
}
