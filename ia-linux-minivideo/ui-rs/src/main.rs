//! `minivideo-ui` — janela de pastas do IA-Linux MiniVideo (terminal, só teclado).
//!
//! Roda no console do ISO (tty1) e em qualquer terminal Linux. Fase 1 da migração para Rust:
//! a janela, a navegação, a prévia (mpv), as informações (ffprobe), a GPU (minivideo-guard),
//! a ajuda e a nova pasta são nativas; T, C, U, M, A e D ainda abrem as telas em Python.

mod app;
#[allow(dead_code)] // módulo compartilhado com guard-rs
mod json;
mod pasta;
mod term;

use std::process::ExitCode;

const AJUDA: &str = "uso: minivideo-ui [--workspace PASTA]
Interface de pastas do IA-Linux MiniVideo.
  --workspace PASTA   pasta de trabalho (padrão: /data/minivideo ou ~/MiniVideo)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut raiz: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                println!("{}", AJUDA);
                return ExitCode::SUCCESS;
            }
            "--workspace" if i + 1 < args.len() => {
                raiz = Some(args[i + 1].clone());
                i += 1;
            }
            a if a.starts_with("--workspace=") => raiz = Some(a["--workspace=".len()..].to_string()),
            outro => {
                eprintln!("minivideo-ui: argumento desconhecido: {}\n{}", outro, AJUDA);
                return ExitCode::from(2);
            }
        }
        i += 1;
    }
    let ws = pasta::Workspace::novo(raiz.as_deref());
    ws.ativar_path(); // ferramentas atualizadas (tecla U) vêm antes das do ISO
    let mut a = app::App::nova(ws);
    a.rodar();
    a.encerrar();
    ExitCode::SUCCESS
}
