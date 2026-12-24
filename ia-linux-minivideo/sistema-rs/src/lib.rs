//! Ferramentas de sistema do IA-Linux MiniVideo (só a biblioteca padrão do Rust).
//!
//! - `minivideo-audit`: auditoria somente leitura da máquina.
//! - `minivideo-diagnostico`: relatório do hardware real (com testes curtos de GPU e VA-API).
//! - `minivideo-preparar-disco`: cria a partição de dados MV_DADOS (com as proteções).
//! - `minivideo-wifi`: procura redes e conecta, sem gravar a senha.
//! - `minivideo-modelos`: catálogo, inventário, verificação, recomendação e download pedido.

pub mod agentes;
pub mod atualizar;
pub mod agentes_cli;
pub mod audit;
pub mod comum;
pub mod diagnostico;
pub mod disco;
pub mod dispositivos;
pub mod especialistas;
pub mod esquema;
pub mod executor;
#[allow(dead_code)]
pub mod json;
pub mod modelos;
pub mod prompts;
pub mod rede;
pub mod regex;
pub mod sha256;
pub mod wifi;
pub mod zip;
