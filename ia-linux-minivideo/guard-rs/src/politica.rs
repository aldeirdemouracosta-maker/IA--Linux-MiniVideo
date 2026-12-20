//! Decisões do Safety Guard: limites configuráveis + histerese.
//!
//! Recebe uma leitura e devolve um nível. Não executa nada (quem age é `acoes`).
//! Sensor indisponível nunca dispara limite numérico.

use crate::json::{self, Valor};
use crate::sensores::Leitura;

pub const NIVEIS: [&str; 5] = ["normal", "atencao", "reduzir", "pausar", "critico"];
pub const NORMAL: usize = 0;
pub const ATENCAO: usize = 1;
pub const REDUZIR: usize = 2;
pub const PAUSAR: usize = 3;
pub const CRITICO: usize = 4;

/// Padrões conservadores para RX 580 (Polaris). O firmware só estrangula perto de ~94 °C na
/// borda; paramos bem antes. Ajuste com um JSON (--config).
pub const CONFIG_PADRAO: &str = r#"{
  "limites": {
    "temp_edge_c": {"atencao": 75, "reduzir": 80, "pausar": 85, "critico": 90, "histerese": 5},
    "temp_hotspot_c": {"atencao": 90, "reduzir": 95, "pausar": 100, "critico": 105, "histerese": 5},
    "temp_mem_c": {"atencao": 85, "reduzir": 90, "pausar": 95, "critico": 100, "histerese": 5},
    "vram_pct": {"atencao": 85, "reduzir": 92, "histerese": 4},
    "power_pct_cap": {"atencao": 95, "reduzir": 102, "histerese": 5},
    "temp_cpu_c": {"atencao": 75, "reduzir": 80, "pausar": 85, "critico": 92, "histerese": 5}
  },
  "cpu_abaixo_do_crit_c": {"pausar": 10, "critico": 3},
  "amostras_para_rebaixar": 3,
  "sem_temperatura": "atencao",
  "ventoinha_parada_acima_c": 70
}"#;

pub fn config_padrao() -> Valor {
    json::ler(CONFIG_PADRAO).expect("CONFIG_PADRAO é JSON válido")
}

/// Junta o JSON do usuário ao padrão (limites por métrica são mesclados) e valida.
pub fn mesclar(mut base: Valor, usuario: &Valor) -> Result<Valor, String> {
    let Valor::Obj(pares) = usuario else { return Err("a configuração precisa ser um objeto JSON".into()) };
    for (chave, valor) in pares {
        if chave == "limites" {
            let Valor::Obj(metricas) = valor else { return Err("'limites' precisa ser um objeto".into()) };
            let mut limites = base.get("limites").cloned().unwrap_or_else(Valor::obj);
            for (metrica, lim) in metricas {
                let Valor::Obj(lim_pares) = lim else { return Err(format!("limites de '{}' precisam ser um objeto", metrica)) };
                let mut atual = limites.get(metrica).cloned().unwrap_or_else(Valor::obj);
                for (k, v) in lim_pares {
                    atual.set(k, v.clone());
                }
                limites.set(metrica, atual);
            }
            base.set("limites", limites);
        } else {
            base.set(chave, valor.clone());
        }
    }
    validar(&base)?;
    Ok(base)
}

pub fn validar(cfg: &Valor) -> Result<(), String> {
    let Some(Valor::Obj(limites)) = cfg.get("limites") else { return Err("configuração sem 'limites'".into()) };
    for (metrica, lim) in limites {
        let mut valores = Vec::new();
        for n in &NIVEIS[1..] {
            match lim.get(n) {
                None | Some(Valor::Nulo) => {}
                Some(Valor::Num(v)) => valores.push(*v),
                Some(_) => return Err(format!("limite '{}' de '{}' precisa ser número", n, metrica)),
            }
        }
        if valores.windows(2).any(|w| w[0] > w[1]) {
            return Err(format!("limites de '{}' precisam ser crescentes: {}", metrica, lim.escrever()));
        }
        match lim.get("histerese") {
            None | Some(Valor::Nulo) => {}
            Some(Valor::Num(h)) if *h >= 0.0 => {}
            _ => return Err(format!("histerese negativa em '{}'", metrica)),
        }
    }
    match cfg.get("sem_temperatura").and_then(Valor::texto) {
        Some("atencao") | Some("pausar") => {}
        _ => return Err("sem_temperatura deve ser 'atencao' ou 'pausar'".into()),
    }
    match cfg.get("amostras_para_rebaixar").and_then(Valor::num) {
        Some(n) if n >= 0.0 => {}
        _ => return Err("amostras_para_rebaixar deve ser um número ≥ 0".into()),
    }
    if let Some(m) = cfg.get("cpu_abaixo_do_crit_c").filter(|m| **m != Valor::Nulo) {
        for n in ["pausar", "critico"] {
            match m.get(n) {
                None | Some(Valor::Nulo) => {}
                Some(Valor::Num(v)) if *v >= 0.0 => {}
                _ => return Err(format!("cpu_abaixo_do_crit_c.{} deve ser um número ≥ 0", n)),
            }
        }
    }
    if cfg.get("ventoinha_parada_acima_c").and_then(Valor::num).is_none() {
        return Err("ventoinha_parada_acima_c deve ser um número".into());
    }
    Ok(())
}

/// Valores que a política compara: temperaturas e as frações de VRAM e potência.
pub fn valores_derivados(l: &Leitura) -> Vec<(&'static str, Option<f64>)> {
    let pct = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) if b != 0.0 => Some(a * 100.0 / b),
        _ => None,
    };
    vec![
        ("temp_edge_c", l.get("temp_edge_c")),
        ("temp_hotspot_c", l.get("temp_hotspot_c")),
        ("temp_mem_c", l.get("temp_mem_c")),
        ("temp_cpu_c", l.get("temp_cpu_c")),
        ("vram_pct", pct(l.get("vram_used_mib"), l.get("vram_total_mib"))),
        ("power_pct_cap", pct(l.get("power_w"), l.get("power_cap_w"))),
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decisao {
    pub nivel: usize,
    pub anterior: usize,
    pub motivos: Vec<String>,
}

impl Decisao {
    pub fn mudou(&self) -> bool {
        self.nivel != self.anterior
    }

    pub fn json(&self) -> Valor {
        Valor::Obj(vec![
            ("nivel".into(), Valor::Texto(NIVEIS[self.nivel].into())),
            ("anterior".into(), Valor::Texto(NIVEIS[self.anterior].into())),
            ("motivos".into(), Valor::textos(self.motivos.clone())),
        ])
    }
}

/// Estado entre amostras (histerese e espera para rebaixar). Vai e volta em JSON no `avaliar`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Estado {
    pub nivel: usize,
    pub niveis_metrica: Vec<(String, usize)>,
    pub abaixo: u64,
}

impl Estado {
    pub fn json(&self) -> Valor {
        Valor::Obj(vec![
            ("nivel".into(), Valor::Num(self.nivel as f64)),
            ("niveis_metrica".into(),
             Valor::Obj(self.niveis_metrica.iter().map(|(k, v)| (k.clone(), Valor::Num(*v as f64))).collect())),
            ("abaixo".into(), Valor::Num(self.abaixo as f64)),
        ])
    }

    pub fn de_json(v: &Valor) -> Result<Estado, String> {
        let nivel_ok = |n: f64| n >= 0.0 && n <= CRITICO as f64 && n == n.trunc();
        let nivel = v.get("nivel").and_then(Valor::num).filter(|n| nivel_ok(*n)).ok_or("estado: 'nivel' inválido")?;
        let mut niveis_metrica = Vec::new();
        if let Some(Valor::Obj(p)) = v.get("niveis_metrica") {
            for (k, n) in p {
                let n = n.num().filter(|n| nivel_ok(*n)).ok_or("estado: nível de métrica inválido")?;
                niveis_metrica.push((k.clone(), n as usize));
            }
        }
        let abaixo = v.get("abaixo").and_then(Valor::num).unwrap_or(0.0).max(0.0) as u64;
        Ok(Estado { nivel: nivel as usize, niveis_metrica, abaixo })
    }

    fn nivel_metrica(&self, m: &str) -> usize {
        self.niveis_metrica.iter().find(|(k, _)| k == m).map(|(_, v)| *v).unwrap_or(NORMAL)
    }

    fn marcar(&mut self, m: &str, n: Option<usize>) {
        self.niveis_metrica.retain(|(k, _)| k != m);
        if let Some(n) = n {
            self.niveis_metrica.push((m.to_string(), n));
        }
    }
}

pub struct Politica {
    pub config: Valor,
    pub estado: Estado,
}

impl Politica {
    pub fn nova(config: Valor) -> Result<Politica, String> {
        validar(&config)?;
        Ok(Politica { config, estado: Estado::default() })
    }

    fn nivel_da_metrica(&self, metrica: &str, valor: f64, lim: &Valor) -> usize {
        let degraus: Vec<(usize, f64)> = (1..NIVEIS.len())
            .filter_map(|i| lim.get(NIVEIS[i]).and_then(Valor::num).map(|v| (i, v)))
            .collect();
        let hist = lim.get("histerese").and_then(Valor::num).unwrap_or(0.0);
        let atual = self.estado.nivel_metrica(metrica);
        // Sobe na hora ao cruzar o limite.
        let mut bruto = NORMAL;
        for (i, limiar) in &degraus {
            if valor >= *limiar {
                bruto = *i;
            }
        }
        if bruto >= atual {
            return bruto;
        }
        // Desce só quando o valor fica abaixo do limite atual menos a histerese.
        let mut nivel = atual;
        while nivel > bruto {
            if let Some((_, limiar)) = degraus.iter().find(|(i, _)| *i == nivel) {
                if valor >= limiar - hist {
                    break;
                }
            }
            nivel -= 1;
        }
        nivel
    }

    pub fn avaliar(&mut self, l: &Leitura) -> Decisao {
        let anterior = self.estado.nivel;
        if anterior == CRITICO {
            return Decisao { nivel: CRITICO, anterior: CRITICO,
                             motivos: vec!["nível crítico já atingido; job deve permanecer encerrado".into()] };
        }
        let mut motivos = Vec::new();
        let mut alvo = NORMAL;
        let valores = valores_derivados(l);
        let valor_de = |m: &str| valores.iter().find(|(k, _)| *k == m).and_then(|(_, v)| *v);
        if let Some(Valor::Obj(limites)) = self.config.get("limites").cloned() {
            for (metrica, lim) in &limites {
                let Some(valor) = valor_de(metrica) else {
                    self.estado.marcar(metrica, None);
                    continue;
                };
                let n = self.nivel_da_metrica(metrica, valor, lim);
                self.estado.marcar(metrica, Some(n));
                if n > NORMAL {
                    motivos.push(format!("{}={:.1} → {}", metrica, valor, NIVEIS[n]));
                }
                alvo = alvo.max(n);
            }
        }
        if ["temp_edge_c", "temp_hotspot_c", "temp_mem_c"].iter().all(|k| valor_de(k).is_none()) {
            let n = if self.config.get("sem_temperatura").and_then(Valor::texto) == Some("pausar") { PAUSAR } else { ATENCAO };
            motivos.push("nenhum sensor de temperatura disponível".into());
            alvo = alvo.max(n);
        }
        // Margem até o limite que o próprio processador informa (temp*_crit do hwmon): vale mesmo
        // que os limites absolutos de temp_cpu_c estejam altos demais para esta CPU.
        if let (Some(t), Some(crit)) = (l.get("temp_cpu_c"), l.get("temp_cpu_crit_c")) {
            let margem = |n: &str| self.config.get("cpu_abaixo_do_crit_c").and_then(|m| m.get(n)).and_then(Valor::num);
            for (n, nivel) in [("pausar", PAUSAR), ("critico", CRITICO)] {
                if let Some(m) = margem(n) {
                    if t >= crit - m && nivel > alvo {
                        motivos.push(format!("CPU a {:.1} °C, a {:.1} °C do limite dela ({:.0} °C) → {}", t, crit - t, crit, NIVEIS[nivel]));
                        alvo = nivel;
                    }
                }
            }
        }
        let borda = valor_de("temp_edge_c");
        let limite_vent = self.config.get("ventoinha_parada_acima_c").and_then(Valor::num).unwrap_or(f64::INFINITY);
        if let (Some(rpm), Some(b)) = (l.get("fan_rpm"), borda) {
            if rpm == 0.0 && b >= limite_vent {
                motivos.push(format!("ventoinha a 0 RPM com borda a {:.1} °C", b));
                alvo = alvo.max(ATENCAO);
            }
        }
        let amostras = self.config.get("amostras_para_rebaixar").and_then(Valor::num).unwrap_or(3.0) as u64;
        if alvo >= anterior {
            self.estado.nivel = alvo;
            self.estado.abaixo = 0;
        } else {
            self.estado.abaixo += 1;
            if self.estado.abaixo >= amostras {
                self.estado.nivel = alvo;
                self.estado.abaixo = 0;
            } else {
                motivos.push(format!("aguardando {} amostras estáveis para sair de {}", amostras, NIVEIS[anterior]));
            }
        }
        Decisao { nivel: self.estado.nivel, anterior, motivos }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::sensores::{agora, metricas_vazias};

    #[test]
    fn cpu_quente_pausa_pelo_limite_absoluto_e_pela_margem_do_crit() {
        let mut p = Politica::nova(config_padrao()).unwrap();
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 50.0), ("temp_cpu_c", 70.0)])).nivel, NORMAL);
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 50.0), ("temp_cpu_c", 86.0)])).nivel, PAUSAR);
        // CPU com limite de 80 °C: a 71 °C já está a 9 °C do limite → pausar.
        let mut p = Politica::nova(config_padrao()).unwrap();
        let d = p.avaliar(&leitura(&[("temp_edge_c", 50.0), ("temp_cpu_c", 71.0), ("temp_cpu_crit_c", 80.0)]));
        assert_eq!(d.nivel, PAUSAR);
        assert!(d.motivos.iter().any(|m| m.contains("limite dela")));
        let mut p = Politica::nova(config_padrao()).unwrap();
        let d = p.avaliar(&leitura(&[("temp_edge_c", 50.0), ("temp_cpu_c", 78.0), ("temp_cpu_crit_c", 80.0)]));
        assert_eq!(d.nivel, CRITICO);
    }

    #[test]
    fn so_cpu_nao_satisfaz_a_falta_de_temperatura_da_gpu() {
        let mut p = Politica::nova(config_padrao()).unwrap();
        let d = p.avaliar(&leitura(&[("temp_cpu_c", 50.0)]));
        assert_eq!(d.nivel, ATENCAO);
        assert!(d.motivos.iter().any(|m| m.contains("nenhum sensor")));
    }

    fn leitura(pares: &[(&'static str, f64)]) -> Leitura {
        let mut m = metricas_vazias();
        for (k, v) in pares {
            m.iter_mut().find(|(c, _)| c == k).unwrap().1 = Some(*v);
        }
        Leitura { device_id: "fake:0".into(), backend: "fake".into(), timestamp: agora(), metricas: m, erros: vec![] }
    }

    fn pol() -> Politica {
        Politica::nova(config_padrao()).unwrap()
    }

    #[test]
    fn sobe_na_hora() {
        let mut p = pol();
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 60.0)])).nivel, NORMAL);
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 81.0)])).nivel, REDUZIR);
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 86.0)])).nivel, PAUSAR);
    }

    #[test]
    fn histerese_e_espera_para_rebaixar() {
        let mut p = pol();
        p.avaliar(&leitura(&[("temp_edge_c", 86.0)]));
        // 82 °C: abaixo de 85, mas não abaixo de 85-5 → continua pausado.
        for _ in 0..5 {
            assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 82.0)])).nivel, PAUSAR);
        }
        let n: Vec<usize> = (0..3).map(|_| p.avaliar(&leitura(&[("temp_edge_c", 79.0)])).nivel).collect();
        assert_eq!(n, [PAUSAR, PAUSAR, REDUZIR]);
        let n: Vec<usize> = (0..3).map(|_| p.avaliar(&leitura(&[("temp_edge_c", 60.0)])).nivel).collect();
        assert_eq!(*n.last().unwrap(), NORMAL);
    }

    #[test]
    fn critico_fica_travado() {
        let mut p = pol();
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 91.0)])).nivel, CRITICO);
        assert_eq!(p.avaliar(&leitura(&[("temp_edge_c", 40.0)])).nivel, CRITICO);
    }

    #[test]
    fn sem_temperatura() {
        assert_eq!(pol().avaliar(&leitura(&[])).nivel, ATENCAO);
        let mut cfg = config_padrao();
        cfg.set("sem_temperatura", Valor::Texto("pausar".into()));
        assert_eq!(Politica::nova(cfg).unwrap().avaliar(&leitura(&[])).nivel, PAUSAR);
    }

    #[test]
    fn vram_e_potencia() {
        let d = pol().avaliar(&leitura(&[("temp_edge_c", 50.0), ("vram_used_mib", 7700.0), ("vram_total_mib", 8192.0)]));
        assert_eq!(d.nivel, REDUZIR);
        assert!(d.motivos.iter().any(|m| m.contains("vram_pct")));
        let d = pol().avaliar(&leitura(&[("temp_edge_c", 50.0), ("power_w", 180.0), ("power_cap_w", 185.0)]));
        assert_eq!(d.nivel, ATENCAO);
    }

    #[test]
    fn ventoinha_parada_no_calor() {
        let d = pol().avaliar(&leitura(&[("temp_edge_c", 72.0), ("fan_rpm", 0.0)]));
        assert_eq!(d.nivel, ATENCAO);
        assert!(d.motivos.iter().any(|m| m.contains("ventoinha")));
    }

    #[test]
    fn mescla_e_validacao_da_config() {
        let u = json::ler(r#"{"limites": {"temp_edge_c": {"pausar": 83}}, "amostras_para_rebaixar": 1}"#).unwrap();
        let c = mesclar(config_padrao(), &u).unwrap();
        assert_eq!(c.get("limites").unwrap().get("temp_edge_c").unwrap().get("pausar").unwrap().num(), Some(83.0));
        assert_eq!(c.get("limites").unwrap().get("temp_edge_c").unwrap().get("critico").unwrap().num(), Some(90.0));
        assert_eq!(c.get("amostras_para_rebaixar").unwrap().num(), Some(1.0));
        let ruim = json::ler(r#"{"limites": {"temp_edge_c": {"atencao": 95}}}"#).unwrap();
        assert!(mesclar(config_padrao(), &ruim).unwrap_err().contains("crescentes"));
        let ruim = json::ler(r#"{"sem_temperatura": "ignorar"}"#).unwrap();
        assert!(mesclar(config_padrao(), &ruim).is_err());
    }

    #[test]
    fn estado_vai_e_volta_em_json() {
        let mut p = pol();
        p.avaliar(&leitura(&[("temp_edge_c", 86.0)]));
        p.avaliar(&leitura(&[("temp_edge_c", 79.0)]));
        let e = Estado::de_json(&json::ler(&p.estado.json().escrever()).unwrap()).unwrap();
        assert_eq!(e, p.estado);
        // continuar com o estado restaurado dá o mesmo resultado que continuar direto
        let mut q = Politica { config: config_padrao(), estado: e };
        assert_eq!(q.avaliar(&leitura(&[("temp_edge_c", 79.0)])), p.avaliar(&leitura(&[("temp_edge_c", 79.0)])));
        assert!(Estado::de_json(&json::ler(r#"{"nivel": 9}"#).unwrap()).is_err());
    }
}
