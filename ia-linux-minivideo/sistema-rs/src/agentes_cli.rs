//! `minivideo-agentes`: dispositivos, agentes, plano, execução, limpeza e os especialistas
//! (Diretor, Editor, Fiscal de hardware e Continuísta).

use crate::agentes::{self, Atribuicao, PASTAS_DE_FERRAMENTAS};
use crate::comum;
use crate::dispositivos::{self, Dispositivo};
use crate::especialistas::{self as esp, Falha, PlanoEsp};
use crate::esquema;
use crate::executor::Executor;
use crate::json::Valor;

const USO: &str = "uso: minivideo-agentes [-h] [--workspace WORKSPACE] \
{dispositivos,agentes,plano,executar,limpar,motores,schemas,especialistas} ...";

fn erro(msg: &str) -> i32 {
    eprintln!("{}\nminivideo-agentes: erro: {}", USO, msg);
    2
}

fn contexto(raiz: &str) -> (Vec<Dispositivo>, Vec<Atribuicao>) {
    let ds = dispositivos::detectar();
    let extras: Vec<String> = PASTAS_DE_FERRAMENTAS.iter().map(|s| s.to_string()).collect();
    let ats = agentes::rotear_todos(&ds, &agentes::pastas_de_modelos(raiz), &extras);
    (ds, ats)
}

/// `{:g}` do Python para os dias.
fn g(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e16 { format!("{}", x as i64) } else { comum::py_float(x) }
}

pub fn main(args: Vec<String>) -> i32 {
    let mut ws: Option<String> = None;
    let mut pos: Vec<String> = Vec::new();
    let (mut json_, mut confirmar, mut sem_guard) = (false, false, false);
    let (mut saida, mut job_id, mut dias) = (None::<String>, None::<String>, 7.0f64);
    let (mut orq, mut entrada, mut exportar) = ("auto".to_string(), None::<String>, None::<String>);
    let (mut parcial, mut estado_ui) = (false, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let valor = |i: &mut usize| -> Option<String> {
            *i += 1;
            args.get(*i).cloned()
        };
        match a.as_str() {
            "-h" | "--help" if pos.is_empty() => {
                println!("{}\n\nAgentes locais de vídeo do IA-Linux MiniVideo.\n\ncomandos:\n  \
                          dispositivos            CPU, GPUs Vulkan (dGPU/APU) e CUDA\n  \
                          agentes [--json]        agentes e disponibilidade real\n  \
                          plano PEDIDO            explica o plano de um pedido (não executa)\n  \
                          executar ENTRADA PEDIDO -o SAIDA [--job-id ID] [--confirmar]\n  \
                          limpar [--dias D] [--confirmar]  apaga intermediários de jobs antigos\n  \
                          motores                 matriz de motores: CUDA, Vulkan ou CPU\n  \
                          schemas [--exportar PASTA]  schemas JSON dos papéis\n  \
                          especialistas planejar PEDIDO [--entrada V] [--json] [--orquestrador auto|qwen|regras]\n  \
                          especialistas editar ENTRADA PEDIDO -o SAIDA [--confirmar] [--permitir-parcial]\n  \
                          especialistas reproduzir JOB.json [-o SAIDA] [--confirmar]", USO);
                return 0;
            }
            "--workspace" => match valor(&mut i) {
                Some(v) => ws = Some(v),
                None => return erro("argument --workspace: expected one argument"),
            },
            "--json" => json_ = true,
            "--confirmar" => confirmar = true,
            "--sem-guard" => sem_guard = true,
            "-o" | "--saida" => match valor(&mut i) {
                Some(v) => saida = Some(v),
                None => return erro("argument -o/--saida: expected one argument"),
            },
            "--job-id" => match valor(&mut i) {
                Some(v) => job_id = Some(v),
                None => return erro("argument --job-id: expected one argument"),
            },
            "--permitir-parcial" => parcial = true,
            "--estado-ui" => estado_ui = true,
            "--orquestrador" => match valor(&mut i) {
                Some(v) if ["auto", "qwen", "regras"].contains(&v.as_str()) => orq = v,
                Some(v) => return erro(&format!("argument --orquestrador: invalid choice: '{}' (choose from 'auto', 'qwen', 'regras')", v)),
                None => return erro("argument --orquestrador: expected one argument"),
            },
            "--entrada" => match valor(&mut i) {
                Some(v) => entrada = Some(v),
                None => return erro("argument --entrada: expected one argument"),
            },
            "--exportar" => match valor(&mut i) {
                Some(v) => exportar = Some(v),
                None => return erro("argument --exportar: expected one argument"),
            },
            "--dias" => match valor(&mut i).and_then(|v| v.parse().ok()) {
                Some(v) => dias = v,
                None => return erro("argument --dias: invalid float value"),
            },
            x if x.starts_with("--workspace=") => ws = Some(x["--workspace=".len()..].into()),
            x if x.starts_with('-') && x.len() > 1 => return erro(&format!("unrecognized arguments: {}", x)),
            _ => pos.push(a),
        }
        i += 1;
    }
    let Some(cmd) = pos.first().cloned() else { return erro("the following arguments are required: cmd") };
    if cmd == "motores" {
        println!("{}", esp::matriz_texto());
        return 0;
    }
    let raiz = match comum::preparar_area(ws.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("minivideo-agentes: {}", e);
            return 1;
        }
    };
    agentes::ativar_path(&raiz); // ferramentas atualizadas (tecla U)
    match cmd.as_str() {
        "dispositivos" => {
            for d in dispositivos::detectar() {
                let vram = d.vram_mib.filter(|v| *v != 0.0).map_or("-".to_string(), |v| format!("{} MiB", agentes::num(v)));
                println!("{:<16} {:<12} {:<13} {:<10} {}", d.id, d.tipo, if d.usavel { "usável" } else { "inutilizável" }, vram, d.nome);
                for n in &d.notas {
                    println!("{:<16} - {}", "", n);
                }
            }
            0
        }
        "agentes" => {
            let (_, ats) = contexto(&raiz);
            if json_ {
                let l: Vec<Valor> = ats.iter().map(|a| Valor::Obj(vec![
                    ("agente".into(), Valor::Texto(a.agente.id.into())),
                    ("disponivel".into(), Valor::Bool(a.disponivel)),
                    ("dispositivo".into(), a.dispositivo.as_ref().map_or(Valor::Nulo, |d| Valor::Texto(d.id.clone()))),
                    ("ferramenta".into(), a.ferramenta.clone().map_or(Valor::Nulo, Valor::Texto)),
                    ("motivos".into(), Valor::textos(a.motivos.clone())),
                    ("estado".into(), Valor::Texto(a.agente.estado.into())),
                ])).collect();
                println!("{}", Valor::Lista(l).escrever_bonito());
                return 0;
            }
            for a in &ats {
                let dev = a.dispositivo.as_ref().map_or("nenhum", |d| d.id.as_str());
                println!("{}{:<20} [{}] dispositivo={}", if a.disponivel { "OK " } else { "-- " }, a.agente.nome, a.agente.estado, dev);
                for m in &a.motivos {
                    println!("      {}", m);
                }
            }
            0
        }
        "painel" => {
            println!("{}", agentes::painel(&contexto(&raiz).1));
            0
        }
        "plano" => {
            let Some(pedido) = pos.get(1) else { return erro("the following arguments are required: pedido") };
            println!("{}", agentes::explicar(&agentes::planejar_regras(pedido), &contexto(&raiz).1));
            0
        }
        "executar" => {
            let (Some(entrada), Some(pedido)) = (pos.get(1), pos.get(2)) else {
                return erro("the following arguments are required: entrada, pedido");
            };
            let Some(saida) = saida else { return erro("the following arguments are required: -o/--saida") };
            let (_, ats) = contexto(&raiz);
            let plano = agentes::planejar_regras(pedido);
            println!("{}", agentes::explicar(&plano, &ats));
            if !confirmar {
                println!("\nUse --confirmar para executar.");
                return 0;
            }
            let mut ex = Executor::novo(&raiz, ats, !sem_guard);
            let r = ex.executar(&plano, entrada, &saida, job_id.as_deref());
            println!();
            if r.ok {
                println!("Concluído: {} (job {}; log em {}/Logs)", saida, r.job_id, raiz);
                for (a, _, s) in &r.etapas {
                    println!("  {:<14} {:>7.1} s", a, s);
                }
                for n in &r.notas {
                    println!("  nota: {}", n);
                }
                0
            } else {
                eprintln!("Falhou: {} (job {})", r.erro.unwrap_or_default(), r.job_id);
                1
            }
        }
        "limpar" => {
            let jobs = format!("{}/Jobs", raiz);
            let itens = agentes::planejar_limpeza(&jobs, dias);
            let total = itens.iter().map(|i| i.bytes).sum::<u64>() as f64 / 1048576.0;
            let mut nomes: Vec<&str> = itens.iter().map(|i| i.job.as_str()).collect();
            nomes.sort();
            nomes.dedup();
            println!("{} arquivo(s) intermediário(s) em {} job(s) com mais de {} dia(s): {:.1} MiB", itens.len(), nomes.len(), g(dias), total);
            for j in &nomes {
                println!("  {}", j);
            }
            if itens.is_empty() {
                return 0;
            }
            if !confirmar {
                println!("Nada foi apagado. Use --confirmar para apagar (job.json e relatórios ficam).");
                return 0;
            }
            println!("Liberados {:.1} MiB.", agentes::executar_limpeza(&jobs, &itens) as f64 / 1048576.0);
            0
        }
        "schemas" => {
            let pasta = exportar.unwrap_or_else(|| format!("{}/Jobs/schemas", raiz));
            if let Err(e) = std::fs::create_dir_all(&pasta) {
                eprintln!("minivideo-agentes: {}: {}", pasta, e);
                return 1;
            }
            for nome in esquema::NOMES {
                let p = format!("{}/{}.schema.json", pasta, nome);
                if let Err(e) = std::fs::write(&p, esquema::texto(nome).unwrap_or("")) {
                    eprintln!("minivideo-agentes: {}: {}", p, e);
                    return 1;
                }
                println!("{}", p);
            }
            0
        }
        "especialistas" => especialistas(&raiz, &pos[1..], Opcoes { orq, entrada, json_, saida, confirmar, parcial, estado_ui }),
        outro => erro(&format!("argument cmd: invalid choice: '{}'", outro)),
    }
}

struct Opcoes {
    orq: String,
    entrada: Option<String>,
    json_: bool,
    saida: Option<String>,
    confirmar: bool,
    parcial: bool,
    estado_ui: bool,
}

fn falha(e: Falha, prefixo: &str) -> i32 {
    match e {
        Falha::Recusado(m) => {
            eprintln!("{}{}", prefixo, m);
            2
        }
        Falha::Erro(m) => {
            eprintln!("minivideo-agentes: {}", m);
            1
        }
    }
}

fn mostrar(r: &esp::ResultadoEsp) -> i32 {
    let (rc, out, err) = esp::mostrar_resultado(r);
    print!("{}", out);
    eprint!("{}", err);
    rc
}

fn executar_mostrando(pl: &PlanoEsp, saida: &str, raiz: &str, parcial: bool, prefixo: &str) -> Result<esp::ResultadoEsp, i32> {
    match esp::executar(pl, saida, raiz, parcial, true) {
        Ok(r) => Ok(r),
        Err(e) => Err(falha(e, prefixo)),
    }
}

fn ler_registro(caminho: &str) -> Result<Valor, String> {
    let t = std::fs::read_to_string(caminho).map_err(|e| format!("{}: {}", caminho, e))?;
    crate::json::ler(&t)
}

/// Grava `Jobs/.ui-job.json` de forma atômica (a janela lê o andamento dali).
fn gravar_estado(arq: &str, doc: Valor) {
    let tmp = format!("{}.{}.tmp", arq, std::process::id());
    if std::fs::write(&tmp, doc.escrever()).is_ok() {
        let _ = std::fs::rename(&tmp, arq);
    }
}

fn especialistas(raiz: &str, pos: &[String], o: Opcoes) -> i32 {
    let Some(sub) = pos.first() else { return erro("the following arguments are required: esp_cmd") };
    match sub.as_str() {
        "planejar" => {
            let Some(pedido) = pos.get(1) else { return erro("the following arguments are required: pedido") };
            let pl = match esp::planejar(pedido, o.entrada.as_deref(), &o.orq, raiz, None, None) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("minivideo-agentes: não foi possível planejar: {}", e);
                    return 1;
                }
            };
            let reg = esp::registro(&pl, None, Valor::Obj(vec![("status".into(), Valor::Texto("simulado".into()))]), None);
            let caminho = match esp::gravar_registro(raiz, &reg, "plano.json") {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("minivideo-agentes: {}", e);
                    return 1;
                }
            };
            if o.json_ {
                println!("{}", reg.escrever_bonito());
            } else {
                println!("{}", esp::resumo(&pl, false));
                println!("Plano completo (JSON validado): {}", caminho);
            }
            0
        }
        "editar" => {
            let (Some(entrada), Some(pedido)) = (pos.get(1), pos.get(2)) else {
                return erro("the following arguments are required: entrada, pedido");
            };
            let Some(saida) = o.saida else { return erro("the following arguments are required: -o/--saida") };
            // "-" = sem entrada (só serve para gerar vídeo)
            let pl = match esp::planejar(pedido, Some(entrada.as_str()).filter(|e| *e != "-"), &o.orq, raiz, None, None) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("minivideo-agentes: não foi possível planejar: {}", e);
                    return 1;
                }
            };
            println!("{}", esp::resumo(&pl, o.confirmar));
            if !o.confirmar {
                println!("\nUse --confirmar para executar.");
                return 0;
            }
            match executar_mostrando(&pl, &saida, raiz, o.parcial, "\nRecusado: ") {
                Ok(r) => mostrar(&r),
                Err(rc) => rc,
            }
        }
        "reproduzir" => {
            let Some(arq) = pos.get(1) else { return erro("the following arguments are required: registro") };
            let reg = match ler_registro(arq) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("Não é possível reproduzir: {}", e);
                    return 2;
                }
            };
            let pl = match esp::plano_de_registro(&reg, raiz, true) {
                Ok(p) => p,
                Err(Falha::Recusado(m) | Falha::Erro(m)) => {
                    eprintln!("Não é possível reproduzir: {}", m);
                    return 2;
                }
            };
            let saida = o.saida.unwrap_or_else(|| format!("{}/Saidas/{}.mp4", raiz, pl.job_id));
            println!("{}", esp::resumo(&pl, o.confirmar));
            if !o.confirmar {
                println!("\nUse --confirmar para executar.");
                return 0;
            }
            let r = match executar_mostrando(&pl, &saida, raiz, true, "Recusado: ") {
                Ok(r) => r,
                Err(rc) => return rc,
            };
            let rc = mostrar(&r);
            let antigo = reg.get("resultado").and_then(|x| x.get("saida_sha256")).and_then(Valor::texto).unwrap_or("");
            if rc == 0 && !antigo.is_empty() {
                let igual = Some(antigo) == r.saida_sha256.as_deref();
                println!("sha256 da saída {} ao job original{}", if igual { "IGUAL" } else { "diferente" },
                         if igual { "" } else { " (codificadores podem variar entre máquinas/versões)" });
            }
            rc
        }
        // Usado pela janela (tecla T): executa o plano.json que o usuário viu, com o mesmo job.
        "executar-plano" => {
            let Some(arq) = pos.get(1) else { return erro("the following arguments are required: plano") };
            let Some(saida) = o.saida else { return erro("the following arguments are required: -o/--saida") };
            let estado = format!("{}/Jobs/{}", raiz, ".ui-job.json");
            let pid = std::process::id() as f64;
            let txt = |x: &str| Valor::Texto(x.to_string());
            let reg = ler_registro(arq);
            let job = reg.as_ref().ok().and_then(|r| r.get("job_id")).and_then(Valor::texto).unwrap_or("?").to_string();
            if o.estado_ui {
                gravar_estado(&estado, Valor::Obj(vec![("pid".into(), Valor::Num(pid)), ("executando".into(), Valor::Bool(true)),
                    ("status".into(), txt(&format!("Executando job {}… (Logs/ e Jobs/ mostram cada etapa)", job)))]));
            }
            let res = reg.map_err(Falha::Erro).and_then(|r| esp::plano_de_registro(&r, raiz, false))
                .and_then(|pl| esp::executar(&pl, &saida, raiz, o.parcial, true));
            let (rc, msg) = match res {
                Ok(r) if r.status == "concluido" => {
                    let v = r.continuista.as_ref().and_then(|c| c.get("veredito")).and_then(Valor::texto).unwrap_or("?");
                    (0, format!("Continuísta: {} · concluído: {}", v, saida))
                }
                Ok(r) => (1, format!("Falhou ({}): {}", job, r.erro.unwrap_or_default())),
                Err(Falha::Recusado(m)) => (2, format!("Recusado: {}", m)),
                Err(Falha::Erro(m)) => (1, format!("Falhou ({}): {}", job, m)),
            };
            if o.estado_ui {
                gravar_estado(&estado, Valor::Obj(vec![("pid".into(), Valor::Num(pid)), ("executando".into(), Valor::Bool(false)),
                    ("msg".into(), txt(&msg))]));
            } else {
                println!("{}", msg);
            }
            rc
        }
        outro => erro(&format!("argument esp_cmd: invalid choice: '{}'", outro)),
    }
}
