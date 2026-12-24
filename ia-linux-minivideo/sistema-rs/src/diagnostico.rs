//! `minivideo-diagnostico`: relatório do hardware real num arquivo.
//!
//! Somente leitura e sem root: não altera clocks, ventoinha nem firmware (mesma
//! regra do Safety Guard). Os testes funcionais usam arquivos temporários em
//! /tmp e cada um tem tempo limite. O resultado vai para
//! Logs/diagnostico-<data>.txt (legível) e .json (para análise), prontos para
//! copiar num pendrive e enviar.

use crate::audit::{self, py};
use crate::comum::{self, cauda, py_float, Juntar};
use crate::json::{self, Valor};
use std::fs;

pub const OK: &str = "OK";
pub const FALHOU: &str = "FALHOU";
pub const AUSENTE: &str = "AUSENTE";

fn t(s: &str) -> Valor {
    Valor::Texto(s.to_string())
}

fn obj(pares: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(pares.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn opt(s: String) -> Valor {
    if s.is_empty() { Valor::Nulo } else { Valor::Texto(s) }
}

/// Executa e devolve {cmd, codigo, saida, segundos}; nunca falha.
pub fn rodar(cmd: &[&str], limite_s: f64) -> Valor {
    let r = comum::rodar(cmd, limite_s, None, Juntar::Sim);
    obj(vec![
        ("cmd", t(&cmd.join(" "))),
        ("codigo", r.codigo.map(|c| Valor::Num(c as f64)).unwrap_or(Valor::Nulo)),
        ("saida", t(&cauda(&r.texto, 6000))),
        ("segundos", Valor::Num(r.segundos)),
    ])
}

fn render_nodes() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir("/dev/dri").map(|it| {
        it.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("renderD"))
            .map(|n| format!("/dev/dri/{}", n)).collect()
    }).unwrap_or_default();
    v.sort();
    v
}

pub fn sistema() -> Valor {
    let flags = audit::flags_da_cpu(&comum::ler("/proc/cpuinfo").unwrap_or_default());
    fn dmi(k: &'static str) -> (&'static str, Valor) {
        (k, t(&comum::ler_limpo(&format!("/sys/class/dmi/id/{}", k))))
    }
    obj(vec![
        ("kernel", t(&comum::kernel())),
        ("boot", t(if std::path::Path::new("/sys/firmware/efi").is_dir() { "UEFI" } else { "BIOS/legado" })),
        ("cmdline", t(&comum::ler_limpo("/proc/cmdline"))),
        ("release", t(&comum::ler_limpo("/etc/minivideo-release"))),
        ("cpu_instrucoes", audit::instrucoes(&flags)),
        ("placa", obj(vec![dmi("board_vendor"), dmi("board_name"), dmi("bios_version"), dmi("bios_date")])),
    ])
}

pub fn placas_de_video() -> Valor {
    // só card0..card9, como o glob card[0-9] do Python
    Valor::Lista(audit::cartoes("/").into_iter().filter(|c| c.len() == 5).map(|c| {
        let dev = format!("/sys/class/drm/{}/device", c);
        let l = |f: &str| comum::ler_limpo(&format!("{}/{}", dev, f));
        obj(vec![
            ("card", t(&c)),
            ("vendor", t(&l("vendor"))),
            ("device", t(&l("device"))),
            ("driver", comum::nome_do_destino(&format!("{}/driver", dev)).map(Valor::Texto).unwrap_or(Valor::Nulo)),
            ("vram_total", opt(l("mem_info_vram_total"))),
            ("vbios", opt(l("vbios_version"))),
        ])
    }).collect())
}

pub fn coletas() -> Valor {
    let render = render_nodes();
    let vainfo: Vec<&str> = match render.first() {
        Some(r) => vec!["vainfo", "--display", "drm", "--device", r],
        None => vec!["vainfo"],
    };
    let mut c = obj(vec![
        ("lspci", rodar(&["lspci", "-nnk"], 30.0)),
        ("vulkaninfo", rodar(&["vulkaninfo", "--summary"], 30.0)),
        ("vainfo", rodar(&vainfo, 30.0)),
        ("aplay", rodar(&["aplay", "-l"], 30.0)),
        ("rede", rodar(&["ip", "-br", "addr"], 30.0)),
        ("discos", rodar(&["lsblk", "-o", "NAME,SIZE,TYPE,FSTYPE,LABEL,MOUNTPOINT,MODEL"], 30.0)),
        ("memoria", rodar(&["free", "-m"], 30.0)),
    ]);
    // dmesg costuma exigir root; sem permissão fica registrado, não é falha do hardware
    let mut d = rodar(&["dmesg"], 30.0);
    if d.get("codigo") == Some(&Valor::Num(0.0)) {
        let saida = d.get("saida").and_then(Valor::texto).unwrap_or("").to_string();
        let linhas: Vec<&str> = saida.lines().filter(|l| {
            let b = l.to_lowercase();
            ["amdgpu", "drm", "firmware", "error", "fail"].iter().any(|k| b.contains(k))
        }).collect();
        let ini = linhas.len().saturating_sub(150);
        d.set("saida", Valor::Texto(linhas[ini..].join("\n")));
    }
    c.set("dmesg_gpu", d);
    c
}

/// Sensores da GPU AMD pelo minivideo-guard (somente leitura).
pub fn sensores() -> Valor {
    let guard = std::env::var("MINIVIDEO_GUARD_BIN").unwrap_or_else(|_| "minivideo-guard".into());
    let r = comum::rodar(&[&guard, "--backend", "amdgpu", "sample", "--json"], 20.0, None, Juntar::Separados);
    if r.codigo != Some(0) {
        return Valor::Lista(vec![]);
    }
    let inicio = r.texto.find('[').unwrap_or(0);
    match json::ler(&r.texto[inicio..]) {
        Ok(Valor::Lista(l)) => Valor::Lista(l.into_iter().map(|x| obj(vec![
            ("id", x.get("device_id").cloned().unwrap_or(Valor::Nulo)),
            ("metricas", x.get("metrics").cloned().unwrap_or_else(Valor::obj)),
            ("avisos", x.get("errors").cloned().unwrap_or(Valor::Lista(vec![]))),
        ])).collect()),
        _ => Valor::Lista(vec![]),
    }
}

fn teste(nome: &str, mut r: Valor) -> Valor {
    let mut v = obj(vec![("teste", t(nome))]);
    if let Valor::Obj(p) = &mut r {
        for (k, x) in p.drain(..) {
            v.set(&k, x);
        }
    }
    v
}

/// Testes curtos que exercitam GPU e codificador de verdade.
pub fn testes_funcionais(completo: bool, pasta_modelos: &str) -> Valor {
    let mut res: Vec<Valor> = Vec::new();
    let tmp = format!("/tmp/minivideo-diag-{}-{}", std::process::id(), (comum::agora_s() * 1000.0) as u64);
    if fs::create_dir_all(&tmp).is_err() {
        return Valor::Lista(res);
    }
    let render = render_nodes();
    let clipe = format!("{}/clipe.mp4", tmp);
    res.push(teste("ffmpeg (CPU, libx264)", rodar(&["ffmpeg", "-y", "-v", "error", "-f", "lavfi", "-i",
        "testsrc2=size=640x360:rate=24", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p", &clipe], 60.0)));
    match render.first() {
        Some(r) => res.push(teste("VA-API h264 (RX 580 sem B-frames)", rodar(&["ffmpeg", "-y", "-v", "error",
            "-vaapi_device", r, "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=24", "-t", "2", "-vf",
            "format=nv12,hwupload", "-c:v", "h264_vaapi", "-bf", "0", &format!("{}/vaapi.mp4", tmp)], 60.0))),
        None => res.push(obj(vec![("teste", t("VA-API h264")), ("cmd", t("")), ("codigo", Valor::Nulo),
                                  ("saida", t("sem /dev/dri/renderD*")), ("segundos", Valor::Num(0.0))])),
    }
    let quadros = format!("{}/q", tmp);
    let _ = fs::create_dir_all(&quadros);
    rodar(&["ffmpeg", "-v", "error", "-i", &clipe, "-frames:v", "2", &format!("{}/%08d.png", quadros)], 30.0);
    let rife = "/usr/share/minivideo/modelos/rife/rife-v4.6";
    if std::path::Path::new(rife).is_dir() {
        let saida = format!("{}/qr", tmp);
        let _ = fs::create_dir_all(&saida);
        res.push(teste("RIFE (Vulkan)", rodar(&["rife-ncnn-vulkan", "-i", &quadros, "-o", &saida, "-m", rife, "-n", "4"],
                                              120.0)));
    }
    let esr = "/usr/share/minivideo/modelos/realesrgan/models";
    if std::path::Path::new(esr).is_dir() {
        res.push(teste("Real-ESRGAN (Vulkan)", rodar(&["realesrgan-ncnn-vulkan", "-i", &format!("{}/00000001.png", quadros),
            "-o", &format!("{}/up.png", tmp), "-m", esr, "-n", "realesr-animevideov3", "-s", "2"], 120.0)));
    }
    if completo {
        let llm = format!("{}/llm", pasta_modelos);
        let mut ggufs: Vec<(u64, String)> = fs::read_dir(&llm).map(|it| {
            it.flatten().filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.ends_with(".gguf").then(|| (e.metadata().map_or(0, |m| m.len()), format!("{}/{}", llm, n)))
            }).collect()
        }).unwrap_or_default();
        ggufs.sort();
        if let Some((_, g)) = ggufs.first() {
            let nome = g.rsplit('/').next().unwrap_or(g);
            res.push(teste(&format!("llama-bench {} (Vulkan)", nome),
                           rodar(&["llama-bench", "-m", g, "-p", "64", "-n", "32", "-ngl", "99", "-o", "json"], 600.0)));
        }
    }
    let _ = fs::remove_dir_all(&tmp);
    for x in res.iter_mut() {
        let r = match x.get("codigo") {
            None | Some(Valor::Nulo) => AUSENTE,
            Some(Valor::Num(n)) if *n == 0.0 => OK,
            _ => FALHOU,
        };
        x.set("resultado", t(r));
    }
    Valor::Lista(res)
}

pub fn montar(completo: bool, funcionais: bool, raiz: &str) -> Valor {
    let modelos = format!("{}/Modelos", raiz);
    let mut auditoria_pastas = vec![modelos.clone(), comum::MODELOS_DO_SISTEMA.to_string()];
    if let Ok(m) = std::env::var("MINI_IA_VIDEOS_MODELS") {
        if !m.is_empty() {
            auditoria_pastas.push(m);
        }
    }
    obj(vec![
        ("formato", t("minivideo-diagnostico/1")),
        ("gerado_em", t(&comum::carimbo_local(&comum::hora_local(), true))),
        ("sistema", sistema()),
        ("placas_de_video", placas_de_video()),
        ("sensores", sensores()),
        ("coletas", coletas()),
        ("testes", if funcionais { testes_funcionais(completo, &modelos) } else { Valor::Lista(vec![]) }),
        ("auditoria", audit::collect(&audit::Opcoes { raiz: "/".into(), pastas_de_modelos: auditoria_pastas,
                                                       discos: audit::discos_padrao() })),
    ])
}

fn lista(v: &Valor, k: &str) -> Vec<Valor> {
    match v.get(k) {
        Some(Valor::Lista(l)) => l.clone(),
        _ => vec![],
    }
}

fn s<'a>(v: &'a Valor, k: &str) -> &'a str {
    v.get(k).and_then(Valor::texto).unwrap_or("")
}

pub fn texto(d: &Valor) -> String {
    let vazio = Valor::obj();
    let si = d.get("sistema").unwrap_or(&vazio);
    let placa = si.get("placa").unwrap_or(&vazio);
    let inst: Vec<String> = match si.get("cpu_instrucoes") {
        Some(Valor::Obj(p)) => p.iter().map(|(k, v)| format!("{}={}", k, if *v == Valor::Bool(true) { "sim" } else { "não" }))
            .collect(),
        _ => vec![],
    };
    let mut l = vec![
        format!("IA-Linux MiniVideo — diagnóstico de {}", s(d, "gerado_em")),
        String::new(),
        format!("Kernel {} · boot {} · placa {} {} · BIOS {} ({})", s(si, "kernel"), s(si, "boot"), s(placa, "board_vendor"),
                s(placa, "board_name"), s(placa, "bios_version"), s(placa, "bios_date")),
        format!("CPU: {}", inst.join(" ")),
        format!("Linha do kernel: {}", s(si, "cmdline")),
        String::new(),
        "RESUMO DOS TESTES".into(),
    ];
    let testes = lista(d, "testes");
    for x in &testes {
        l.push(format!("  [{:<7}] {} ({} s)", s(x, "resultado"), s(x, "teste"),
                       py_float(x.get("segundos").and_then(Valor::num).unwrap_or(0.0))));
    }
    l.push(String::new());
    l.push("PLACAS DE VÍDEO".into());
    for p in lista(d, "placas_de_video") {
        l.push(format!("  {}: {}:{} driver={} vram={} vbios={}", s(&p, "card"), s(&p, "vendor"), s(&p, "device"),
                       py(p.get("driver")), py(p.get("vram_total")), py(p.get("vbios"))));
    }
    l.push(String::new());
    l.push("SENSORES (somente leitura)".into());
    let sens = lista(d, "sensores");
    if sens.is_empty() {
        l.push("  nenhum: ".into());
    }
    for x in &sens {
        let m: Vec<String> = match x.get("metricas") {
            Some(Valor::Obj(p)) => p.iter().map(|(k, v)| format!("{}={}", k, match v {
                Valor::Num(n) => py_float(*n),
                outro => py(Some(outro)),
            })).collect(),
            _ => vec![],
        };
        l.push(format!("  {}: {}", py(x.get("id")), m.join(", ")));
    }
    if let Some(Valor::Obj(cs)) = d.get("coletas") {
        for (nome, c) in cs {
            l.push(String::new());
            l.push(format!("== {}: {} (código {})", nome, s(c, "cmd"), py(c.get("codigo"))));
            l.push(s(c, "saida").trim_end().to_string());
        }
    }
    for x in &testes {
        if s(x, "resultado") != OK {
            l.push(String::new());
            l.push(format!("== teste {}: {}", s(x, "teste"), s(x, "cmd")));
            l.push(s(x, "saida").trim_end().to_string());
        }
    }
    l.push(String::new());
    l.push("== auditoria".into());
    l.push(audit::render_text(d.get("auditoria").unwrap_or(&vazio)));
    l.join("\n") + "\n"
}

const USO: &str = "uso: minivideo-diagnostico [-h] [--relatorio] [--completo] [--sem-testes] [--workspace WORKSPACE]";

pub fn main(args: Vec<String>) -> i32 {
    let (mut relatorio, mut completo, mut sem_testes, mut ws) = (false, false, false, None::<String>);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--relatorio" => relatorio = true,
            "--completo" => completo = true,
            "--sem-testes" => sem_testes = true,
            "--workspace" => {
                i += 1;
                ws = args.get(i).cloned();
                if ws.is_none() {
                    eprintln!("{}\nminivideo-diagnostico: erro: --workspace precisa de uma pasta", USO);
                    return 2;
                }
            }
            "-h" | "--help" => {
                println!("{}\n\nminivideo-diagnostico: relatório do hardware real num arquivo.\n\nopções:\n  \
                          --relatorio   grava Logs/diagnostico-<data>.txt e .json\n  \
                          --completo    inclui llama-bench (se houver .gguf); mais lento\n  \
                          --sem-testes  só coleta, sem testes funcionais\n  \
                          --workspace WORKSPACE", USO);
                return 0;
            }
            a => {
                if let Some(v) = a.strip_prefix("--workspace=") {
                    ws = Some(v.into());
                } else {
                    eprintln!("{}\nminivideo-diagnostico: erro: argumento desconhecido: {}", USO, a);
                    return 2;
                }
            }
        }
        i += 1;
    }
    let raiz = match comum::preparar_area(ws.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("minivideo-diagnostico: pasta de trabalho: {}", e);
            return 1;
        }
    };
    let d = montar(completo, !sem_testes, &raiz);
    let txt = texto(&d);
    if !relatorio {
        println!("{}", txt);
        return 0;
    }
    let base = format!("{}/Logs/diagnostico-{}", raiz, comum::carimbo_local(&comum::hora_local(), false));
    if let Err(e) = fs::write(format!("{}.txt", base), &txt).and_then(|_| fs::write(format!("{}.json", base), d.escrever_bonito())) {
        eprintln!("minivideo-diagnostico: {}: {}", base, e);
        return 1;
    }
    let falhas: Vec<String> = lista(&d, "testes").iter().filter(|x| s(x, "resultado") == FALHOU)
        .map(|x| s(x, "teste").to_string()).collect();
    println!("Relatório: {}.txt (e .json)", base);
    println!("Testes com falha: {}", if falhas.is_empty() { "nenhum".into() } else { falhas.join(", ") });
    println!("Para enviar: copie os dois arquivos para um pendrive (tecla S abre um shell).");
    0
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn rodar_nunca_levanta_excecao() {
        assert_eq!(rodar(&["comando-que-nao-existe-xyz"], 30.0).get("codigo"), Some(&Valor::Nulo));
        let r = rodar(&["sh", "-c", "echo oi; exit 3"], 30.0);
        assert_eq!(r.get("codigo"), Some(&Valor::Num(3.0)));
        assert!(s(&r, "saida").contains("oi"));
        assert_eq!(rodar(&["sleep", "5"], 0.5).get("codigo"), Some(&Valor::Num(-999.0)));
    }

    #[test]
    fn relatorio_grava_txt_e_json() {
        let d = std::env::temp_dir().join(format!("mv-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let ws = d.to_string_lossy().into_owned();
        assert_eq!(main(vec!["--relatorio".into(), "--sem-testes".into(), "--workspace".into(), ws.clone()]), 0);
        let logs = format!("{}/Logs", ws);
        let txt: Vec<String> = fs::read_dir(&logs).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".txt")).collect();
        assert_eq!(txt.len(), 1);
        assert!(txt[0].starts_with("diagnostico-"));
        let conteudo = fs::read_to_string(format!("{}/{}", logs, txt[0])).unwrap();
        assert!(conteudo.contains("boot ") && conteudo.contains("RESUMO DOS TESTES") && conteudo.contains("== auditoria"));
        let j = json::ler(&fs::read_to_string(format!("{}/{}.json", logs, &txt[0][..txt[0].len() - 4])).unwrap()).unwrap();
        assert_eq!(s(&j, "formato"), "minivideo-diagnostico/1");
        assert!(j.get("sistema").and_then(|x| x.get("cpu_instrucoes")).and_then(|x| x.get("avx2")).is_some());
    }
}
