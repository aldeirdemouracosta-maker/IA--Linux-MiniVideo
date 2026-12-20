//! Coleta de sensores de GPU — SOMENTE LEITURA, sem root.
//!
//! Este módulo só lê: nenhuma função escreve em sysfs, altera clocks, voltagens, curva de
//! ventoinha ou firmware (um teste confere que este arquivo não chama nenhuma API de escrita).
//! Sensor que não existe ou não pode ser lido vira `None` (indisponível), nunca valor inventado.

use crate::json::Valor;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Métricas conhecidas. Toda leitura traz todas; `None` = indisponível.
pub const METRICAS: [&str; 14] = [
    "temp_edge_c", "temp_hotspot_c", "temp_mem_c", "load_pct", "vram_used_mib", "vram_total_mib",
    "power_w", "power_cap_w", "fan_rpm", "fan_pct", "sclk_mhz", "mclk_mhz", "temp_cpu_c", "temp_cpu_crit_c",
];

/// Drivers hwmon de temperatura da CPU: Intel (coretemp, ex.: Xeon E5 v2) e AMD (k10temp, zenpower).
const HWMON_CPU: [&str; 3] = ["coretemp", "k10temp", "zenpower"];

/// Temperatura da CPU pelo hwmon (somente leitura): a mais alta entre núcleos e pacotes (vários
/// soquetes contam todos) e o menor `crit` informado pelo próprio processador.
pub fn ler_cpu(sysfs: &Path) -> (Option<f64>, Option<f64>) {
    let Ok(entradas) = fs::read_dir(sysfs.join("class/hwmon")) else { return (None, None) };
    let mut nomes: Vec<PathBuf> = entradas.flatten().map(|e| e.path()).collect();
    nomes.sort();
    let (mut temp, mut crit): (Option<f64>, Option<f64>) = (None, None);
    for hw in nomes {
        if !HWMON_CPU.contains(&ler_texto(&hw.join("name")).unwrap_or_default().as_str()) {
            continue;
        }
        for i in 1..=128 {
            if let Some(v) = ler_numero(&hw.join(format!("temp{}_input", i)), 1000.0) {
                temp = Some(temp.map_or(v, |t: f64| t.max(v)));
            }
            if let Some(c) = ler_numero(&hw.join(format!("temp{}_crit", i)), 1000.0).filter(|c| *c > 0.0) {
                crit = Some(crit.map_or(c, |m: f64| m.min(c)));
            }
        }
    }
    (temp, crit)
}

pub const AMD_VENDOR: &str = "0x1002";
pub const NVIDIA_VENDOR: &str = "0x10de";

#[derive(Clone, Debug, Default)]
pub struct Dispositivo {
    pub id: String, // ex.: "amdgpu:card0", "nvidia:0"
    pub backend: String,
    pub vendor: String,
    pub pci_device: Option<String>,
    pub pci_slot: Option<String>,
    pub driver: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>, // diretório sysfs do dispositivo
}

impl Dispositivo {
    pub fn json(&self) -> Valor {
        let t = |v: &Option<String>| v.clone().map(Valor::Texto).unwrap_or(Valor::Nulo);
        Valor::Obj(vec![
            ("id".into(), Valor::Texto(self.id.clone())),
            ("backend".into(), Valor::Texto(self.backend.clone())),
            ("vendor".into(), Valor::Texto(self.vendor.clone())),
            ("pci_device".into(), t(&self.pci_device)),
            ("pci_slot".into(), t(&self.pci_slot)),
            ("driver".into(), t(&self.driver)),
            ("name".into(), t(&self.name)),
            ("path".into(), t(&self.path)),
        ])
    }
}

#[derive(Clone, Debug)]
pub struct Leitura {
    pub device_id: String,
    pub backend: String,
    pub timestamp: f64,
    pub metricas: Vec<(&'static str, Option<f64>)>,
    pub erros: Vec<String>,
}

pub fn metricas_vazias() -> Vec<(&'static str, Option<f64>)> {
    METRICAS.iter().map(|k| (*k, None)).collect()
}

pub fn agora() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

impl Leitura {
    #[allow(dead_code)]
    pub fn vazia(device_id: &str, backend: &str, erro: String) -> Leitura {
        Leitura { device_id: device_id.into(), backend: backend.into(), timestamp: agora(),
                  metricas: metricas_vazias(), erros: vec![erro] }
    }

    pub fn get(&self, chave: &str) -> Option<f64> {
        self.metricas.iter().find(|(k, _)| *k == chave).and_then(|(_, v)| *v)
    }

    fn put(&mut self, chave: &str, valor: Option<f64>) {
        if let Some(p) = self.metricas.iter_mut().find(|(k, _)| *k == chave) {
            p.1 = valor;
        }
    }

    pub fn indisponiveis(&self) -> Vec<&'static str> {
        self.metricas.iter().filter(|(_, v)| v.is_none()).map(|(k, _)| *k).collect()
    }

    pub fn metricas_json(&self) -> Valor {
        Valor::Obj(self.metricas.iter().map(|(k, v)| (k.to_string(), Valor::de_opcao(*v))).collect())
    }

    pub fn json(&self) -> Valor {
        Valor::Obj(vec![
            ("device_id".into(), Valor::Texto(self.device_id.clone())),
            ("backend".into(), Valor::Texto(self.backend.clone())),
            ("timestamp".into(), Valor::Num(self.timestamp)),
            ("metrics".into(), self.metricas_json()),
            ("unavailable".into(), Valor::textos(self.indisponiveis())),
            ("errors".into(), Valor::textos(self.erros.clone())),
        ])
    }

    /// Lê as métricas de um JSON vindo de fora (entrada do comando `avaliar`).
    pub fn de_metricas(m: &Valor) -> Leitura {
        let mut l = Leitura { device_id: String::new(), backend: String::new(), timestamp: agora(),
                              metricas: metricas_vazias(), erros: Vec::new() };
        for k in METRICAS {
            l.put(k, m.get(k).and_then(Valor::num));
        }
        l
    }
}

/// Único ponto de acesso a arquivos: `fs::read_to_string` abre em modo leitura.
fn ler_texto(caminho: &Path) -> Option<String> {
    fs::read_to_string(caminho).ok().map(|s| s.trim().to_string())
}

fn ler_numero(caminho: &Path, escala: f64) -> Option<f64> {
    let t = ler_texto(caminho)?;
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().map(|v| v / escala)
}

/// pp_dpm_sclk / pp_dpm_mclk: devolve o nível marcado com '*' (ex.: "7: 1340Mhz *").
fn dpm_atual_mhz(caminho: &Path) -> Option<f64> {
    let t = ler_texto(caminho)?;
    for linha in t.lines() {
        if !linha.trim_end().ends_with('*') {
            continue;
        }
        let baixa = linha.to_lowercase();
        let pos = baixa.find("mhz")?;
        let antes = baixa[..pos].trim_end();
        let digitos: String = antes.chars().rev().take_while(|c| c.is_ascii_digit()).collect();
        if !digitos.is_empty() {
            return digitos.chars().rev().collect::<String>().parse().ok();
        }
    }
    None
}

fn nome_final(p: &Path) -> Option<String> {
    p.file_name().map(|n| n.to_string_lossy().into_owned())
}

pub trait Backend {
    fn nome(&self) -> &'static str;
    fn descobrir(&self) -> Vec<Dispositivo>;
    fn ler(&self, d: &Dispositivo) -> Leitura;
}

/// /sys/class/drm/cardN/device e o hwmon dele (driver amdgpu). Validado com árvore sysfs
/// simulada no layout da Polaris (RX 580); na placa real: `minivideo-guard detect`.
pub struct Amdgpu {
    pub sysfs: PathBuf,
}

impl Amdgpu {
    fn hwmon(dev: &Path) -> Option<PathBuf> {
        let mut nomes: Vec<String> = fs::read_dir(dev.join("hwmon")).ok()?
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.starts_with("hwmon"))
            .collect();
        nomes.sort();
        nomes.first().map(|n| dev.join("hwmon").join(n))
    }
}

fn e_cartao(nome: &str) -> bool {
    nome.len() > 4 && nome.starts_with("card") && nome[4..].chars().all(|c| c.is_ascii_digit())
}

fn e_slot_pci(nome: &str) -> bool {
    let b = nome.as_bytes();
    b.len() >= 5 && b[..4].iter().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) && b[4] == b':'
}

impl Backend for Amdgpu {
    fn nome(&self) -> &'static str {
        "amdgpu"
    }

    fn descobrir(&self) -> Vec<Dispositivo> {
        let drm = self.sysfs.join("class").join("drm");
        let mut nomes: Vec<String> = match fs::read_dir(&drm) {
            Ok(it) => it.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned())).collect(),
            Err(_) => return Vec::new(),
        };
        nomes.sort();
        let mut out = Vec::new();
        for n in nomes.into_iter().filter(|n| e_cartao(n)) {
            let dev = drm.join(&n).join("device");
            if ler_texto(&dev.join("vendor")).as_deref() != Some(AMD_VENDOR) {
                continue;
            }
            let driver = fs::canonicalize(dev.join("driver")).ok().and_then(|p| nome_final(&p));
            let slot = fs::canonicalize(&dev).ok().and_then(|p| nome_final(&p));
            out.push(Dispositivo {
                id: format!("amdgpu:{}", n),
                backend: "amdgpu".into(),
                vendor: AMD_VENDOR.into(),
                pci_device: ler_texto(&dev.join("device")),
                pci_slot: slot.filter(|s| e_slot_pci(s)),
                driver,
                name: None,
                path: Some(dev.to_string_lossy().into_owned()),
            });
        }
        out
    }

    fn ler(&self, d: &Dispositivo) -> Leitura {
        let mut l = Leitura { device_id: d.id.clone(), backend: "amdgpu".into(), timestamp: agora(),
                              metricas: metricas_vazias(), erros: Vec::new() };
        let dev = PathBuf::from(d.path.clone().unwrap_or_default());
        if d.driver.as_deref() != Some("amdgpu") {
            l.erros.push(format!("driver '{}' não é amdgpu: sensores amdgpu indisponíveis",
                                 d.driver.as_deref().unwrap_or("None")));
        }
        l.put("load_pct", ler_numero(&dev.join("gpu_busy_percent"), 1.0));
        l.put("vram_used_mib", ler_numero(&dev.join("mem_info_vram_used"), 1048576.0));
        l.put("vram_total_mib", ler_numero(&dev.join("mem_info_vram_total"), 1048576.0));
        l.put("sclk_mhz", dpm_atual_mhz(&dev.join("pp_dpm_sclk")));
        l.put("mclk_mhz", dpm_atual_mhz(&dev.join("pp_dpm_mclk")));

        match Amdgpu::hwmon(&dev) {
            None => l.erros.push("hwmon ausente: temperatura, potência e ventoinha indisponíveis".into()),
            Some(hw) => {
                for i in 1..=5 {
                    let Some(v) = ler_numero(&hw.join(format!("temp{}_input", i)), 1000.0) else { continue };
                    let rotulo = ler_texto(&hw.join(format!("temp{}_label", i)))
                        .unwrap_or_else(|| if i == 1 { "edge".into() } else { String::new() });
                    // Kernels antigos não expõem label; temp1 do amdgpu é sempre "edge".
                    let chave = match rotulo.as_str() {
                        "edge" => Some("temp_edge_c"),
                        "junction" => Some("temp_hotspot_c"),
                        "mem" => Some("temp_mem_c"),
                        _ => None,
                    };
                    if let Some(k) = chave {
                        l.put(k, Some(v));
                    }
                }
                let potencia = ler_numero(&hw.join("power1_average"), 1e6)
                    .or_else(|| ler_numero(&hw.join("power1_input"), 1e6));
                l.put("power_w", potencia);
                l.put("power_cap_w", ler_numero(&hw.join("power1_cap"), 1e6));
                l.put("fan_rpm", ler_numero(&hw.join("fan1_input"), 1.0));
                let pwm = ler_numero(&hw.join("pwm1"), 1.0);
                let pwm_max = ler_numero(&hw.join("pwm1_max"), 1.0).filter(|v| *v != 0.0).unwrap_or(255.0);
                l.put("fan_pct", pwm.map(|p| (p * 1000.0 / pwm_max).round() / 10.0));
            }
        }
        let (cpu, crit) = ler_cpu(&self.sysfs);
        l.put("temp_cpu_c", cpu);
        l.put("temp_cpu_crit_c", crit);
        l
    }
}

pub const NVIDIA_CONSULTA: &str = "index,pci.bus_id,name,temperature.gpu,utilization.gpu,memory.used,\
memory.total,power.draw,power.limit,fan.speed,clocks.sm,clocks.mem";

/// Linhas do `nvidia-smi --format=csv,noheader,nounits`; "[N/A]", "N/A" e vazio viram None.
pub fn ler_csv_nvidia(texto: &str) -> Vec<Vec<(String, Option<String>)>> {
    let chaves: Vec<&str> = NVIDIA_CONSULTA.split(',').collect();
    texto.trim().lines().filter_map(|linha| {
        let partes: Vec<&str> = linha.split(',').map(str::trim).collect();
        if partes.len() != chaves.len() {
            return None;
        }
        Some(chaves.iter().zip(partes).map(|(k, v)| {
            let valor = if v.starts_with('[') || v.is_empty() || v == "N/A" { None } else { Some(v.to_string()) };
            (k.to_string(), valor)
        }).collect())
    }).collect()
}

fn campo<'a>(linha: &'a [(String, Option<String>)], chave: &str) -> Option<&'a str> {
    linha.iter().find(|(k, _)| k == chave).and_then(|(_, v)| v.as_deref())
}

fn no_path(programa: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(programa)).find(|p| p.is_file())
}

/// NVIDIA via `nvidia-smi` (somente consulta). NÃO validado em hardware NVIDIA; o leitor do CSV
/// tem teste com saída de exemplo. O nvidia-smi não expõe hotspot: fica indisponível.
pub struct Nvidia {
    pub binario: Option<PathBuf>,
    pub limite: Duration,
}

impl Nvidia {
    pub fn novo() -> Nvidia {
        Nvidia { binario: no_path("nvidia-smi"), limite: Duration::from_secs(5) }
    }

    fn consultar(&self) -> Vec<Vec<(String, Option<String>)>> {
        let Some(bin) = &self.binario else { return Vec::new() };
        let Ok(mut filho) = Command::new(bin)
            .arg(format!("--query-gpu={}", NVIDIA_CONSULTA))
            .arg("--format=csv,noheader,nounits")
            .stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return Vec::new() };
        let inicio = Instant::now();
        loop {
            match filho.try_wait() {
                Ok(Some(st)) => {
                    let mut saida = String::new();
                    if let Some(mut o) = filho.stdout.take() {
                        let _ = std::io::Read::read_to_string(&mut o, &mut saida);
                    }
                    return if st.success() { ler_csv_nvidia(&saida) } else { Vec::new() };
                }
                Ok(None) if inicio.elapsed() < self.limite => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = filho.kill();
                    let _ = filho.wait();
                    return Vec::new();
                }
            }
        }
    }
}

impl Backend for Nvidia {
    fn nome(&self) -> &'static str {
        "nvidia"
    }

    fn descobrir(&self) -> Vec<Dispositivo> {
        self.consultar().iter().map(|r| Dispositivo {
            id: format!("nvidia:{}", campo(r, "index").unwrap_or("?")),
            backend: "nvidia".into(),
            vendor: NVIDIA_VENDOR.into(),
            pci_slot: campo(r, "pci.bus_id").map(String::from),
            driver: Some("nvidia".into()),
            name: campo(r, "name").map(String::from),
            ..Default::default()
        }).collect()
    }

    fn ler(&self, d: &Dispositivo) -> Leitura {
        let mut l = Leitura { device_id: d.id.clone(), backend: "nvidia".into(), timestamp: agora(),
                              metricas: metricas_vazias(), erros: Vec::new() };
        let idx = d.id.split_once(':').map(|(_, i)| i).unwrap_or("");
        let linhas = self.consultar();
        match linhas.iter().find(|r| campo(r, "index") == Some(idx)) {
            None => l.erros.push("nvidia-smi não respondeu para este dispositivo".into()),
            Some(r) => {
                let f = |k: &str| campo(r, k).and_then(|v| v.parse::<f64>().ok());
                for (metrica, chave) in [("temp_edge_c", "temperature.gpu"), ("load_pct", "utilization.gpu"),
                                         ("vram_used_mib", "memory.used"), ("vram_total_mib", "memory.total"),
                                         ("power_w", "power.draw"), ("power_cap_w", "power.limit"),
                                         ("fan_pct", "fan.speed"), ("sclk_mhz", "clocks.sm"), ("mclk_mhz", "clocks.mem")] {
                    l.put(metrica, f(chave));
                }
            }
        }
        let (cpu, crit) = ler_cpu(Path::new("/sys"));
        l.put("temp_cpu_c", cpu);
        l.put("temp_cpu_crit_c", crit);
        l
    }
}

#[cfg(test)]
pub mod testes {
    use super::*;
    use std::os::unix::fs::symlink;

    fn w(p: &Path, t: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, t).unwrap();
    }

    /// Árvore sysfs simulada no layout do amdgpu para uma RX 580 (Polaris), como no conftest.py.
    pub fn polaris(raiz: &Path, temp: f64, hwmon: bool, driver: &str) -> PathBuf {
        let pci = raiz.join("sys/devices/pci0000:00/0000:00:02.0/0000:03:00.0");
        w(&pci.join("vendor"), "0x1002\n");
        w(&pci.join("device"), "0x6fdf\n");
        let drv = raiz.join("sys/bus/pci/drivers").join(driver);
        fs::create_dir_all(&drv).unwrap();
        symlink(&drv, pci.join("driver")).unwrap();
        w(&pci.join("gpu_busy_percent"), "97\n");
        w(&pci.join("mem_info_vram_used"), &(512u64 * 1048576).to_string());
        w(&pci.join("mem_info_vram_total"), &(8192u64 * 1048576).to_string());
        w(&pci.join("pp_dpm_sclk"), "0: 300Mhz\n1: 600Mhz\n7: 1340Mhz *\n");
        w(&pci.join("pp_dpm_mclk"), "0: 300Mhz\n2: 2000Mhz *\n");
        if hwmon {
            let hw = pci.join("hwmon/hwmon3");
            w(&hw.join("name"), "amdgpu");
            w(&hw.join("temp1_input"), &((temp * 1000.0) as i64).to_string());
            w(&hw.join("temp1_label"), "edge");
            w(&hw.join("power1_average"), "90000000");
            w(&hw.join("power1_cap"), "185000000");
            w(&hw.join("fan1_input"), "1200");
            w(&hw.join("pwm1"), "128");
            w(&hw.join("pwm1_max"), "255");
        }
        let drm = raiz.join("sys/class/drm");
        fs::create_dir_all(drm.join("card0")).unwrap();
        symlink(&pci, drm.join("card0/device")).unwrap();
        fs::create_dir_all(drm.join("card0-DP-1")).unwrap(); // conector: deve ser ignorado
        pci
    }

    pub fn tmp(nome: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("guard-{}-{}-{}", nome, std::process::id(), agora().to_bits()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn descobre_polaris_e_ignora_conectores() {
        let r = tmp("desc");
        polaris(&r, 60.0, true, "amdgpu");
        let devs = Amdgpu { sysfs: r.join("sys") }.descobrir();
        assert_eq!(devs.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["amdgpu:card0"]);
        assert_eq!(devs[0].driver.as_deref(), Some("amdgpu"));
        assert_eq!(devs[0].pci_device.as_deref(), Some("0x6fdf"));
        assert_eq!(devs[0].pci_slot.as_deref(), Some("0000:03:00.0"));
    }

    #[test]
    fn le_valores_da_polaris_e_hotspot_indisponivel() {
        let r = tmp("ler");
        polaris(&r, 60.0, true, "amdgpu");
        let b = Amdgpu { sysfs: r.join("sys") };
        let l = b.ler(&b.descobrir()[0]);
        assert_eq!(l.get("temp_edge_c"), Some(60.0));
        assert_eq!(l.get("load_pct"), Some(97.0));
        assert_eq!(l.get("vram_used_mib"), Some(512.0));
        assert_eq!(l.get("vram_total_mib"), Some(8192.0));
        assert_eq!(l.get("power_w"), Some(90.0));
        assert_eq!(l.get("power_cap_w"), Some(185.0));
        assert_eq!(l.get("fan_rpm"), Some(1200.0));
        assert_eq!(l.get("fan_pct"), Some(50.2));
        assert_eq!(l.get("sclk_mhz"), Some(1340.0));
        assert_eq!(l.get("mclk_mhz"), Some(2000.0));
        // Polaris não expõe hotspot/memória: indisponível, nunca inventado.
        assert!(l.indisponiveis().contains(&"temp_hotspot_c") && l.indisponiveis().contains(&"temp_mem_c"));
    }

    #[test]
    fn sem_hwmon_fica_indisponivel() {
        let r = tmp("hw");
        polaris(&r, 60.0, false, "amdgpu");
        let b = Amdgpu { sysfs: r.join("sys") };
        let l = b.ler(&b.descobrir()[0]);
        assert!(l.get("temp_edge_c").is_none() && l.get("fan_rpm").is_none());
        assert!(l.erros.iter().any(|e| e.contains("hwmon ausente")));
    }

    #[test]
    fn driver_que_nao_e_amdgpu_e_avisado() {
        let r = tmp("drv");
        polaris(&r, 60.0, false, "radeon");
        let b = Amdgpu { sysfs: r.join("sys") };
        let l = b.ler(&b.descobrir()[0]);
        assert!(l.erros.iter().any(|e| e.contains("radeon")));
    }

    #[test]
    fn ler_sensores_nao_altera_nenhum_arquivo() {
        let r = tmp("ro");
        polaris(&r, 60.0, true, "amdgpu");
        fn foto(p: &Path, out: &mut Vec<(PathBuf, Vec<u8>, Option<SystemTime>)>) {
            for e in fs::read_dir(p).unwrap().flatten() {
                let caminho = e.path();
                let meta = fs::symlink_metadata(&caminho).unwrap();
                if meta.is_dir() {
                    foto(&caminho, out);
                } else if meta.is_file() {
                    out.push((caminho.clone(), fs::read(&caminho).unwrap(), meta.modified().ok()));
                }
            }
        }
        let (mut antes, mut depois) = (Vec::new(), Vec::new());
        foto(&r, &mut antes);
        let b = Amdgpu { sysfs: r.join("sys") };
        for d in b.descobrir() {
            b.ler(&d);
        }
        foto(&r, &mut depois);
        assert_eq!(antes, depois);
    }

    #[test]
    fn modulo_de_sensores_nao_usa_api_de_escrita() {
        // Regra do projeto: a camada de sensores é somente leitura. Confere o próprio código-fonte
        // (fora deste bloco de testes, que precisa escrever a árvore simulada).
        let fonte = include_str!("sensores.rs");
        let codigo = fonte.split("#[cfg(test)]").next().unwrap();
        for proibido in ["fs::write", "OpenOptions", "File::create", ".write(", "write_all", "set_permissions",
                         "remove_file", "rename("] {
            assert!(!codigo.contains(proibido), "API de escrita na camada de sensores: {}", proibido);
        }
    }

    #[test]
    fn cpu_pega_o_nucleo_mais_quente_e_o_menor_crit() {
        let raiz = tmp("cpu");
        let hw = raiz.join("sys/class/hwmon");
        w(&hw.join("hwmon0/name"), "amdgpu\n");
        w(&hw.join("hwmon0/temp1_input"), "99000"); // GPU: não conta como CPU
        w(&hw.join("hwmon1/name"), "coretemp\n");
        w(&hw.join("hwmon1/temp1_input"), "61000"); // pacote
        w(&hw.join("hwmon1/temp1_crit"), "80000");
        w(&hw.join("hwmon1/temp2_input"), "67000");
        w(&hw.join("hwmon1/temp2_crit"), "80000");
        w(&hw.join("hwmon2/name"), "coretemp\n"); // segundo soquete
        w(&hw.join("hwmon2/temp1_input"), "58000");
        w(&hw.join("hwmon2/temp1_crit"), "78000");
        assert_eq!(ler_cpu(&raiz.join("sys")), (Some(67.0), Some(78.0)));
        assert_eq!(ler_cpu(&raiz.join("nao-existe")), (None, None));
    }

    #[test]
    fn leitura_amdgpu_traz_a_cpu() {
        let raiz = tmp("cpu-gpu");
        polaris(&raiz, 60.0, true, "amdgpu");
        w(&raiz.join("sys/class/hwmon/hwmon9/name"), "k10temp\n");
        w(&raiz.join("sys/class/hwmon/hwmon9/temp1_input"), "71500");
        let b = Amdgpu { sysfs: raiz.join("sys") };
        let l = b.ler(&b.descobrir()[0]);
        assert_eq!(l.get("temp_cpu_c"), Some(71.5));
        assert_eq!(l.get("temp_cpu_crit_c"), None);
    }

    #[test]
    fn csv_do_nvidia_smi_com_campo_nao_suportado() {
        let linhas = ler_csv_nvidia(
            "0, 00000000:01:00.0, NVIDIA RTX 4060 Ti, 55, 30, 1200, 16380, 80.5, 165.0, [N/A], 2500, 9000\n");
        assert_eq!(campo(&linhas[0], "name"), Some("NVIDIA RTX 4060 Ti"));
        assert_eq!(campo(&linhas[0], "fan.speed"), None);
        assert_eq!(campo(&linhas[0], "memory.total"), Some("16380"));
        assert!(ler_csv_nvidia("linha, curta\n").is_empty());
    }
}
