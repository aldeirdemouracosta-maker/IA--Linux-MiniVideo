//! Dispositivos de computação vistos pelos agentes.
//!
//! Cada GPU é um dispositivo independente. Classes:
//! - `cpu`: sempre existe.
//! - `vulkan-dgpu`: GPU AMD dedicada com amdgpu (ex.: RX 580).
//! - `vulkan-apu`: GPU integrada AMD (memória compartilhada com a RAM).
//! - `cuda`: GPU NVIDIA com driver e nvidia-smi.
//! - `vulkan-sw`: Vulkan por software (llvmpipe/lavapipe) — só para teste.
//! Nenhum modelo é dividido entre dispositivos diferentes.

use crate::audit;
use crate::json::Valor;

/// IDs PCI de APUs AMD conhecidas (lista parcial; o resto cai na heurística).
const APUS_AMD: [(&str, &str); 10] = [
    ("0x15dd", "Raven/Picasso"), ("0x15d8", "Picasso"), ("0x1636", "Renoir"), ("0x1638", "Cezanne"),
    ("0x164c", "Lucienne"), ("0x15e7", "Barcelo"), ("0x1681", "Rembrandt"), ("0x15bf", "Phoenix"),
    ("0x1506", "Mendocino"), ("0x163f", "Van Gogh"),
];
const VRAM_DE_APU_MIB: f64 = 1024.0; // carve-out típico de APU; dGPUs amdgpu têm mais

#[derive(Debug, Clone, PartialEq)]
pub struct Dispositivo {
    pub id: String,
    pub tipo: String,
    pub nome: String,
    pub vram_mib: Option<f64>,
    pub driver: Option<String>,
    pub usavel: bool,
    pub notas: Vec<String>,
}

impl Dispositivo {
    pub fn novo(id: &str, tipo: &str, nome: &str, vram_mib: Option<f64>, driver: Option<&str>) -> Dispositivo {
        Dispositivo { id: id.into(), tipo: tipo.into(), nome: nome.into(), vram_mib, driver: driver.map(String::from),
                      usavel: true, notas: vec![] }
    }

    pub fn vulkan(&self) -> bool {
        matches!(self.tipo.as_str(), "vulkan-dgpu" | "vulkan-apu" | "vulkan-sw")
    }
}

fn apu(device: &str) -> Option<&'static str> {
    APUS_AMD.iter().find(|(d, _)| *d == device).map(|(_, n)| *n)
}

fn txt<'a>(v: &'a Valor, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Valor::texto)
}

fn lista<'a>(v: Option<&'a Valor>) -> &'a [Valor] {
    match v {
        Some(Valor::Lista(l)) => l,
        _ => &[],
    }
}

pub fn classificar(r: &Valor) -> Vec<Dispositivo> {
    let vazio = Valor::obj();
    let cpu = r.get("cpu").unwrap_or(&vazio);
    let flags = cpu.get("instrucoes").unwrap_or(&vazio);
    let mut c = Dispositivo::novo("cpu", "cpu", txt(cpu, "modelo").unwrap_or("CPU"), None, None);
    if flags.get("avx") == Some(&Valor::Bool(true)) && flags.get("avx2") != Some(&Valor::Bool(true)) {
        c.notas.push("sem AVX2: use binários compilados sem AVX2".into());
    }
    let mut ds = vec![c];
    let vk = r.get("vulkan").unwrap_or(&vazio);
    let nomes_vk: Vec<&str> = lista(vk.get("dispositivos")).iter().filter_map(|d| txt(d, "nome")).collect();
    let nomes_vk = nomes_vk.join(" ");
    let vk_amd = ["RADV", "AMD", "Radeon"].iter().any(|k| nomes_vk.contains(k));
    for g in lista(r.get("gpus")) {
        if txt(g, "vendor") != Some("0x1002") {
            continue;
        }
        let device = txt(g, "device").unwrap_or("");
        let vram = g.get("vram_mib").and_then(Valor::num);
        let eh_apu = apu(device).is_some() || vram.map_or(false, |v| v <= VRAM_DE_APU_MIB);
        let nome = txt(g, "nome").filter(|n| !n.is_empty()).map(String::from)
            .or_else(|| apu(device).map(String::from)).unwrap_or_else(|| format!("AMD {}", device));
        let driver = txt(g, "driver");
        let mut d = Dispositivo::novo(&format!("amdgpu:{}", txt(g, "card").unwrap_or("")),
                                      if eh_apu { "vulkan-apu" } else { "vulkan-dgpu" }, &nome, vram, driver);
        if eh_apu && apu(device).is_none() {
            d.notas.push("classificada como APU por heurística (VRAM dedicada pequena)".into());
        }
        if eh_apu {
            d.notas.push("APU: memória compartilhada com a RAM do sistema (GTT)".into());
        }
        if driver != Some("amdgpu") {
            d.usavel = false;
            d.notas.push(format!("driver '{}' em vez de amdgpu: sem Vulkan RADV nem sensores", audit::py(g.get("driver"))));
        } else if txt(vk, "estado") != Some("presente") || !vk_amd {
            d.usavel = false;
            d.notas.push("Vulkan RADV não confirmado (vulkaninfo)".into());
        }
        ds.push(d);
    }
    for g in lista(r.get("cuda").and_then(|c| c.get("gpus"))) {
        ds.push(Dispositivo::novo(&format!("nvidia:{}", txt(g, "indice").unwrap_or("")), "cuda", txt(g, "nome").unwrap_or(""),
                                  g.get("vram_mib").and_then(Valor::num), Some("nvidia")));
    }
    if nomes_vk.to_lowercase().contains("llvmpipe") && !ds.iter().any(|d| d.tipo != "cpu" && d.usavel) {
        let mut d = Dispositivo::novo("vulkan:llvmpipe", "vulkan-sw", "Vulkan por software (llvmpipe)", None, None);
        d.notas.push("sem GPU: Vulkan emulado na CPU, muito lento — só para teste".into());
        ds.push(d);
    }
    ds
}

pub fn detectar() -> Vec<Dispositivo> {
    classificar(&audit::collect(&audit::Opcoes { raiz: "/".into(), pastas_de_modelos: vec![], discos: vec![] }))
}

pub fn ram_disponivel_mib() -> Option<f64> {
    crate::comum::ler("/proc/meminfo")?.lines().find_map(|l| {
        l.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<f64>().ok().map(|k| k / 1024.0)
    })
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::json;

    #[test]
    fn rx580_apu_e_driver_errado() {
        let r = json::ler(r#"{"cpu": {"modelo": "Xeon", "instrucoes": {"avx": true, "avx2": false}},
          "vulkan": {"estado": "presente", "dispositivos": [{"nome": "AMD Radeon RX 580 (RADV POLARIS10)"}]},
          "gpus": [{"card": "card0", "vendor": "0x1002", "device": "0x6fdf", "driver": "amdgpu",
                    "nome": "AMD Polaris 20 XL (RX 580 2048SP)", "vram_mib": 8192},
                   {"card": "card1", "vendor": "0x1002", "device": "0x1636", "driver": "amdgpu", "nome": null, "vram_mib": 512},
                   {"card": "card2", "vendor": "0x1002", "device": "0x9999", "driver": "radeon", "nome": null, "vram_mib": null}],
          "cuda": {"gpus": [{"indice": "0", "nome": "RTX 3060", "vram_mib": 12288}]}}"#).unwrap();
        let d = classificar(&r);
        assert_eq!(d.iter().map(|x| x.tipo.as_str()).collect::<Vec<_>>(), ["cpu", "vulkan-dgpu", "vulkan-apu", "vulkan-dgpu", "cuda"]);
        assert!(d[0].notas[0].contains("AVX2"));
        assert!(d[1].usavel && d[1].vram_mib == Some(8192.0));
        assert_eq!(d[2].nome, "Renoir");
        assert!(!d[3].usavel && d[3].notas[0].contains("'radeon'"));
        assert_eq!(d[4].id, "nvidia:0");
    }

    #[test]
    fn so_llvmpipe_vira_vulkan_sw() {
        let r = json::ler(r#"{"cpu": {"instrucoes": {}}, "vulkan": {"estado": "somente_software",
          "dispositivos": [{"nome": "llvmpipe (LLVM 19)"}]}, "gpus": [], "cuda": {"gpus": []}}"#).unwrap();
        let d = classificar(&r);
        assert_eq!(d.last().unwrap().tipo, "vulkan-sw");
        assert_eq!(d[0].nome, "CPU");
    }
}
