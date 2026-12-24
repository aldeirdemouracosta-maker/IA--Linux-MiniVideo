//! `minivideo-agentes`: dispositivos, agentes, plano, execução e limpeza.
//! Os comandos dos especialistas (`especialistas`, `motores`, `schemas`) ainda são da
//! versão Python e são repassados a ela.

use crate::agentes::{self, Atribuicao, PASTAS_DE_FERRAMENTAS};
use crate::comum;
use crate::dispositivos::{self, Dispositivo};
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

/// Repassa à versão Python (comandos dos especialistas, fase 3c).
fn python(args: &[String]) -> i32 {
    use std::os::unix::process::CommandExt;
    let py = std::env::var("MINIVIDEO_PYTHON").ok().filter(|x| !x.is_empty()).unwrap_or_else(|| "python3".into());
    let e = std::process::Command::new(&py).args(["-m", "minivideo_agents"]).args(args).exec();
    eprintln!("minivideo-agentes: não foi possível executar {}: {}", py, e);
    127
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
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        if pos.first().map_or(false, |c| ["motores", "schemas", "especialistas"].contains(&c.as_str())) {
            return python(&args);
        }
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
                          motores, schemas, especialistas  (Diretor, Editor, Fiscal e Continuísta)", USO);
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
    if ["motores", "schemas", "especialistas"].contains(&cmd.as_str()) {
        return python(&args);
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
        outro => erro(&format!("argument cmd: invalid choice: '{}'", outro)),
    }
}
