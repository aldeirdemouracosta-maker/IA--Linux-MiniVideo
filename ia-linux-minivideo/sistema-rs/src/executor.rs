//! Executor de planos: cada etapa vira comandos locais (FFmpeg, NCNN, whisper.cpp).
//!
//! - Uma pasta por job em `Jobs/<job_id>/`; log JSONL em `Logs/<job_id>.agentes.jsonl`.
//! - Etapas em GPU rodam sob o Hardware Safety Guard (`minivideo-guard run`), que só lê
//!   sensores e age sobre o job, nunca sobre o hardware.
//! - A cada 0,5 s o executor confere tempo da etapa, prazo do job, memória (RSS da árvore
//!   de processos) e reserva de disco.
//! - O plano só roda se todas as etapas estiverem disponíveis.

use crate::agentes::{self, Atribuicao, Etapa, Plano};
use crate::comum::{self, Juntar};
use crate::json::{self, Valor};
use crate::regex::Regex;
use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn sysconf(nome: i32) -> i64;
}
const SIGTERM: i32 = 15;
const SIGKILL: i32 = 9;
const SC_PAGESIZE: i32 = 30;

pub const ENC_INTER: [&str; 8] = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p"];
const LOUDNORM: &str = "loudnorm=I=-16:TP=-1.5:LRA=11";

#[derive(Debug, Clone)]
pub struct Limites {
    pub tempo_max_etapa_s: f64,
    pub tempo_max_job_s: f64,
    pub memoria_max_mib: f64,
    pub disco_reserva_mib: f64,
    /// Quadros intermediários vão para /dev/shm quando a estimativa cabe nesta fração
    /// da memória disponível. 0 desliga (sempre em Jobs/).
    pub quadros_ram_fracao: f64,
    /// Upscale no Vulkan por software (llvmpipe) fica limitado a esta altura.
    pub altura_max_gpu_vulkan_sw: f64,
}

impl Default for Limites {
    fn default() -> Limites {
        Limites { tempo_max_etapa_s: 3.0 * 3600.0, tempo_max_job_s: 8.0 * 3600.0, memoria_max_mib: 12.0 * 1024.0,
                  disco_reserva_mib: 2048.0, quadros_ram_fracao: 0.4, altura_max_gpu_vulkan_sw: 480.0 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub video: Option<Valor>,
    pub audio: bool,
    pub fps: Option<f64>,
    pub largura: i64,
    pub altura: Option<i64>,
    pub duracao: f64,
}

pub fn sondar(caminho: &str) -> Result<Info, String> {
    let s = comum::rodar(&["ffprobe", "-v", "error", "-print_format", "json", "-show_streams", "-show_format", caminho],
                         120.0, None, Juntar::Separados);
    if s.codigo != Some(0) {
        return Err(format!("ffprobe não conseguiu ler {}: {}", caminho, comum::inicio(s.texto.trim(), 300)));
    }
    let d = json::ler(&s.texto).map_err(|e| format!("ffprobe: {}", e))?;
    let streams = match d.get("streams") {
        Some(Valor::Lista(l)) => l.clone(),
        _ => vec![],
    };
    let tipo = |t: &str| streams.iter().find(|s| s.get("codec_type").and_then(Valor::texto) == Some(t)).cloned();
    let video = tipo("video");
    let fps = video.as_ref().and_then(|v| v.get("r_frame_rate")).and_then(Valor::texto).filter(|r| *r != "0/0")
        .and_then(|r| {
            let (n, d) = r.split_once('/')?;
            let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
            (d != 0.0).then(|| n / d)
        });
    let campo = |k: &str| video.as_ref().and_then(|v| v.get(k)).and_then(Valor::num).map(|x| x as i64);
    let duracao = d.get("format").and_then(|f| f.get("duration")).and_then(|x| match x {
        Valor::Texto(t) => t.parse().ok(),
        Valor::Num(n) => Some(*n),
        _ => None,
    }).unwrap_or(0.0);
    Ok(Info { largura: campo("width").unwrap_or(0), altura: campo("height"), audio: tipo("audio").is_some(), video, fps, duracao })
}

pub fn ffmpeg_tem(tipo: &str, nome: &str) -> bool {
    let s = comum::rodar(&["ffmpeg", "-hide_banner", &format!("-{}", tipo)], 60.0, None, Juntar::Separados);
    s.texto.split_whitespace().any(|p| p == nome)
}

fn escapar_caminho_de_filtro(p: &str) -> String {
    p.replace('\\', "\\\\").replace(':', "\\:").replace('\'', "\\'").replace(',', "\\,")
}

/// RSS do processo e de todos os descendentes (via /proc), em MiB.
pub fn rss_da_arvore_mib(pid: i32) -> f64 {
    let pag = unsafe { sysconf(SC_PAGESIZE) }.max(4096) as f64;
    arvore(pid).iter().map(|(_, rss)| *rss as f64).sum::<f64>() * pag / 1048576.0
}

/// (pid, rss em páginas) do processo e descendentes.
fn arvore(raiz: i32) -> Vec<(i32, u64)> {
    let mut filhos: std::collections::HashMap<i32, Vec<i32>> = Default::default();
    let mut rss: std::collections::HashMap<i32, u64> = Default::default();
    if let Ok(it) = fs::read_dir("/proc") {
        for e in it.flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else { continue };
            let Some(st) = comum::ler(&format!("/proc/{}/stat", pid)) else { continue };
            let Some((_, resto)) = st.rsplit_once(')') else { continue };
            let campos: Vec<&str> = resto.split_whitespace().collect();
            let (Some(pp), Some(r)) = (campos.get(1).and_then(|x| x.parse().ok()), campos.get(21).and_then(|x| x.parse().ok())) else { continue };
            filhos.entry(pp).or_default().push(pid);
            rss.insert(pid, r);
        }
    }
    let mut out = Vec::new();
    let mut pilha = vec![raiz];
    while let Some(p) = pilha.pop() {
        out.push((p, rss.get(&p).copied().unwrap_or(0)));
        pilha.extend(filhos.get(&p).cloned().unwrap_or_default());
    }
    out
}

fn mem_disponivel_mib() -> f64 {
    crate::dispositivos::ram_disponivel_mib().unwrap_or(0.0)
}

/// PNG de entrada + saída, estimado como ~60% do tamanho bruto RGB.
pub fn estimar_quadros_mib(info: &Info, multiplicador_saida: f64) -> f64 {
    let n = info.duracao * info.fps.unwrap_or(30.0);
    (info.largura * info.altura.unwrap_or(0)) as f64 * 3.0 * n * (1.0 + multiplicador_saida) * 0.6 / 1048576.0
}

fn livre_mib(p: &str) -> f64 {
    comum::uso_do_disco(p).map_or(f64::INFINITY, |(l, _)| l as f64 / 1048576.0)
}

pub fn job_id_valido(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Log JSONL de um job (mesmo formato do Python: ts, job_id, tipo e os dados).
pub struct LogJob {
    pub caminho: String,
    pub job_id: String,
}

impl LogJob {
    pub fn novo(pasta: &str, job_id: &str, sufixo: &str) -> Result<LogJob, String> {
        if !job_id_valido(job_id) {
            return Err("job_id deve conter apenas letras, números, '.', '_' ou '-'".into());
        }
        fs::create_dir_all(pasta).map_err(|e| format!("{}: {}", pasta, e))?;
        Ok(LogJob { caminho: format!("{}/{}.{}.jsonl", pasta.trim_end_matches('/'), job_id, sufixo), job_id: job_id.into() })
    }

    pub fn escrever(&self, tipo: &str, dados: Vec<(&str, Valor)>) {
        use std::io::Write;
        let mut r = vec![("ts".to_string(), Valor::Texto(comum::agora_utc_iso())),
                         ("job_id".to_string(), Valor::Texto(self.job_id.clone())), ("tipo".to_string(), Valor::Texto(tipo.into()))];
        r.extend(dados.into_iter().map(|(k, v)| (k.to_string(), v)));
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&self.caminho) {
            let _ = writeln!(f, "{}", Valor::Obj(r).escrever());
        }
    }
}

fn t(x: &str) -> Valor {
    Valor::Texto(x.into())
}

fn opt(x: Option<&str>) -> Valor {
    x.map_or(Valor::Nulo, t)
}

#[derive(Debug, Clone)]
pub struct Resultado {
    pub job_id: String,
    pub saida: Option<String>,
    pub ok: bool,
    pub etapas: Vec<(String, String, f64)>,
    pub notas: Vec<String>,
    pub artefatos: Vec<(String, String)>,
    pub erro: Option<String>,
}

struct Ctx {
    info: Info,
    notas: Vec<String>,
    artefatos: Vec<(String, String)>,
}

impl Ctx {
    fn artefato(&self, k: &str) -> Option<String> {
        self.artefatos.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }
}

pub struct Executor {
    pub raiz: String,
    pub atribuicoes: Vec<Atribuicao>,
    pub guard: bool,
    pub preferir_vaapi: bool,
    pub limites: Limites,
    job_id: String,
    job_dir: String,
    log: Option<LogJob>,
    prazo: Option<Instant>,
    pastas_ram: Vec<String>,
}

impl Executor {
    pub fn novo(raiz: &str, atribuicoes: Vec<Atribuicao>, guard: bool) -> Executor {
        Executor { raiz: raiz.trim_end_matches('/').into(), atribuicoes, guard, preferir_vaapi: true, limites: Limites::default(),
                   job_id: String::new(), job_dir: String::new(), log: None, prazo: None, pastas_ram: vec![] }
    }

    fn pasta(&self, p: &str) -> String {
        format!("{}/{}", self.raiz, p)
    }

    fn log(&self, tipo: &str, dados: Vec<(&str, Valor)>) {
        if let Some(l) = &self.log {
            l.escrever(tipo, dados);
        }
    }

    fn at(&self, id: &str) -> Option<&Atribuicao> {
        self.atribuicoes.iter().find(|a| a.agente.id == id)
    }

    fn ferramenta(&self, id: &str) -> Result<String, String> {
        self.at(id).and_then(|a| a.ferramenta.clone()).ok_or_else(|| format!("'{}'", id))
    }

    fn dispositivo(&self, id: &str) -> Option<String> {
        self.at(id).and_then(|a| a.dispositivo.as_ref()).map(|d| d.id.clone())
    }

    fn pesos(&self, id: &str) -> Vec<String> {
        agentes::agente(id).map_or(vec![], |a| agentes::achar_pesos(a, &agentes::pastas_de_modelos(&self.raiz)))
    }

    fn saida(&self, n: usize, nome: &str) -> String {
        format!("{}/{:02}_{}.mp4", self.job_dir, n, nome)
    }

    /// Encerra o processo e todos os descendentes: SIGTERM e, após 5 s, SIGKILL.
    fn parar(&self, filho: &mut std::process::Child) {
        let pids: Vec<i32> = arvore(filho.id() as i32).into_iter().map(|(p, _)| p).collect();
        for p in &pids {
            unsafe { kill(*p, SIGTERM) };
        }
        let fim = Instant::now() + Duration::from_secs(5);
        while Instant::now() < fim {
            if !matches!(filho.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for p in arvore(filho.id() as i32).into_iter().map(|(p, _)| p).chain(pids) {
            unsafe { kill(p, SIGKILL) };
        }
    }

    /// Executa um comando (argumentos, nunca shell) sob os limites do job.
    fn rodar(&self, cmd: &[String], etapa: &str, dispositivo: Option<&str>) -> Result<(), String> {
        self.log("comando", vec![("etapa", t(etapa)), ("cmd", Valor::textos(cmd.iter().cloned())), ("dispositivo", opt(dispositivo))]);
        let lim = &self.limites;
        let guard_bin = std::env::var("MINIVIDEO_GUARD_BIN").ok().filter(|x| !x.is_empty())
            .or_else(|| comum::quem("minivideo-guard"));
        let mut real: Vec<String> = cmd.to_vec();
        if let (true, Some(dev), Some(g)) = (self.guard, dispositivo.filter(|d| *d != "cpu"), guard_bin.as_ref()) {
            real = vec![g.clone(), "run".into(), "--job-id".into(), self.job_id.clone(), "--device".into(), dev.into(),
                        "--log-dir".into(), self.pasta("Logs"), "--interval".into(), "2".into(), "--permitir-sem-gpu".into(), "--".into()];
            real.extend(cmd.iter().cloned());
        }
        let inicio = Instant::now();
        let errpath = format!("{}/{}.stderr.log", self.job_dir, etapa);
        let errf = fs::File::create(&errpath).map_err(|e| format!("{}: {}", errpath, e))?;
        let mut filho = Command::new(&real[0]).args(&real[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(errf)
            .spawn().map_err(|e| format!("{}: não foi possível executar {}: {}", etapa, real[0], e))?;
        let mut parada: Option<String> = None;
        let status = loop {
            match filho.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {}
                Err(_) => break None,
            }
            let agora = Instant::now();
            if agora.duration_since(inicio).as_secs_f64() > lim.tempo_max_etapa_s {
                parada = Some(format!("tempo da etapa excedido ({:.0} s)", lim.tempo_max_etapa_s));
            } else if self.prazo.map_or(false, |p| agora > p) {
                parada = Some(format!("tempo do job excedido ({:.0} s)", lim.tempo_max_job_s));
            } else if rss_da_arvore_mib(filho.id() as i32) > lim.memoria_max_mib {
                parada = Some(format!("memória acima do limite ({:.0} MiB)", lim.memoria_max_mib));
            } else if livre_mib(&self.job_dir) < lim.disco_reserva_mib {
                parada = Some(format!("disco abaixo da reserva ({:.0} MiB livres exigidos)", lim.disco_reserva_mib));
            }
            if parada.is_some() {
                self.parar(&mut filho);
                break filho.wait().ok();
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        let codigo = status.map(|st| st.code().unwrap_or_else(|| -std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0)))
            .unwrap_or(-1);
        let err = comum::ler(&errpath).unwrap_or_default();
        if parada.is_none() && real.len() != cmd.len() && codigo == 3 && err.contains("encerrado pelo Safety Guard") {
            parada = Some("encerrado pelo Safety Guard (condição crítica)".into());
        }
        self.log("resultado", vec![("etapa", t(etapa)), ("codigo", Valor::Num(codigo as f64)),
                                   ("segundos", Valor::Num(comum::arred(inicio.elapsed().as_secs_f64(), 2))), ("parada", opt(parada.as_deref()))]);
        if let Some(p) = parada {
            return Err(format!("{}: {}", etapa, p));
        }
        if codigo != 0 {
            return Err(format!("{}: comando falhou (código {}): {}", etapa, codigo, comum::cauda(err.trim(), 500)));
        }
        Ok(())
    }

    fn rodar_s(&self, cmd: &[&str], etapa: &str, dispositivo: Option<&str>) -> Result<(), String> {
        let v: Vec<String> = cmd.iter().map(|x| x.to_string()).collect();
        self.rodar(&v, etapa, dispositivo)
    }

    /// Pasta dos quadros desta etapa: /dev/shm se couber na RAM, senão Jobs/<job>/.
    pub fn base_quadros(&mut self, info: &Info, multiplicador: f64, etapa: &str) -> String {
        let fracao = self.limites.quadros_ram_fracao;
        let est = estimar_quadros_mib(info, multiplicador);
        let disp = mem_disponivel_mib();
        let dados = |onde: &str| vec![("etapa", t(etapa)), ("onde", t(onde)), ("estimativa_mib", Valor::Num(est.round())),
                                      ("disponivel_mib", Valor::Num(disp.round()))];
        if fracao > 0.0 && est > 0.0 && comum::gravavel("/dev/shm") && est < disp * fracao {
            let base = format!("/dev/shm/minivideo-{}", self.job_id);
            if fs::create_dir_all(&base).is_ok() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
                if !self.pastas_ram.contains(&base) {
                    self.pastas_ram.push(base.clone());
                }
                self.log("quadros", dados("ram"));
                return base;
            }
        }
        self.log("quadros", dados("disco"));
        self.job_dir.clone()
    }

    fn quadros(&self, src: &str, nome: &str, base: &str) -> Result<String, String> {
        let d = format!("{}/{}", base, nome);
        fs::create_dir_all(&d).map_err(|e| format!("{}: {}", d, e))?;
        self.rodar_s(&["ffmpeg", "-y", "-v", "error", "-i", src, "-fps_mode", "passthrough", &format!("{}/%08d.png", d)],
                     &format!("extrair_{}", nome), None)?;
        Ok(d)
    }

    fn montar(&self, quadros: &str, fps: f64, audio: Option<&str>, out: &str, etapa: &str, vf: Option<&str>) -> Result<(), String> {
        let mut cmd: Vec<String> = ["ffmpeg", "-y", "-v", "error", "-framerate"].iter().map(|x| x.to_string()).collect();
        cmd.push(format!("{:.6}", fps));
        cmd.push("-i".into());
        cmd.push(format!("{}/%08d.png", quadros));
        if let Some(a) = audio {
            cmd.extend(["-i", a, "-map", "0:v", "-map", "1:a?", "-c:a", "copy", "-shortest"].iter().map(|x| x.to_string()));
        }
        if let Some(v) = vf {
            cmd.extend(["-vf".to_string(), v.to_string()]);
        }
        cmd.extend(ENC_INTER.iter().map(|x| x.to_string()));
        cmd.push(out.into());
        self.rodar(&cmd, &format!("montar_{}", etapa), None)
    }

    // ---------------- etapas ----------------

    /// Gera um clipe com o stable-diffusion.cpp (`sd-cli -M vid_gen`, Vulkan). Pesos em Modelos/video/:
    /// difusao/ (Wan2.2 TI2V 5B, GGUF ou safetensors), vae/ (wan2.2_vae) e texto/ (UMT5-XXL).
    /// Saída .avi (MJPEG, sem depender do FFmpeg dentro do sd-cli); o exportador recodifica.
    fn gerador(&self, n: usize, e: &Etapa, ctx: &mut Ctx) -> Result<String, String> {
        let pastas = agentes::pastas_de_modelos(&self.raiz);
        let primeiro = |p: &str| pastas.iter().flat_map(|b| agentes::glob(b, p)).next();
        let difusao = self.pesos("gerador").into_iter().next().ok_or("pesos ausentes em Modelos/video/difusao/")?;
        let vae = primeiro("video/vae/*").ok_or("pesos ausentes em Modelos/video/vae/")?;
        let texto = primeiro("video/texto/*").ok_or("pesos ausentes em Modelos/video/texto/")?;
        let prompt = e.texto("prompt", "");
        if prompt.trim().is_empty() {
            return Err("gerador: prompt vazio".into());
        }
        let nome = difusao.rsplit('/').next().unwrap_or("").to_lowercase();
        let rapido = nome.contains("fastwan");
        let out = format!("{}/{:02}_gerador.avi", self.job_dir, n);
        let mut cmd: Vec<String> = [self.ferramenta("gerador")?.as_str(), "-M", "vid_gen", "--diffusion-model", &difusao, "--vae", &vae,
                                    "--t5xxl", &texto, "-p", &prompt].iter().map(|x| x.to_string()).collect();
        // FastWan: 3 passos destilados (LCM, sigmas fixos); Wan2.2 TI2V comum: euler, CFG 6, flow-shift 3.
        let perfil: &[&str] = if rapido {
            &["--sampling-method", "lcm", "--steps", "3", "--cfg-scale", "1", "--sigmas", "1,0.757,0.522,0"]
        } else {
            &["--sampling-method", "euler", "--steps", "20", "--cfg-scale", "6", "--flow-shift", "3"]
        };
        cmd.extend(perfil.iter().map(|x| x.to_string()));
        // 8 GB de VRAM (RX 580): pesos que não cabem ficam na RAM, VAE em ladrilhos, 1 GiB de folga.
        cmd.extend(["-W", "832", "-H", "480", "--video-frames", "33", "--fps", "16", "--offload-to-cpu", "--vae-tiling",
                    "--max-vram", "-1", "-s", "-1", "-o", &out].iter().map(|x| x.to_string()));
        let dev = self.dispositivo("gerador");
        self.rodar(&cmd, "gerador", dev.as_deref())?;
        if !fs::metadata(&out).map_or(false, |m| m.len() > 0) {
            return Err(format!("gerador: sd-cli terminou sem criar {}", out));
        }
        ctx.notas.push(format!("gerado com stable-diffusion.cpp ({}, 33 quadros 832x480 a 16 fps)",
                               if rapido { "FastWan, 3 passos" } else { "Wan2.2 TI2V, 20 passos" }));
        ctx.artefatos.push(("gerado".into(), out.clone()));
        Ok(out)
    }

    fn cortador(&self, n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        let (ini, fim) = (e.real("inicio", 0.0), e.real("fim", 0.0));
        let dur = fim - ini;
        let out = self.saida(n, "corte");
        let mut cmd: Vec<String> = vec!["ffmpeg".into(), "-y".into(), "-v".into(), "error".into(), "-ss".into(), format!("{:.3}", ini),
                                        "-i".into(), src.into(), "-t".into(), format!("{:.3}", dur)];
        cmd.extend(ENC_INTER.iter().map(|x| x.to_string()));
        if ctx.info.audio {
            // Fades de 50 ms nas bordas: sem clique no corte e loudness que chega ao alvo.
            let f = 0.05f64.min(dur / 4.0);
            cmd.extend(["-af".into(), format!("afade=t=in:d={:.3},afade=t=out:st={:.3}:d={:.3}", f, (dur - f).max(0.0), f),
                        "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
        }
        cmd.push(out.clone());
        self.rodar(&cmd, "cortador", Some("cpu"))?;
        Ok(out)
    }

    fn silencios(&self, n: usize, e: &Etapa, src: &str, _ctx: &mut Ctx) -> Result<String, String> {
        let out = self.saida(n, "sem_silencios");
        let margem = format!("{}s", comum::py_float(e.real("margem_s", 0.2)));
        self.rodar_s(&[&self.ferramenta("silencios")?, src, "--margin", &margem, "--no-open", "-o", &out], "silencios", Some("cpu"))?;
        Ok(out)
    }

    fn medir_loudnorm(&self, src: &str, pre: &[String]) -> Result<Option<Valor>, String> {
        let mut filtros = pre.to_vec();
        filtros.push(format!("{}:print_format=json", LOUDNORM));
        let s = comum::rodar(&["ffmpeg", "-hide_banner", "-nostats", "-i", src, "-vn", "-af", &filtros.join(","), "-f", "null", "-"],
                             self.limites.tempo_max_etapa_s, None, Juntar::Sim);
        let (ini, fim) = (s.texto.rfind('{'), s.texto.rfind('}'));
        let (Some(ini), Some(fim), Some(0)) = (ini, fim, s.codigo) else {
            return Err(format!("audio: medição de loudness falhou: {}", comum::cauda(s.texto.trim(), 300)));
        };
        let m = json::ler(&s.texto[ini..=fim]).map_err(|e| format!("audio: medição de loudness falhou: {}", e))?;
        let i = m.get("input_i").and_then(Valor::texto).unwrap_or("");
        Ok(if i == "-inf" || i == "inf" { None } else { Some(m) })
    }

    fn audio(&self, n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        if !ctx.info.audio {
            ctx.notas.push("audio: vídeo sem trilha de áudio, etapa ignorada".into());
            return Ok(src.into());
        }
        let pre: Vec<String> = if e.bool("reduzir_ruido", true) { vec!["afftdn=nf=-25".into()] } else { vec![] };
        let mut filtros = pre.clone();
        if e.bool("normalizar", true) {
            // Duas passadas (medir, depois ganho linear): exato também em trechos curtos.
            match self.medir_loudnorm(src, &pre)? {
                None => ctx.notas.push("audio: trilha silenciosa, normalização ignorada".into()),
                Some(m) => {
                    let g = |k: &str| m.get(k).and_then(Valor::texto).unwrap_or("").to_string();
                    filtros.push(format!("{}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true",
                                         LOUDNORM, g("input_i"), g("input_tp"), g("input_lra"), g("input_thresh"), g("target_offset")));
                }
            }
        }
        if filtros.is_empty() {
            return Ok(src.into());
        }
        let out = self.saida(n, "audio");
        self.rodar_s(&["ffmpeg", "-y", "-v", "error", "-i", src, "-c:v", "copy", "-af", &filtros.join(","), "-ar", "48000",
                       "-c:a", "aac", "-b:a", "192k", &out], "audio", Some("cpu"))?;
        Ok(out)
    }

    fn cenas(&self, _n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        let limiar = comum::py_float(e.real("limiar", 0.4));
        let s = comum::rodar(&["ffmpeg", "-hide_banner", "-i", src, "-vf", &format!("select='gt(scene,{})',showinfo", limiar), "-f",
                               "null", "-"], self.limites.tempo_max_etapa_s, None, Juntar::Sim);
        let codigo = s.codigo.unwrap_or(-1);
        self.log("resultado", vec![("etapa", t("cenas")), ("codigo", Valor::Num(codigo as f64))]);
        if codigo != 0 {
            return Err(format!("cenas: ffmpeg falhou: {}", comum::cauda(&s.texto, 300)));
        }
        let tempos: Vec<f64> = s.texto.split("pts_time:").skip(1)
            .filter_map(|p| p.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse().ok()).collect();
        let csv = format!("{}/cenas.csv", self.job_dir);
        let mut txt = String::from("cena,inicio_s\n1,0.000\n");
        for (i, t) in tempos.iter().enumerate() {
            txt.push_str(&format!("{},{:.3}\n", i + 2, t));
        }
        fs::write(&csv, txt).map_err(|e| format!("{}: {}", csv, e))?;
        ctx.artefatos.push(("cenas".into(), csv));
        Ok(src.into())
    }

    fn interpolador(&mut self, n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        let fator = e.real("fator", 2.0) as i64;
        let pesos = self.pesos("interpolador");
        let modelo = pesos.first().and_then(|p| p.rsplit_once('/')).map(|(d, _)| d.to_string()).ok_or("'interpolador': sem pesos")?;
        let info = ctx.info.clone();
        let base = self.base_quadros(&info, fator as f64, "interpolador");
        let qin = self.quadros(src, "quadros_rife_in", &base)?;
        let total = fs::read_dir(&qin).map(|i| i.count()).unwrap_or(0) as i64;
        let qout = format!("{}/quadros_rife_out", base);
        fs::create_dir_all(&qout).map_err(|e| format!("{}: {}", qout, e))?;
        let dev = self.dispositivo("interpolador");
        self.rodar_s(&[&self.ferramenta("interpolador")?, "-i", &qin, "-o", &qout, "-m", &modelo, "-n", &(total * fator).to_string(),
                       "-f", "%08d.png"], "interpolador", dev.as_deref())?;
        let fps = info.fps.unwrap_or(30.0);
        let out = self.saida(n, "interpolado");
        if e.bool("camera_lenta", false) {
            self.montar(&qout, fps, None, &out, "interpolador", None)?;
            ctx.notas.push("câmera lenta: áudio removido (duração mudou)".into());
        } else {
            self.montar(&qout, fps * fator as f64, Some(src), &out, "interpolador", None)?;
        }
        Ok(out)
    }

    fn upscaler(&mut self, n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        let altura = e.real("altura", 1080.0) as i64;
        let pesos = self.pesos("upscaler");
        let dir = pesos.first().and_then(|p| p.rsplit_once('/')).map(|(d, _)| d.to_string()).ok_or("'upscaler': sem pesos")?;
        let mut nomes: Vec<String> = pesos.iter().filter_map(|p| p.rsplit('/').next())
            .map(|b| b[..b.len().saturating_sub(6)].to_string()).collect();
        nomes.sort();
        nomes.dedup();
        let preferido = "realesr-animevideov3-x2".to_string();
        let modelo = if nomes.contains(&preferido) { preferido } else { nomes[0].clone() };
        let escala = Regex::de(r"x(\d)").buscar(&modelo).and_then(|m| m.grupo(1).and_then(|g| g.parse::<i64>().ok())).unwrap_or(4);
        let info = ctx.info.clone();
        let base = self.base_quadros(&info, (escala * escala) as f64, "upscaler");
        let qin = self.quadros(src, "quadros_esrgan_in", &base)?;
        let qout = format!("{}/quadros_esrgan_out", base);
        fs::create_dir_all(&qout).map_err(|e| format!("{}: {}", qout, e))?;
        let nome = if modelo.starts_with("realesr-animevideov3") { modelo.replace(&format!("-x{}", escala), "") } else { modelo.clone() };
        let dev = self.dispositivo("upscaler");
        self.rodar_s(&[&self.ferramenta("upscaler")?, "-i", &qin, "-o", &qout, "-m", &dir, "-n", &nome, "-s", &escala.to_string(),
                       "-f", "png"], "upscaler", dev.as_deref())?;
        let out = self.saida(n, "upscale");
        self.montar(&qout, info.fps.unwrap_or(30.0), Some(src), &out, "upscaler", Some(&format!("scale=-2:{}:flags=lanczos", altura)))?;
        Ok(out)
    }

    fn escala(&self, n: usize, e: &Etapa, src: &str, _ctx: &mut Ctx) -> Result<String, String> {
        let out = self.saida(n, "escala");
        let vf = format!("scale=-2:{}:flags=lanczos", e.real("altura", 1080.0) as i64);
        let mut cmd = vec!["ffmpeg", "-y", "-v", "error", "-i", src, "-vf", &vf];
        cmd.extend(ENC_INTER);
        cmd.extend(["-c:a", "copy", &out]);
        self.rodar_s(&cmd, "escala", Some("cpu"))?;
        Ok(out)
    }

    fn transcritor(&self, _n: usize, e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        if !ctx.info.audio {
            return Err("transcritor: vídeo sem áudio".into());
        }
        let wav = format!("{}/audio16k.wav", self.job_dir);
        self.rodar_s(&["ffmpeg", "-y", "-v", "error", "-i", src, "-ar", "16000", "-ac", "1", &wav], "extrair_audio", None)?;
        let modelo = self.pesos("transcritor").into_iter().next().ok_or("transcritor: sem modelo whisper")?;
        let base = format!("{}/legenda", self.job_dir);
        let dev = self.dispositivo("transcritor");
        self.rodar_s(&[&self.ferramenta("transcritor")?, "-m", &modelo, "-f", &wav, "-l", &e.texto("idioma", "pt"), "-osrt", "-of", &base],
                     "transcritor", dev.as_deref())?;
        ctx.artefatos.push(("srt".into(), format!("{}.srt", base)));
        Ok(src.into())
    }

    fn legendas(&self, n: usize, _e: &Etapa, src: &str, ctx: &mut Ctx) -> Result<String, String> {
        let srt = ctx.artefato("srt").filter(|s| std::path::Path::new(s).exists())
            .ok_or("legendas: nenhuma legenda SRT gerada antes")?;
        let out = self.saida(n, "legendado");
        if ffmpeg_tem("filters", "subtitles") {
            let vf = format!("subtitles='{}'", escapar_caminho_de_filtro(&srt));
            let mut cmd = vec!["ffmpeg", "-y", "-v", "error", "-i", src, "-vf", &vf];
            cmd.extend(ENC_INTER);
            cmd.extend(["-c:a", "copy", &out]);
            self.rodar_s(&cmd, "legendas", Some("cpu"))?;
        } else {
            self.rodar_s(&["ffmpeg", "-y", "-v", "error", "-i", src, "-i", &srt, "-map", "0", "-map", "1", "-c", "copy", "-c:s",
                           "mov_text", &out], "legendas", Some("cpu"))?;
            ctx.notas.push("legendas: FFmpeg sem libass; legenda anexada como faixa (não queimada)".into());
        }
        Ok(out)
    }

    fn exportador(&self, e: &Etapa, src: &str, ctx: &mut Ctx, saida: &str) -> Result<String, String> {
        let crf = (e.real("crf", 20.0) as i64).to_string();
        let render = "/dev/dri/renderD128";
        let amd = self.atribuicoes.iter().any(|a| a.dispositivo.as_ref().map_or(false, |d| d.tipo.starts_with("vulkan")));
        let mut cmd: Vec<&str>;
        if self.preferir_vaapi && amd && std::path::Path::new(render).exists() && ffmpeg_tem("encoders", "h264_vaapi") {
            cmd = vec!["ffmpeg", "-y", "-v", "error", "-vaapi_device", render, "-i", src, "-vf", "format=nv12,hwupload", "-c:v",
                       "h264_vaapi", "-bf", "0", "-qp", &crf];
            ctx.notas.push("exportado com VA-API (codificador da GPU)".into());
        } else {
            cmd = vec!["ffmpeg", "-y", "-v", "error", "-i", src, "-c:v", "libx264", "-preset", "medium", "-crf", &crf, "-pix_fmt", "yuv420p"];
        }
        cmd.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", saida]);
        self.rodar_s(&cmd, "exportador", Some("cpu"))?;
        Ok(saida.into())
    }

    fn etapa(&mut self, n: usize, e: &Etapa, src: &str, ctx: &mut Ctx, saida: &str) -> Result<String, String> {
        match e.agente.as_str() {
            "gerador" => self.gerador(n, e, ctx),
            "cortador" => self.cortador(n, e, src, ctx),
            "silencios" => self.silencios(n, e, src, ctx),
            "audio" => self.audio(n, e, src, ctx),
            "cenas" => self.cenas(n, e, src, ctx),
            "interpolador" => self.interpolador(n, e, src, ctx),
            "upscaler" => self.upscaler(n, e, src, ctx),
            "escala" => self.escala(n, e, src, ctx),
            "transcritor" => self.transcritor(n, e, src, ctx),
            "legendas" => self.legendas(n, e, src, ctx),
            "exportador" => self.exportador(e, src, ctx, saida),
            outro => Err(format!("'Executor' object has no attribute '_{}'", outro)),
        }
    }

    // ---------------- plano ----------------

    pub fn executar(&mut self, plano: &Plano, entrada: &str, saida: &str, job_id: Option<&str>) -> Resultado {
        self.job_id = job_id.map(String::from)
            .unwrap_or_else(|| format!("job-{}", comum::carimbo_local(&comum::hora_local(), false)));
        let mut r = Resultado { job_id: self.job_id.clone(), saida: None, ok: false, etapas: vec![], notas: vec![], artefatos: vec![], erro: None };
        if !job_id_valido(&self.job_id) {
            r.erro = Some("job_id deve conter apenas letras, números, '.', '_' ou '-'".into());
            return r;
        }
        self.job_dir = format!("{}/{}", self.pasta("Jobs"), self.job_id);
        if let Err(e) = fs::create_dir_all(&self.job_dir) {
            r.erro = Some(format!("{}: {}", self.job_dir, e));
            return r;
        }
        self.prazo = Some(Instant::now() + Duration::from_secs_f64(self.limites.tempo_max_job_s));
        self.log = LogJob::novo(&self.pasta("Logs"), &self.job_id, "agentes").ok();
        self.pastas_ram.clear();
        if let Some(b) = agentes::primeiro_indisponivel(plano, &self.atribuicoes) {
            let e = format!("etapa indisponível: {}", b);
            self.log("recusado", vec![("motivo", t(&e))]);
            r.erro = Some(e);
            return r;
        }
        // A geração cria o vídeo: o plano que começa por ela não precisa de entrada.
        let gera = plano.etapas.first().map_or(false, |e| e.agente == "gerador");
        if !gera && !std::path::Path::new(entrada).is_file() {
            r.erro = Some(format!("entrada não existe: {}", entrada));
            return r;
        }
        self.log("inicio", vec![("pedido", t(&plano.pedido)), ("entrada", t(entrada)), ("saida", t(saida)),
                                ("etapas", Valor::Lista(plano.etapas.iter().map(Etapa::json).collect()))]);
        let mut ctx = Ctx { info: Info::default(), notas: vec![], artefatos: vec![] };
        let mut src = entrada.to_string();
        let mut falha = None;
        for (i, e) in plano.etapas.iter().enumerate() {
            let t0 = Instant::now();
            let passo = if e.agente == "gerador" {
                self.etapa(i + 1, e, &src, &mut ctx, saida)
            } else {
                sondar(&src).and_then(|info| {
                    ctx.info = info;
                    self.etapa(i + 1, e, &src, &mut ctx, saida)
                })
            };
            match passo {
                Ok(s) => {
                    src = s;
                    r.etapas.push((e.agente.clone(), src.clone(), comum::arred(t0.elapsed().as_secs_f64(), 2)));
                }
                Err(err) => {
                    falha = Some(err);
                    break;
                }
            }
        }
        match falha {
            None => {
                r.ok = true;
                r.saida = Some(saida.into());
            }
            Some(e) => r.erro = Some(e),
        }
        for b in &self.pastas_ram {
            let _ = fs::remove_dir_all(b); // a RAM sempre é liberada
        }
        if let Ok(it) = fs::read_dir(&self.job_dir) {
            for d in it.flatten() {
                if d.file_name().to_string_lossy().starts_with("quadros_") {
                    let _ = fs::remove_dir_all(d.path());
                }
            }
        }
        let etapas = Valor::Lista(r.etapas.iter().map(|(a, s, seg)| Valor::Obj(vec![
            ("agente".into(), t(a)), ("saida".into(), t(s)), ("segundos".into(), Valor::Num(*seg))])).collect());
        let artefatos = Valor::Obj(ctx.artefatos.iter().map(|(k, v)| (k.clone(), t(v))).collect());
        self.log("fim", vec![("ok", Valor::Bool(r.ok)), ("erro", opt(r.erro.as_deref())), ("notas", Valor::textos(ctx.notas.clone())),
                             ("artefatos", artefatos), ("etapas", etapas)]);
        r.notas = ctx.notas;
        r.artefatos = ctx.artefatos;
        r
    }
}

/// Testes que dependem de qual `sd-cli` está no PATH do processo rodam um de cada vez.
#[cfg(test)]
pub static TRAVA_SD_CLI: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod testes {
    use super::*;

    fn script(caminho: &str, corpo: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(caminho, format!("#!/bin/sh\n{}\n", corpo)).unwrap();
        fs::set_permissions(caminho, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn upscaler_na_gpu_roda_sob_o_guard_e_limite_de_memoria_para() {
        if comum::quem("ffmpeg").is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("mv-exec-{}", std::process::id())).to_string_lossy().into_owned();
        let _ = fs::remove_dir_all(&d);
        let raiz = comum::preparar_area(Some(&format!("{}/ws", d))).unwrap();
        fs::create_dir_all(format!("{}/bin", d)).unwrap();
        fs::create_dir_all(format!("{}/Modelos/realesrgan/models", raiz)).unwrap();
        fs::write(format!("{}/Modelos/realesrgan/models/realesr-animevideov3-x2.param", raiz), "7767517\n").unwrap();
        // "upscaler": dobra os quadros com o ffmpeg; guard falso: anota os argumentos e roda o que vem após "--"
        script(&format!("{}/bin/realesrgan-ncnn-vulkan", d),
               r#"while [ $# -gt 0 ]; do case "$1" in -i) I="$2";; -o) O="$2";; esac; shift; done
for f in "$I"/*.png; do ffmpeg -v error -y -i "$f" -vf scale=iw*2:ih*2 "$O/$(basename "$f")" || exit 1; done"#);
        script(&format!("{}/bin/guard", d), &format!(r#"echo "$@" >> {}/guard.args
while [ "$1" != "--" ]; do shift; done; shift; exec "$@""#, d));
        std::env::set_var("MINIVIDEO_GUARD_BIN", format!("{}/bin/guard", d));
        let src = format!("{}/in.mp4", d);
        let ok = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=64x36:rate=5", "-t", "1",
                                               "-pix_fmt", "yuv420p", &src]).status().unwrap();
        assert!(ok.success());
        let ds = vec![crate::dispositivos::Dispositivo::novo("cpu", "cpu", "CPU", None, None),
                      crate::dispositivos::Dispositivo::novo("amdgpu:card0", "vulkan-dgpu", "RX 580", Some(8192.0), Some("amdgpu"))];
        let ats = agentes::rotear_todos(&ds, &agentes::pastas_de_modelos(&raiz), &[format!("{}/bin", d)]);
        let plano = agentes::planejar_regras("aumente a resolução para 144p");
        let mut ex = Executor::novo(&raiz, ats.clone(), true);
        ex.preferir_vaapi = false;
        let r = ex.executar(&plano, &src, &format!("{}/out.mp4", d), Some("gpu1"));
        assert!(r.ok, "{:?}", r.erro);
        assert_eq!(sondar(&format!("{}/out.mp4", d)).unwrap().altura, Some(144));
        let args = fs::read_to_string(format!("{}/guard.args", d)).unwrap();
        assert!(args.starts_with("run --job-id gpu1 --device amdgpu:card0 --log-dir ") && args.contains("--permitir-sem-gpu --"));
        assert_eq!(args.lines().count(), 1, "só a etapa de GPU passa pelo guard");
        assert!(!std::path::Path::new("/dev/shm/minivideo-gpu1").exists(), "RAM liberada");
        assert!(!std::path::Path::new(&format!("{}/Jobs/gpu1/quadros_esrgan_in", raiz)).exists());

        let mut ex = Executor::novo(&raiz, ats, false);
        ex.limites.memoria_max_mib = 0.5;
        let r = ex.executar(&plano, &src, &format!("{}/out2.mp4", d), Some("mem1"));
        assert!(!r.ok && r.erro.as_deref().unwrap_or("").contains("memória acima do limite (0 MiB)"), "{:?}", r.erro);
        std::env::remove_var("MINIVIDEO_GUARD_BIN");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn gerador_chama_sd_cli_sem_entrada_e_exporta_mp4() {
        let _trava = TRAVA_SD_CLI.lock().unwrap_or_else(|e| e.into_inner());
        if comum::quem("ffmpeg").is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("mv-gera-{}", std::process::id())).to_string_lossy().into_owned();
        let _ = fs::remove_dir_all(&d);
        let raiz = comum::preparar_area(Some(&format!("{}/ws", d))).unwrap();
        fs::create_dir_all(format!("{}/bin", d)).unwrap();
        let ds = vec![crate::dispositivos::Dispositivo::novo("cpu", "cpu", "CPU", None, None),
                      crate::dispositivos::Dispositivo::novo("amdgpu:card0", "vulkan-dgpu", "RX 580", Some(8192.0), Some("amdgpu"))];
        let pastas = agentes::pastas_de_modelos(&raiz);
        let extras = [format!("{}/bin", d)];
        let g = agentes::agente("gerador").unwrap();
        // sem sd-cli e sem pesos: indisponível, dizendo o que falta
        let a = agentes::rotear(g, &ds, &pastas, &extras);
        assert!(!a.disponivel);
        for falta in ["ferramenta ausente: sd-cli", "Modelos/video/difusao/*", "Modelos/video/vae/*", "Modelos/video/texto/*"] {
            assert!(a.motivos.iter().any(|m| m.contains(falta)), "{:?}", a.motivos);
        }
        // sd-cli falso: anota os argumentos e grava um .avi curto com o ffmpeg
        script(&format!("{}/bin/sd-cli", d), &format!(r#"echo "$@" > {}/sd.args
while [ $# -gt 0 ]; do case "$1" in -o) O="$2";; esac; shift; done
exec ffmpeg -v error -y -f lavfi -i testsrc2=size=64x36:rate=16 -frames:v 33 -c:v mjpeg "$O""#, d));
        for (pasta, nome) in [("difusao", "Wan2.2-TI2V-5B-Q4_K_M.gguf"), ("vae", "wan2.2_vae.safetensors"), ("texto", "umt5-xxl-encoder-Q8_0.gguf")] {
            fs::create_dir_all(format!("{}/Modelos/video/{}", raiz, pasta)).unwrap();
            fs::write(format!("{}/Modelos/video/{}/{}", raiz, pasta, nome), "x").unwrap();
        }
        let a = agentes::rotear(g, &ds, &pastas, &extras);
        assert!(a.disponivel, "{:?}", a.motivos);
        assert_eq!(a.dispositivo.as_ref().unwrap().id, "amdgpu:card0");
        assert!(a.motivos.iter().any(|m| m.starts_with("experimental:")));
        // GPU pequena demais: recusa
        let pequena = vec![crate::dispositivos::Dispositivo::novo("amdgpu:card0", "vulkan-dgpu", "RX 560", Some(4096.0), Some("amdgpu"))];
        assert!(!agentes::rotear(g, &pequena, &pastas, &extras).disponivel);

        let ats = agentes::rotear_todos(&ds, &pastas, &extras);
        let plano = agentes::planejar_regras("crie um vídeo de um gato andando na praia");
        assert_eq!(plano.etapas.iter().map(|e| e.agente.as_str()).collect::<Vec<_>>(), ["gerador", "exportador"]);
        let mut ex = Executor::novo(&raiz, ats, false);
        ex.preferir_vaapi = false;
        let saida = format!("{}/gato.mp4", d);
        let r = ex.executar(&plano, "", &saida, Some("gera1"));
        assert!(r.ok, "{:?}", r.erro);
        let info = sondar(&saida).unwrap();
        assert_eq!(info.altura, Some(36));
        assert!((info.duracao - 33.0 / 16.0).abs() < 0.2, "{}", info.duracao);
        let args = fs::read_to_string(format!("{}/sd.args", d)).unwrap();
        for x in ["-M vid_gen --diffusion-model ", "/Modelos/video/difusao/Wan2.2-TI2V-5B-Q4_K_M.gguf --vae ",
                  "-p crie um vídeo de um gato andando na praia --sampling-method euler --steps 20 --cfg-scale 6 --flow-shift 3",
                  "--video-frames 33 --fps 16 --offload-to-cpu --vae-tiling --max-vram -1"] {
            assert!(args.contains(x), "{} não está em {}", x, args);
        }
        assert!(r.notas.iter().any(|n| n.contains("Wan2.2 TI2V, 20 passos")), "{:?}", r.notas);

        // FastWan: perfil de 3 passos
        fs::remove_file(format!("{}/Modelos/video/difusao/Wan2.2-TI2V-5B-Q4_K_M.gguf", raiz)).unwrap();
        fs::write(format!("{}/Modelos/video/difusao/fastwan_ti2v_5b_q8_0.gguf", raiz), "x").unwrap();
        let ats = agentes::rotear_todos(&ds, &pastas, &extras);
        let mut ex = Executor::novo(&raiz, ats, false);
        ex.preferir_vaapi = false;
        assert!(ex.executar(&plano, "", &format!("{}/gato2.mp4", d), Some("gera2")).ok);
        let args = fs::read_to_string(format!("{}/sd.args", d)).unwrap();
        assert!(args.contains("--sampling-method lcm --steps 3 --cfg-scale 1 --sigmas 1,0.757,0.522,0"), "{}", args);

        // editar sem entrada continua recusado
        let r = ex.executar(&agentes::planejar_regras("normalize o volume"), "", &format!("{}/x.mp4", d), Some("gera3"));
        assert_eq!(r.erro.as_deref(), Some("entrada não existe: "));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn estimativa_de_quadros() {
        let pequeno = Info { largura: 320, altura: Some(180), duracao: 1.0, fps: Some(10.0), ..Default::default() };
        let x = estimar_quadros_mib(&pequeno, 2.0);
        assert!(0.0 < x && x < 5.0);
        assert!(job_id_valido("job-1.a_b") && !job_id_valido("a/b") && !job_id_valido(""));
    }
}
