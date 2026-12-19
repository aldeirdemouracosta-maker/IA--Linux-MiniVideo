//! Ações do Safety Guard sobre o JOB — nunca sobre o hardware.
//!
//! Só pede ao job menos carga, pausa, retoma ou encerra o processo. Nada de sysfs, clocks,
//! voltagens, ventoinha ou firmware. Também: o log JSONL por job.

use crate::json::Valor;
use crate::politica::{Decisao, CRITICO, PAUSAR, REDUZIR};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    // libc (já ligada pela biblioteca padrão): sinal para o grupo de processos do job.
    fn kill(pid: i32, sig: i32) -> i32;
}

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const SIGCONT: i32 = 18;
const SIGSTOP: i32 = 19;

/// O que um job sabe fazer. Padrão: não suportado (false).
pub trait ControleJob {
    fn reduzir(&mut self) -> bool {
        false
    }
    fn restaurar(&mut self) -> bool {
        false
    }
    fn pausar(&mut self) -> bool {
        false
    }
    fn retomar(&mut self) -> bool {
        false
    }
    fn encerrar(&mut self, _motivo: &str) -> bool {
        false
    }
}

/// Processo externo do próprio usuário (sem root), num grupo de processos próprio.
/// Pausa com SIGSTOP e retoma com SIGCONT no grupo (para de mandar trabalho à GPU, mas mantém a
/// VRAM); encerra com SIGTERM e, após `carencia`, SIGKILL. Processo genérico não reduz carga.
pub struct ControleProcesso<'a> {
    pub filho: &'a mut Child,
    pub carencia: Duration,
}

impl ControleProcesso<'_> {
    fn vivo(&mut self) -> bool {
        matches!(self.filho.try_wait(), Ok(None))
    }

    fn sinal(&mut self, sig: i32) -> bool {
        if !self.vivo() {
            return false;
        }
        // O filho foi criado com process_group(0): o id do grupo é o pid dele.
        unsafe { kill(-(self.filho.id() as i32), sig) == 0 }
    }
}

impl ControleJob for ControleProcesso<'_> {
    fn pausar(&mut self) -> bool {
        self.sinal(SIGSTOP)
    }

    fn retomar(&mut self) -> bool {
        self.sinal(SIGCONT)
    }

    fn encerrar(&mut self, _motivo: &str) -> bool {
        self.sinal(SIGCONT); // processo parado não trata SIGTERM
        if !self.sinal(SIGTERM) {
            return false;
        }
        let inicio = Instant::now();
        while inicio.elapsed() < self.carencia {
            if !self.vivo() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.sinal(SIGKILL);
        let _ = self.filho.wait();
        true
    }
}

/// Traduz TRANSIÇÕES de nível em ações; repetir o mesmo nível não reage de novo.
#[derive(Default)]
pub struct Despachante {
    pub pausado: bool,
    pub encerrado: bool,
}

impl Despachante {
    pub fn aplicar(&mut self, c: &mut dyn ControleJob, d: &Decisao) -> Vec<Valor> {
        let mut ev = Vec::new();
        if self.encerrado {
            return ev;
        }
        let motivo = d.motivos.join("; ");
        let evento = |acao: &str, ok: bool, motivo: Option<&str>| {
            let mut v = Valor::Obj(vec![("acao".into(), Valor::Texto(acao.into())), ("ok".into(), Valor::Bool(ok))]);
            if let Some(m) = motivo {
                v.set("motivo", Valor::Texto(m.into()));
            }
            v
        };
        let (n, ant) = (d.nivel, d.anterior);
        if n == CRITICO {
            let ok = c.encerrar(&motivo);
            self.encerrado = true;
            ev.push(evento("encerrar", ok, Some(&motivo)));
            return ev;
        }
        // Subindo: reduz carga antes de pausar. Descendo: retoma antes de restaurar.
        if n < PAUSAR && self.pausado {
            let ok = c.retomar();
            self.pausado = !ok;
            ev.push(evento("retomar", ok, None));
        }
        if n >= REDUZIR && ant < REDUZIR {
            let ok = c.reduzir();
            ev.push(evento("reduzir_carga", ok, Some(if ok { &motivo } else { "motor não suporta redução de carga" })));
        } else if n < REDUZIR && ant >= REDUZIR {
            let ok = c.restaurar();
            ev.push(evento("restaurar_carga", ok, None));
        }
        if n >= PAUSAR && !self.pausado {
            let ok = c.pausar();
            self.pausado = ok;
            ev.push(evento("pausar", ok, Some(&motivo)));
        }
        ev
    }
}

/// Um arquivo `<job_id>.guard.jsonl` por job; uma linha JSON por registro.
pub struct LogJob {
    pub job_id: String,
    pub caminho: PathBuf,
}

pub fn job_id_valido(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && id != "." && id != ".."
}

impl LogJob {
    pub fn novo(dir: &str, job_id: &str) -> Result<LogJob, String> {
        if !job_id_valido(job_id) {
            return Err("job_id deve conter apenas letras, números, '.', '_' ou '-'".into());
        }
        fs::create_dir_all(dir).map_err(|e| format!("não foi possível criar {}: {}", dir, e))?;
        Ok(LogJob { job_id: job_id.into(), caminho: PathBuf::from(dir).join(format!("{}.guard.jsonl", job_id)) })
    }

    pub fn escrever(&self, tipo: &str, dados: Vec<(String, Valor)>) {
        let mut reg = vec![("ts".to_string(), Valor::Texto(iso_utc_agora())),
                           ("job_id".to_string(), Valor::Texto(self.job_id.clone())),
                           ("tipo".to_string(), Valor::Texto(tipo.into()))];
        reg.extend(dados);
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&self.caminho) {
            let _ = writeln!(f, "{}", Valor::Obj(reg).escrever());
        }
    }
}

/// Data e hora UTC no formato do Python `datetime.isoformat()` (ex.: 2026-12-19T10:00:00.123456+00:00).
pub fn iso_utc_agora() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    iso_utc(d.as_secs() as i64, d.subsec_micros())
}

pub fn iso_utc(segundos: i64, micros: u32) -> String {
    let dias = segundos.div_euclid(86400);
    let resto = segundos.rem_euclid(86400);
    // Algoritmo "days from civil" (Howard Hinnant), ao contrário.
    let z = dias + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = yoe + era * 400 + if mes <= 2 { 1 } else { 0 };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}+00:00", ano, mes, dia,
            resto / 3600, (resto % 3600) / 60, resto % 60, micros)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::politica::{config_padrao, Politica};
    use crate::sensores::{agora, metricas_vazias, Leitura};

    #[derive(Default)]
    struct Gravador {
        chamadas: Vec<&'static str>,
        reduz: bool,
    }

    impl ControleJob for Gravador {
        fn reduzir(&mut self) -> bool {
            self.chamadas.push("reduce");
            self.reduz
        }
        fn restaurar(&mut self) -> bool {
            self.chamadas.push("restore");
            true
        }
        fn pausar(&mut self) -> bool {
            self.chamadas.push("pause");
            true
        }
        fn retomar(&mut self) -> bool {
            self.chamadas.push("resume");
            true
        }
        fn encerrar(&mut self, _: &str) -> bool {
            self.chamadas.push("stop");
            true
        }
    }

    fn temp(t: f64) -> Leitura {
        let mut m = metricas_vazias();
        m[0].1 = Some(t);
        Leitura { device_id: "fake:0".into(), backend: "fake".into(), timestamp: agora(), metricas: m, erros: vec![] }
    }

    #[test]
    fn so_transicoes_geram_acoes() {
        let (mut g, mut p, mut d) = (Gravador { reduz: true, ..Default::default() }, Politica::nova(config_padrao()).unwrap(), Despachante::default());
        for t in [60.0, 81.0, 81.0, 86.0, 86.0, 60.0, 60.0, 60.0, 60.0, 60.0, 60.0] {
            d.aplicar(&mut g, &p.avaliar(&temp(t)));
        }
        assert_eq!(g.chamadas, ["reduce", "pause", "resume", "restore"]);
    }

    #[test]
    fn reducao_nao_suportada_e_informada() {
        let (mut g, mut p) = (Gravador::default(), Politica::nova(config_padrao()).unwrap());
        let ev = Despachante::default().aplicar(&mut g, &p.avaliar(&temp(81.0)));
        assert_eq!(ev[0].get("acao").unwrap().texto(), Some("reduzir_carga"));
        assert_eq!(ev[0].get("ok"), Some(&Valor::Bool(false)));
        assert!(ev[0].get("motivo").unwrap().texto().unwrap().contains("não suporta"));
    }

    #[test]
    fn critico_encerra_uma_vez() {
        let (mut g, mut p, mut d) = (Gravador::default(), Politica::nova(config_padrao()).unwrap(), Despachante::default());
        d.aplicar(&mut g, &p.avaliar(&temp(95.0)));
        d.aplicar(&mut g, &p.avaliar(&temp(95.0)));
        assert_eq!(g.chamadas, ["stop"]);
        assert!(d.encerrado);
    }

    #[test]
    fn job_id_recusa_caminho_para_fora() {
        assert!(LogJob::novo("/tmp/x", "../fora").is_err());
        assert!(!job_id_valido(".."));
        assert!(job_id_valido("esp-20261219_1.a"));
    }

    #[test]
    fn data_iso_igual_ao_python() {
        assert_eq!(iso_utc(0, 0), "1970-01-01T00:00:00.000000+00:00");
        assert_eq!(iso_utc(1798715655, 123456), "2026-12-31T11:14:15.123456+00:00");
        assert_eq!(iso_utc(951782400, 0), "2000-02-29T00:00:00.000000+00:00");
    }
}
