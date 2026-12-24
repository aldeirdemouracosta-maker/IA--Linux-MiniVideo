//! `minivideo-audit` — diagnóstico reproduzível e somente leitura.
//!
//! Não usa root, não acessa a rede, não baixa modelos e não altera o sistema.
//! Só lê /proc e /sys, procura executáveis no PATH, consulta versões com
//! tempo limite e lista (sem abrir) arquivos de pesos em pastas informadas.

use crate::comum::{self, arred, inicio, py_float, quem, Juntar};
use crate::json::Valor;
use std::fs;

/// nome lógico, executáveis candidatos, argumentos de versão (vazio: não consulta)
pub const FERRAMENTAS: [(&str, &[&str], &[&str]); 11] = [
    ("ffmpeg", &["ffmpeg"], &["-version"]),
    ("ffprobe", &["ffprobe"], &["-version"]),
    ("pyscenedetect", &["scenedetect"], &["version"]),
    ("auto-editor", &["auto-editor"], &["--version"]),
    ("whisper.cpp", &["whisper-cli", "whisper-cpp", "whisper"], &[]),
    ("rife-ncnn-vulkan", &["rife-ncnn-vulkan"], &[]),
    ("realesrgan-ncnn-vulkan", &["realesrgan-ncnn-vulkan"], &[]),
    ("vulkaninfo", &["vulkaninfo"], &[]),
    ("nvidia-smi", &["nvidia-smi"], &[]),
    ("llama-server (orquestrador)", &["llama-server"], &[]),
    ("mini-ia-videos", &["mini-ia-videos"], &["--help"]),
];

pub const MODULOS_PY: [&str; 11] = ["scenedetect", "auto_editor", "numpy", "cv2", "PIL", "torch", "diffusers",
                                    "transformers", "lpips", "open_clip", "skimage"];

const GERATIVOS: [&str; 4] = ["wan-vace-1.3b", "ltx-video-2b-distilled", "dfvedit-wan-1.3b", "editctrl-1.3b"];
const INSTRUCOES: [&str; 6] = ["sse4_2", "avx", "f16c", "fma", "avx2", "avx512f"];

fn t(s: &str) -> Valor {
    Valor::Texto(s.to_string())
}

fn opt_t(s: Option<String>) -> Valor {
    s.map(Valor::Texto).unwrap_or(Valor::Nulo)
}

fn obj(pares: Vec<(&str, Valor)>) -> Valor {
    Valor::Obj(pares.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn caminho(raiz: &str, rel: &str) -> String {
    format!("{}/{}", raiz.trim_end_matches('/'), rel)
}

/// Valor depois de "chave<espaços>:" no começo de uma linha (como `^chave\s*:\s*(.+)$`).
fn campo<'a>(linha: &'a str, chave: &str) -> Option<&'a str> {
    let resto = linha.strip_prefix(chave)?;
    let resto = resto.trim_start_matches([' ', '\t']).strip_prefix(':')?;
    let v = resto.trim();
    (!v.is_empty()).then_some(v)
}

pub fn flags_da_cpu(cpuinfo: &str) -> Vec<String> {
    cpuinfo.lines().find_map(|l| campo(l, "flags")).map(|f| f.split_whitespace().map(String::from).collect())
        .unwrap_or_default()
}

pub fn instrucoes(flags: &[String]) -> Valor {
    obj(INSTRUCOES.iter().map(|f| (*f, Valor::Bool(flags.iter().any(|x| x == f)))).collect())
}

pub fn cpu_info(raiz: &str) -> Valor {
    let texto = comum::ler(&caminho(raiz, "proc/cpuinfo")).unwrap_or_default();
    let modelo = texto.lines().find_map(|l| campo(l, "model name")).map(String::from);
    let threads = texto.lines().filter(|l| {
        l.strip_prefix("processor").map_or(false, |r| r.trim_start_matches([' ', '\t']).starts_with(':'))
    }).count();
    obj(vec![
        ("modelo", opt_t(modelo)),
        ("threads_logicos", if threads > 0 { Valor::Num(threads as f64) } else { Valor::Nulo }),
        ("instrucoes", instrucoes(&flags_da_cpu(&texto))),
    ])
}

pub fn memory_info(raiz: &str) -> Valor {
    let texto = comum::ler(&caminho(raiz, "proc/meminfo")).unwrap_or_default();
    let kib = |chave: &str| -> Option<f64> {
        texto.lines().find_map(|l| l.strip_prefix(chave)?.strip_prefix(':')?.split_whitespace().next()?.parse().ok())
    };
    let gib = |v: Option<f64>| v.filter(|x| *x > 0.0).map(|x| Valor::Num(arred(x / 1048576.0, 1))).unwrap_or(Valor::Nulo);
    obj(vec![("total_gib", gib(kib("MemTotal"))), ("disponivel_gib", gib(kib("MemAvailable")))])
}

pub fn disk_info(caminhos: &[String]) -> Valor {
    Valor::Lista(caminhos.iter().filter_map(|p| {
        let (livre, total) = comum::uso_do_disco(p)?;
        let g = |b: u64| Valor::Num(arred(b as f64 / 1073741824.0, 1));
        Some(obj(vec![("caminho", t(p)), ("livre_gib", g(livre)), ("total_gib", g(total))]))
    }).collect())
}

pub fn nome_pci(vendor: &str, device: &str) -> Option<&'static str> {
    match (vendor, device) {
        ("0x1002", "0x67df") => Some("AMD Polaris 10/20 (RX 470/480/570/580)"),
        ("0x1002", "0x6fdf") => Some("AMD Polaris 20 XL (RX 580 2048SP)"),
        _ => None,
    }
}

/// Entradas cardN de /sys/class/drm, em ordem de nome (os conectores card0-DP-1 ficam de fora).
pub fn cartoes(raiz: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(caminho(raiz, "sys/class/drm")).map(|it| {
        it.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.len() > 4 && n.starts_with("card") && n[4..].bytes().all(|b| b.is_ascii_digit()))
            .collect()
    }).unwrap_or_default();
    v.sort();
    v
}

pub fn gpu_info(raiz: &str) -> Valor {
    Valor::Lista(cartoes(raiz).iter().map(|e| {
        let dev = caminho(raiz, &format!("sys/class/drm/{}/device", e));
        let vendor = comum::ler_limpo(&format!("{}/vendor", dev));
        let device = comum::ler_limpo(&format!("{}/device", dev));
        let vram = comum::ler_limpo(&format!("{}/mem_info_vram_total", dev));
        let vram_mib = if !vram.is_empty() && vram.bytes().all(|b| b.is_ascii_digit()) {
            vram.parse::<f64>().map(|v| Valor::Num((v / 1048576.0).round())).unwrap_or(Valor::Nulo)
        } else {
            Valor::Nulo
        };
        obj(vec![
            ("card", t(e)),
            ("vendor", t(&vendor)),
            ("device", t(&device)),
            ("driver", opt_t(comum::nome_do_destino(&format!("{}/driver", dev)))),
            ("nome", opt_t(nome_pci(&vendor, &device).map(String::from))),
            ("vram_mib", vram_mib),
        ])
    }).collect())
}

/// Valores de "chave = valor" em qualquer ponto do texto, na ordem.
fn valores(texto: &str, chave: &str) -> Vec<String> {
    texto.lines().filter_map(|l| {
        let i = l.find(chave)?;
        let resto = l[i + chave.len()..].trim_start_matches([' ', '\t']).strip_prefix('=')?;
        let v = resto.trim();
        (!v.is_empty()).then(|| v.to_string())
    }).collect()
}

pub fn ler_vulkaninfo(saida: &str) -> Valor {
    let nomes = valores(saida, "deviceName");
    let drivers = valores(saida, "driverName");
    let devs: Vec<Valor> = nomes.iter().enumerate().map(|(i, n)| {
        obj(vec![("nome", t(n)), ("driver", opt_t(drivers.get(i).cloned()))])
    }).collect();
    let real = nomes.iter().any(|n| !n.to_lowercase().contains("llvmpipe"));
    let estado = if real { "presente" } else if !devs.is_empty() { "somente_software" } else { "sem_dispositivo" };
    obj(vec![("estado", t(estado)), ("dispositivos", Valor::Lista(devs))])
}

pub fn vulkan_info() -> Valor {
    if quem("vulkaninfo").is_none() {
        return obj(vec![("estado", t("indisponivel")), ("motivo", t("vulkaninfo ausente (pacote vulkan-tools)")),
                        ("dispositivos", Valor::Lista(vec![]))]);
    }
    let r = comum::rodar(&["vulkaninfo", "--summary"], 15.0, None, Juntar::Separados);
    if r.codigo == Some(-999) || r.codigo == Some(-998) {
        return obj(vec![("estado", t("erro")), ("motivo", t("vulkaninfo não respondeu")),
                        ("dispositivos", Valor::Lista(vec![]))]);
    }
    ler_vulkaninfo(&r.texto)
}

pub fn ler_nvidia_smi(saida: &str) -> Vec<Valor> {
    saida.trim().lines().filter_map(|l| {
        let p: Vec<&str> = l.split(',').map(str::trim).collect();
        if p.len() == 4 && !p[2].is_empty() && p[2].bytes().all(|b| b.is_ascii_digit()) {
            Some(obj(vec![("indice", t(p[0])), ("nome", t(p[1])), ("vram_mib", Valor::Num(p[2].parse().unwrap_or(0.0))),
                          ("driver", t(p[3]))]))
        } else {
            None
        }
    }).collect()
}

pub fn cuda_info() -> Valor {
    if quem("nvidia-smi").is_none() {
        return obj(vec![("estado", t("indisponivel")), ("motivo", t("nvidia-smi ausente (sem driver NVIDIA)")),
                        ("gpus", Valor::Lista(vec![]))]);
    }
    let r = comum::rodar(&["nvidia-smi", "--query-gpu=index,name,memory.total,driver_version",
                           "--format=csv,noheader,nounits"], 8.0, None, Juntar::Separados);
    let gpus = ler_nvidia_smi(&r.texto);
    obj(vec![("estado", t(if gpus.is_empty() { "erro" } else { "presente" })), ("gpus", Valor::Lista(gpus))])
}

pub fn tools_info() -> Valor {
    Valor::Obj(FERRAMENTAS.iter().map(|(nome, candidatos, args)| {
        let achado = candidatos.iter().find_map(|c| quem(c));
        let mut e = obj(vec![("estado", t(if achado.is_some() { "presente" } else { "ausente" })),
                             ("caminho", opt_t(achado.clone()))]);
        if let (Some(p), false) = (&achado, args.is_empty()) {
            let mut cmd = vec![p.as_str()];
            cmd.extend_from_slice(args);
            let r = comum::rodar(&cmd, 8.0, None, Juntar::Separados);
            let ok = !matches!(r.codigo, None | Some(-999) | Some(-998));
            let v = if ok && !r.texto.trim().is_empty() {
                r.texto.trim().lines().next().map(|l| Valor::Texto(inicio(l, 160))).unwrap_or(Valor::Nulo)
            } else {
                Valor::Nulo
            };
            e.set("versao", v);
            if *nome == "mini-ia-videos" && ok && !r.texto.is_empty() {
                e.set("subcomandos_help", Valor::Texto(inicio(&r.texto, 4000)));
            }
        }
        (nome.to_string(), e)
    }).collect())
}

/// Versão do Python e módulos instalados, numa só chamada (sem Python: nulo e tudo "não").
pub fn python() -> (Valor, Valor) {
    let todos_nao = || obj(MODULOS_PY.iter().map(|m| (*m, Valor::Bool(false))).collect());
    let py = std::env::var("MINIVIDEO_PYTHON").unwrap_or_else(|_| "python3".into());
    if quem(&py).is_none() {
        return (Valor::Nulo, todos_nao());
    }
    let script = format!(
        "import importlib.util as u, json, sys\nm = {:?}\ndef ok(x):\n    try:\n        return u.find_spec(x) is not None\n    except (ImportError, ValueError):\n        return False\nprint(json.dumps({{'v': sys.version.split()[0], 'm': {{x: ok(x) for x in m}}}}))",
        MODULOS_PY.to_vec());
    let r = comum::rodar(&[&py, "-c", &script], 20.0, None, Juntar::Separados);
    let lido = r.texto.lines().rev().find_map(|l| crate::json::ler(l).ok());
    match lido {
        Some(v) => {
            let mods = obj(MODULOS_PY.iter().map(|m| {
                (*m, Valor::Bool(v.get("m").and_then(|x| x.get(m)) == Some(&Valor::Bool(true))))
            }).collect());
            (v.get("v").cloned().unwrap_or(Valor::Nulo), mods)
        }
        None => (Valor::Nulo, todos_nao()),
    }
}

pub fn tipo_de_peso(nome: &str) -> Option<&'static str> {
    if nome.starts_with("ggml-") && nome.ends_with(".bin") {
        Some("whisper.cpp (ggml)")
    } else if nome.ends_with(".param") {
        Some("ncnn (RIFE/Real-ESRGAN)")
    } else if nome.ends_with(".safetensors") {
        Some("safetensors (Wan/LTX/DFVEdit/EditCtrl)")
    } else if nome.ends_with(".gguf") {
        Some("gguf (Qwen orquestrador)")
    } else {
        None
    }
}

fn expandir(p: &str) -> String {
    match (p.strip_prefix('~'), std::env::var("HOME")) {
        (Some(r), Ok(casa)) if r.is_empty() || r.starts_with('/') => format!("{}{}", casa.trim_end_matches('/'), r),
        _ => p.to_string(),
    }
}

/// Lista arquivos de pesos sem abri-los (até `max_prof` níveis e `limite` achados).
pub fn find_weights(pastas: &[String], max_prof: usize, limite: usize) -> Valor {
    let mut achados = Vec::new();
    for base in pastas {
        let base = expandir(base);
        if !std::path::Path::new(&base).is_dir() {
            achados.push(obj(vec![("pasta", t(&base)), ("erro", t("pasta não existe"))]));
            continue;
        }
        let mut pilha = vec![(base.trim_end_matches('/').to_string(), 0usize)];
        while let Some((atual, prof)) = pilha.pop() {
            let mut entradas: Vec<(String, bool)> = match fs::read_dir(&atual) {
                Ok(it) => it.filter_map(|e| e.ok()).map(|e| {
                    let dir = e.file_type().map_or(false, |t| t.is_dir());
                    (e.file_name().to_string_lossy().into_owned(), dir)
                }).collect(),
                Err(_) => continue,
            };
            entradas.sort();
            let mut subpastas = Vec::new();
            for (nome, dir) in entradas {
                if dir {
                    if prof < max_prof {
                        subpastas.push((format!("{}/{}", atual, nome), prof + 1));
                    }
                    continue;
                }
                if let Some(tipo) = tipo_de_peso(&nome) {
                    let completo = format!("{}/{}", atual, nome);
                    let tam = fs::metadata(&completo).ok().map(|m| m.len()).filter(|t| *t > 0);
                    achados.push(obj(vec![
                        ("tipo", t(tipo)),
                        ("arquivo", t(&completo)),
                        ("tamanho_mib", tam.map(|b| Valor::Num(arred(b as f64 / 1048576.0, 1))).unwrap_or(Valor::Nulo)),
                    ]));
                    if achados.len() >= limite {
                        return Valor::Lista(achados);
                    }
                }
            }
            // ordem de os.walk (de cima para baixo): empilha ao contrário
            pilha.extend(subpastas.into_iter().rev());
        }
    }
    Valor::Lista(achados)
}

pub fn orchestrator_env() -> Valor {
    obj(["MINI_IA_VIDEOS_ORCHESTRATOR_URL", "MINI_IA_VIDEOS_ORCHESTRATOR_MODEL", "MINI_IA_VIDEOS_ORCHESTRATOR_TIMEOUT"]
        .iter().map(|k| (*k, opt_t(std::env::var(k).ok()))).collect())
}

fn sim(v: Option<&Valor>) -> bool {
    matches!(v, Some(Valor::Bool(true)))
}

fn texto_de<'a>(v: &'a Valor, chave: &str) -> &'a str {
    v.get(chave).and_then(Valor::texto).unwrap_or("")
}

fn lista<'a>(v: &'a Valor, chave: &str) -> &'a [Valor] {
    match v.get(chave) {
        Some(Valor::Lista(l)) => l,
        _ => &[],
    }
}

pub fn choose_profile(r: &Valor) -> Valor {
    let cpu = r.get("cpu").and_then(|c| c.get("instrucoes")).cloned().unwrap_or_else(Valor::obj);
    let cuda = r.get("cuda").cloned().unwrap_or_else(Valor::obj);
    let cuda_gpus = lista(&cuda, "gpus");
    let vk = r.get("vulkan").cloned().unwrap_or_else(Valor::obj);
    let amd = lista(r, "gpus").iter().any(|x| texto_de(x, "vendor") == "0x1002");
    let ferramentas = r.get("ferramentas").cloned().unwrap_or_else(Valor::obj);
    let presente = |n: &str| ferramentas.get(n).map_or(false, |f| texto_de(f, "estado") == "presente");
    let max_vram = cuda_gpus.iter().filter_map(|g| g.get("vram_mib").and_then(Valor::num)).fold(0.0, f64::max);

    let (mut perfis, mut indisp, mut avisos): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    if max_vram >= 15500.0 {
        perfis.push("cuda16".into());
    } else if max_vram >= 11500.0 {
        perfis.push("cuda12 (faixa mínima, sujeita a testes)".into());
    } else if !cuda_gpus.is_empty() {
        avisos.push(format!("GPU CUDA com {} MiB: abaixo de 12 GB, geração pesada não recomendada", max_vram as i64));
    }
    let vk_ok = texto_de(&vk, "estado") == "presente";
    if vk_ok {
        perfis.push("vulkan".into());
    } else if amd {
        avisos.push("GPU AMD detectada, mas Vulkan não confirmado (instale vulkan-tools e rode vulkaninfo)".into());
    }
    perfis.push("cpu".into());
    if !perfis.iter().any(|p| p.starts_with("cuda")) {
        indisp.extend(GERATIVOS.iter().map(|e| format!("{}: requer CUDA (NVIDIA ≥12 GB VRAM)", e)));
    }
    if !vk_ok {
        indisp.push("interpolação RIFE NCNN: requer Vulkan".into());
        indisp.push("upscale Real-ESRGAN NCNN: requer Vulkan".into());
    }
    for (f, uso) in [("ffmpeg", "toda edição/exportação"), ("whisper.cpp", "transcrição/legendas"),
                     ("pyscenedetect", "detecção de cenas"), ("auto-editor", "remoção de silêncios"),
                     ("rife-ncnn-vulkan", "interpolação/slow motion"), ("realesrgan-ncnn-vulkan", "upscale")] {
        if !presente(f) {
            indisp.push(format!("{}: '{}' ausente", uso, f));
        }
    }
    if sim(cpu.get("avx")) && !sim(cpu.get("avx2")) {
        avisos.push("CPU sem AVX2: binários pré-compilados com AVX2 (whisper.cpp, llama.cpp, wheels) podem falhar com \
                     SIGILL; compile com -DGGML_AVX2=OFF ou -march=native".into());
    }
    if !presente("mini-ia-videos") {
        avisos.push("comando 'mini-ia-videos' não encontrado no PATH".into());
    }
    obj(vec![("perfis", Valor::textos(perfis)), ("indisponivel", Valor::textos(indisp)), ("avisos", Valor::textos(avisos))])
}

pub struct Opcoes {
    pub raiz: String,
    pub pastas_de_modelos: Vec<String>,
    pub discos: Vec<String>,
}

pub fn collect(o: &Opcoes) -> Valor {
    let (versao_py, modulos) = python();
    let mut r = obj(vec![
        ("gerado_em", t(&comum::agora_utc_iso())),
        ("sistema", obj(vec![("kernel", t(&comum::kernel())), ("python", versao_py),
                             ("maquina", t(std::env::consts::ARCH))])),
        ("cpu", cpu_info(&o.raiz)),
        ("memoria", memory_info(&o.raiz)),
        ("disco", disk_info(&o.discos)),
        ("gpus", gpu_info(&o.raiz)),
        ("vulkan", vulkan_info()),
        ("cuda", cuda_info()),
        ("ferramentas", tools_info()),
        ("modulos_python", modulos),
        ("pesos", find_weights(&o.pastas_de_modelos, 4, 200)),
        ("orquestrador_env", orchestrator_env()),
    ]);
    let perfil = choose_profile(&r);
    r.set("perfil", perfil);
    r
}

/// Como o Python imprime um valor numa f-string: None, 8192, 15.6, texto.
pub fn py(v: Option<&Valor>) -> String {
    match v {
        None | Some(Valor::Nulo) => "None".into(),
        Some(Valor::Bool(b)) => if *b { "True".into() } else { "False".into() },
        Some(Valor::Num(n)) => if *n == n.trunc() && n.abs() < 1e15 { format!("{}", *n as i64) } else { format!("{}", n) },
        Some(Valor::Texto(s)) => s.clone(),
        Some(outro) => outro.escrever(),
    }
}

/// Número que no Python é float (round(x, 1)): 16.0, 15.6; None continua None.
fn pyf(v: Option<&Valor>) -> String {
    match v.and_then(Valor::num) {
        Some(n) => py_float(n),
        None => "None".into(),
    }
}

/// `x or alternativa` do Python.
fn ou<'a>(v: Option<&'a Valor>) -> Option<&'a Valor> {
    match v {
        None | Some(Valor::Nulo) | Some(Valor::Bool(false)) => None,
        Some(Valor::Texto(s)) if s.is_empty() => None,
        Some(Valor::Num(n)) if *n == 0.0 => None,
        outro => outro,
    }
}

pub fn render_text(r: &Valor) -> String {
    let mut l: Vec<String> = Vec::new();
    let vazio = Valor::obj();
    let c = r.get("cpu").unwrap_or(&vazio);
    let flags: Vec<String> = match c.get("instrucoes") {
        Some(Valor::Obj(p)) => p.iter().map(|(k, v)| format!("{}={}", k, if sim(Some(v)) { "sim" } else { "não" })).collect(),
        _ => vec![],
    };
    l.push(format!("CPU: {} — {} threads — {}", py(c.get("modelo")), py(c.get("threads_logicos")), flags.join(" ")));
    let m = r.get("memoria").unwrap_or(&vazio);
    l.push(format!("RAM: {} GiB (disponível {} GiB)", pyf(m.get("total_gib")), pyf(m.get("disponivel_gib"))));
    for d in lista(r, "disco") {
        l.push(format!("Disco {}: {} GiB livres de {} GiB", texto_de(d, "caminho"), pyf(d.get("livre_gib")),
                       pyf(d.get("total_gib"))));
    }
    if lista(r, "gpus").is_empty() {
        l.push("GPU (sysfs): nenhuma encontrada em /sys/class/drm".into());
    }
    for g in lista(r, "gpus") {
        let vram = ou(g.get("vram_mib")).map(|v| py(Some(v))).unwrap_or_else(|| "n/d".into());
        l.push(format!("GPU {}: {} vendor={} device={} driver={} VRAM={} MiB", texto_de(g, "card"),
                       ou(g.get("nome")).map(|v| py(Some(v))).unwrap_or_default(), texto_de(g, "vendor"),
                       texto_de(g, "device"), py(g.get("driver")), vram));
    }
    let vk = r.get("vulkan").unwrap_or(&vazio);
    let nomes: Vec<&str> = lista(vk, "dispositivos").iter().map(|d| texto_de(d, "nome")).collect();
    l.push(format!("Vulkan: {} {} {}", texto_de(vk, "estado"), texto_de(vk, "motivo"), nomes.join(", ")));
    let cu = r.get("cuda").unwrap_or(&vazio);
    let gs: Vec<String> = lista(cu, "gpus").iter().map(|g| format!("{} {} MiB", texto_de(g, "nome"),
                                                                     py(g.get("vram_mib")))).collect();
    l.push(format!("CUDA: {} {} {}", texto_de(cu, "estado"), texto_de(cu, "motivo"), gs.join(", ")));
    l.push("Ferramentas:".into());
    if let Some(Valor::Obj(fs)) = r.get("ferramentas") {
        for (nome, f) in fs {
            let extra = ou(f.get("versao")).or(ou(f.get("caminho"))).map(|v| py(Some(v))).unwrap_or_default();
            l.push(format!("  {:<28} {:<8} {}", nome, texto_de(f, "estado"), extra));
        }
    }
    let mods: Vec<String> = match r.get("modulos_python") {
        Some(Valor::Obj(p)) => p.iter().map(|(k, v)| format!("{}={}", k, if sim(Some(v)) { "sim" } else { "não" })).collect(),
        _ => vec![],
    };
    l.push(format!("Módulos Python: {}", mods.join(", ")));
    let pesos = lista(r, "pesos");
    l.push(format!("Pesos encontrados: {}", pesos.iter().filter(|p| p.get("arquivo").is_some()).count()));
    for p in pesos {
        let alvo = p.get("arquivo").or(p.get("pasta"));
        let tam = match (p.get("tamanho_mib"), p.get("erro")) {
            (Some(v), _) => pyf(Some(v)),
            (None, Some(e)) => py(Some(e)),
            (None, None) => String::new(),
        };
        l.push(format!("  {} {} {}", texto_de(p, "tipo"), py(alvo), tam));
    }
    let orq = r.get("orquestrador_env").unwrap_or(&vazio);
    let configurado = matches!(orq, Valor::Obj(p) if p.iter().any(|(_, v)| ou(Some(v)).is_some()));
    if configurado {
        let partes: Vec<String> = match orq {
            Valor::Obj(p) => p.iter().map(|(k, v)| format!("'{}': {}", k, match v {
                Valor::Texto(s) => format!("'{}'", s),
                _ => "None".into(),
            })).collect(),
            _ => vec![],
        };
        l.push(format!("Orquestrador: configurado {{{}}}", partes.join(", ")));
    } else {
        l.push("Orquestrador: não configurado (modo rules)".into());
    }
    let perfil = r.get("perfil").unwrap_or(&vazio);
    let perfis: Vec<&str> = lista(perfil, "perfis").iter().filter_map(Valor::texto).collect();
    l.push(format!("Perfis possíveis: {}", perfis.join(", ")));
    for a in lista(perfil, "avisos") {
        l.push(format!("  AVISO: {}", py(Some(a))));
    }
    l.push("Indisponível nesta máquina:".into());
    for i in lista(perfil, "indisponivel") {
        l.push(format!("  - {}", py(Some(i))));
    }
    l.join("\n")
}

/// Pastas listadas por padrão: a atual e a casa do usuário.
pub fn discos_padrao() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(d) = std::env::current_dir() {
        v.push(d.to_string_lossy().into_owned());
    }
    v.push(expandir("~"));
    v
}

pub fn main(args: Vec<String>) -> i32 {
    let mut json = false;
    let mut pastas = Vec::new();
    let mut saida: Option<String> = None;
    let mut raiz = "/".to_string();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let valor = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match a {
            "--json" => json = true,
            "--models-dir" => match valor(&mut i) {
                Some(v) => pastas.push(v),
                None => return erro_de_uso("--models-dir precisa de uma pasta"),
            },
            "-o" | "--output" => match valor(&mut i) {
                Some(v) => saida = Some(v),
                None => return erro_de_uso("-o precisa de um arquivo"),
            },
            "--root" => match valor(&mut i) {
                Some(v) => raiz = v,
                None => return erro_de_uso("--root precisa de uma pasta"),
            },
            "-h" | "--help" => {
                println!("uso: minivideo-audit [-h] [--json] [--models-dir MODELS_DIR] [-o OUTPUT]\n\n\
                          Auditoria somente leitura da máquina para o IA-Linux MiniVideo.\n\n\
                          opções:\n  --json                saída JSON\n  \
                          --models-dir MODELS_DIR  pasta de pesos a listar (repetível)\n  \
                          -o, --output OUTPUT   grava o relatório JSON neste arquivo");
                return 0;
            }
            _ => {
                if let Some(v) = a.strip_prefix("--models-dir=") {
                    pastas.push(v.into());
                } else if let Some(v) = a.strip_prefix("--output=") {
                    saida = Some(v.into());
                } else {
                    return erro_de_uso(&format!("argumento desconhecido: {}", a));
                }
            }
        }
        i += 1;
    }
    if let Ok(m) = std::env::var("MINI_IA_VIDEOS_MODELS") {
        if !m.is_empty() {
            pastas.push(m);
        }
    }
    let r = collect(&Opcoes { raiz, pastas_de_modelos: pastas, discos: discos_padrao() });
    if let Some(f) = saida {
        if let Err(e) = fs::write(&f, r.escrever_bonito()) {
            eprintln!("minivideo-audit: {}: {}", f, e);
            return 1;
        }
    }
    println!("{}", if json { r.escrever_bonito() } else { render_text(&r) });
    0
}

fn erro_de_uso(msg: &str) -> i32 {
    eprintln!("uso: minivideo-audit [-h] [--json] [--models-dir MODELS_DIR] [-o OUTPUT]\nminivideo-audit: erro: {}", msg);
    2
}

#[cfg(test)]
mod testes {
    use super::*;

    const CPU: &str = "flags\t\t: fpu sse sse2 ssse3 sse4_1 sse4_2 popcnt aes avx f16c rdrand\n";

    fn raiz_falsa(nome: &str) -> String {
        let r = std::env::temp_dir().join(format!("mv-audit-{}-{}", nome, std::process::id()));
        let _ = fs::remove_dir_all(&r);
        fs::create_dir_all(r.join("proc")).unwrap();
        let cpu: String = (0..12).map(|i| format!(
            "processor\t: {}\nmodel name\t: Intel(R) Xeon(R) CPU E5-2630L v2 @ 2.40GHz\n{}\n", i, CPU)).collect();
        fs::write(r.join("proc/cpuinfo"), cpu).unwrap();
        fs::write(r.join("proc/meminfo"), "MemTotal:       16384000 kB\nMemAvailable:   12000000 kB\n").unwrap();
        let pci = r.join("sys/devices/pci0000:00/0000:03:00.0");
        fs::create_dir_all(&pci).unwrap();
        fs::write(pci.join("vendor"), "0x1002\n").unwrap();
        fs::write(pci.join("device"), "0x6fdf\n").unwrap();
        fs::write(pci.join("mem_info_vram_total"), (8192u64 * 1048576).to_string()).unwrap();
        let drv = r.join("sys/bus/pci/drivers/amdgpu");
        fs::create_dir_all(&drv).unwrap();
        std::os::unix::fs::symlink(&drv, pci.join("driver")).unwrap();
        let drm = r.join("sys/class/drm");
        fs::create_dir_all(drm.join("card0")).unwrap();
        fs::create_dir_all(drm.join("card0-DP-1")).unwrap();
        std::os::unix::fs::symlink(&pci, drm.join("card0/device")).unwrap();
        r.to_string_lossy().into_owned()
    }

    #[test]
    fn cpu_sem_avx2_e_memoria() {
        let r = raiz_falsa("cpu");
        let c = cpu_info(&r);
        assert_eq!(c.get("threads_logicos"), Some(&Valor::Num(12.0)));
        assert_eq!(py(c.get("modelo")), "Intel(R) Xeon(R) CPU E5-2630L v2 @ 2.40GHz");
        let i = c.get("instrucoes").unwrap();
        assert!(sim(i.get("avx")) && sim(i.get("f16c")) && !sim(i.get("avx2")));
        let m = memory_info(&r);
        assert_eq!(pyf(m.get("total_gib")), "15.6");
        assert_eq!(pyf(m.get("disponivel_gib")), "11.4");
    }

    #[test]
    fn rx580_2048sp_identificada() {
        let r = raiz_falsa("gpu");
        let g = gpu_info(&r);
        let g0 = &lista(&obj(vec![("g", g)]), "g")[0].clone();
        assert_eq!(py(g0.get("nome")), "AMD Polaris 20 XL (RX 580 2048SP)");
        assert_eq!(g0.get("vram_mib"), Some(&Valor::Num(8192.0)));
        assert_eq!(py(g0.get("driver")), "amdgpu");
        assert_eq!(py(g0.get("card")), "card0");
    }

    fn relatorio_sem_nada() -> Valor {
        let r = raiz_falsa("perfil");
        let mut rel = obj(vec![
            ("cpu", cpu_info(&r)),
            ("memoria", memory_info(&r)),
            ("disco", Valor::Lista(vec![])),
            ("gpus", gpu_info(&r)),
            ("vulkan", obj(vec![("estado", t("indisponivel")), ("motivo", t("vulkaninfo ausente (pacote vulkan-tools)")),
                                ("dispositivos", Valor::Lista(vec![]))])),
            ("cuda", obj(vec![("estado", t("indisponivel")), ("motivo", t("nvidia-smi ausente (sem driver NVIDIA)")),
                              ("gpus", Valor::Lista(vec![]))])),
            ("ferramentas", Valor::Obj(FERRAMENTAS.iter().map(|(n, _, _)| {
                (n.to_string(), obj(vec![("estado", t("ausente")), ("caminho", Valor::Nulo)]))
            }).collect())),
            ("modulos_python", obj(vec![("numpy", Valor::Bool(false))])),
            ("pesos", Valor::Lista(vec![])),
            ("orquestrador_env", obj(vec![("MINI_IA_VIDEOS_ORCHESTRATOR_URL", Valor::Nulo)])),
        ]);
        let p = choose_profile(&rel);
        rel.set("perfil", p);
        rel
    }

    #[test]
    fn perfil_sem_cuda_nem_vulkan_lista_o_que_falta() {
        let rel = relatorio_sem_nada();
        let p = rel.get("perfil").unwrap();
        assert_eq!(p.get("perfis"), Some(&Valor::textos(["cpu"])));
        let ind: Vec<&str> = lista(p, "indisponivel").iter().filter_map(Valor::texto).collect();
        let av: Vec<&str> = lista(p, "avisos").iter().filter_map(Valor::texto).collect();
        assert!(ind.iter().any(|i| i.contains("wan-vace-1.3b")) && ind.iter().any(|i| i.contains("RIFE")));
        assert!(av.iter().any(|a| a.contains("AVX2")) && av.iter().any(|a| a.contains("Vulkan não confirmado")));
        let texto = render_text(&rel);
        assert!(texto.contains("Indisponível nesta máquina"));
        assert!(texto.contains("GPU card0: AMD Polaris 20 XL (RX 580 2048SP) vendor=0x1002 device=0x6fdf driver=amdgpu VRAM=8192 MiB"));
        assert!(texto.contains("RAM: 15.6 GiB (disponível 11.4 GiB)"));
        assert!(texto.contains("Orquestrador: não configurado (modo rules)"));
    }

    #[test]
    fn perfil_cuda16_e_vulkan() {
        let rel = obj(vec![
            ("cpu", obj(vec![("instrucoes", obj(vec![("avx", Valor::Bool(true)), ("avx2", Valor::Bool(true))]))])),
            ("cuda", obj(vec![("gpus", Valor::Lista(vec![obj(vec![("vram_mib", Valor::Num(16380.0))])]))])),
            ("vulkan", obj(vec![("estado", t("presente"))])),
            ("gpus", Valor::Lista(vec![])),
            ("ferramentas", Valor::Obj(FERRAMENTAS.iter().map(|(n, _, _)| (n.to_string(), obj(vec![("estado", t("presente"))])))
                .collect())),
        ]);
        let p = choose_profile(&rel);
        assert_eq!(p.get("perfis"), Some(&Valor::textos(["cuda16", "vulkan", "cpu"])));
        assert_eq!(p.get("indisponivel"), Some(&Valor::Lista(vec![])));
    }

    #[test]
    fn pesos_listados_sem_abrir() {
        let d = std::env::temp_dir().join(format!("mv-pesos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("whisper")).unwrap();
        fs::write(d.join("whisper/ggml-small.bin"), b"xxxxxxxxxx").unwrap();
        fs::create_dir_all(d.join("rife")).unwrap();
        fs::write(d.join("rife/flownet.param"), "p").unwrap();
        fs::write(d.join("leia.txt"), "nada").unwrap();
        let base = d.to_string_lossy().into_owned();
        let achados = find_weights(&[base.clone(), format!("{}/nao-existe", base)], 4, 200);
        let mut tipos: Vec<String> = lista(&obj(vec![("a", achados)]), "a").iter()
            .map(|h| h.get("tipo").and_then(Valor::texto).unwrap_or("erro").to_string()).collect();
        tipos.sort();
        assert_eq!(tipos, ["erro", "ncnn (RIFE/Real-ESRGAN)", "whisper.cpp (ggml)"]);
    }

    #[test]
    fn leitores_de_saida() {
        let vk = ler_vulkaninfo("GPU0:\n\tdeviceName         = AMD Radeon RX 580 (RADV POLARIS10)\n\tdriverName = radv\n\
                                 GPU1:\n\tdeviceName = llvmpipe (LLVM 19)\n\tdriverName = llvmpipe\n");
        assert_eq!(texto_de(&vk, "estado"), "presente");
        assert_eq!(lista(&vk, "dispositivos").len(), 2);
        let so = ler_vulkaninfo("deviceName = llvmpipe (LLVM 19)\n");
        assert_eq!(texto_de(&so, "estado"), "somente_software");
        let g = ler_nvidia_smi("0, NVIDIA GeForce RTX 3060, 12288, 550.54\nlixo\n");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].get("vram_mib"), Some(&Valor::Num(12288.0)));
    }
}
