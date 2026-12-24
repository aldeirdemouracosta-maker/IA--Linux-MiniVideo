//! HTTP só leitura pelo `curl` do sistema (o Rust sem crates externos não tem TLS).
//!
//! Só HTTPS, também nos redirecionamentos. `MINIVIDEO_HTTP_LOCAL=1` libera http://127.0.0.1
//! e http://localhost, para os testes com servidor local; nenhum outro http é aceito.

use crate::comum::{self, Juntar};
use crate::json::{self, Valor};
use crate::sha256::Sha256;
use std::io::Read;

pub const USER_AGENT: &str = "minivideo-atualizar/1";

pub fn local_permitido(url: &str) -> bool {
    std::env::var("MINIVIDEO_HTTP_LOCAL").map_or(false, |v| v == "1")
        && ["http://127.0.0.1:", "http://127.0.0.1/", "http://localhost:", "http://localhost/"].iter().any(|p| url.starts_with(p))
}

pub fn conferir_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") || local_permitido(url) {
        Ok(())
    } else {
        Err(format!("só HTTPS é aceito: {}", url))
    }
}

pub fn base(url: &str, limite_s: f64) -> Vec<String> {
    let protos = if local_permitido(url) { "=http,https" } else { "=https" };
    vec!["curl".into(), "-sS".into(), "-L".into(), "--fail".into(), "--proto".into(), protos.into(),
         "--proto-redir".into(), protos.into(), "-A".into(), USER_AGENT.into(), "--max-time".into(),
         format!("{}", limite_s.max(1.0) as u64)]
}

pub fn erro_do_curl(texto: &str, codigo: Option<i32>) -> String {
    let t = texto.trim();
    match codigo {
        None => "curl ausente: não há como acessar a rede".into(),
        Some(-999) => "tempo esgotado".into(),
        _ if t.is_empty() => format!("curl saiu com {}", codigo.unwrap_or(0)),
        _ => t.lines().last().unwrap_or(t).to_string(),
    }
}

/// GET que devolve JSON (até 4 MiB).
pub fn json(url: &str, limite_s: f64) -> Result<Valor, String> {
    conferir_url(url)?;
    let mut cmd = base(url, limite_s);
    cmd.extend(["-H".into(), "Accept: application/json".into(), "--max-filesize".into(), "4194304".into(), url.into()]);
    let c: Vec<&str> = cmd.iter().map(String::as_str).collect();
    let saida = comum::rodar(&c, limite_s + 5.0, None, Juntar::Separados);
    if saida.codigo != Some(0) {
        return Err(erro_do_curl(&saida.texto, saida.codigo));
    }
    // com Juntar::Separados o stderr vem depois; com -sS e sucesso ele fica vazio
    json::ler(saida.texto.trim()).map_err(|e| format!("JSON inválido: {}", e))
}

/// Baixa para `destino` (via destino.part) e devolve o sha256. Passou do limite: apaga e recusa.
pub fn baixar(url: &str, destino: &str, limite_mib: u64, limite_s: f64) -> Result<String, String> {
    conferir_url(url)?;
    let parcial = format!("{}.part", destino);
    let limite_b = limite_mib * 1024 * 1024;
    let mut cmd = base(url, limite_s);
    cmd.extend(["--max-filesize".into(), limite_b.to_string(), "-o".into(), parcial.clone(), url.into()]);
    let c: Vec<&str> = cmd.iter().map(String::as_str).collect();
    let saida = comum::rodar(&c, limite_s + 5.0, None, Juntar::Sim);
    let apagar = || {
        let _ = std::fs::remove_file(&parcial);
    };
    if saida.codigo == Some(63) {
        apagar();
        return Err(format!("download passou do limite de {} MiB", limite_mib));
    }
    if saida.codigo != Some(0) {
        apagar();
        return Err(format!("falha no download: {}", erro_do_curl(&saida.texto, saida.codigo)));
    }
    let mut f = std::fs::File::open(&parcial).map_err(|e| {
        apagar();
        format!("falha no download: {}", e)
    })?;
    let mut h = Sha256::default();
    let mut total = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("falha no download: {}", e))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > limite_b {
            apagar();
            return Err(format!("download passou do limite de {} MiB", limite_mib));
        }
        h.atualizar(&buf[..n]);
    }
    std::fs::rename(&parcial, destino).map_err(|e| {
        apagar();
        format!("falha no download: {}", e)
    })?;
    Ok(h.hex())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_https() {
        assert!(conferir_url("https://huggingface.co/x").is_ok());
        assert!(conferir_url("http://huggingface.co/x").is_err());
        assert!(conferir_url("file:///etc/passwd").is_err());
        assert!(conferir_url("http://127.0.0.1.exemplo.com/x").is_err());
    }
}
