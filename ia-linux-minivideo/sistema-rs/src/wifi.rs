//! `minivideo-wifi`: procura redes e conecta (WPA2/WPA2-WPA3 com senha).
//!
//! A senha não é gravada: guarda-se só a PSK (PBKDF2-HMAC-SHA1, 4096 rodadas,
//! igual ao wpa_passphrase), com permissão 600, na partição de dados
//! (Ferramentas/_rede/wifi.conf). No boot, o S35wifi reconecta sozinho.
//! Redes só-WPA3 (SAE) precisam da senha em texto e não são cobertas aqui.
//! Exige root: no ISO, sair da interface (Q) e escolher [w].

use crate::comum::{self, Juntar};
use std::fs;
use std::io::{BufRead, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

pub const CONF_REL: &str = "Ferramentas/_rede/wifi.conf";

// ---------- SHA-1, HMAC e PBKDF2 (só para a PSK do WPA) ----------

pub fn sha1(dados: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut m = dados.to_vec();
    let bits = (dados.len() as u64).wrapping_mul(8);
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&bits.to_be_bytes());
    for bloco in m.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([bloco[4 * i], bloco[4 * i + 1], bloco[4 * i + 2], bloco[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

fn hmac_sha1(chave: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if chave.len() > 64 {
        k[..20].copy_from_slice(&sha1(chave));
    } else {
        k[..chave.len()].copy_from_slice(chave);
    }
    let mut interno: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    interno.extend_from_slice(msg);
    let mut externo: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    externo.extend_from_slice(&sha1(&interno));
    sha1(&externo)
}

pub fn pbkdf2_sha1(senha: &[u8], sal: &[u8], rodadas: u32, tamanho: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut bloco = 1u32;
    while out.len() < tamanho {
        let mut s = sal.to_vec();
        s.extend_from_slice(&bloco.to_be_bytes());
        let mut u = hmac_sha1(senha, &s);
        let mut t = u;
        for _ in 1..rodadas {
            u = hmac_sha1(senha, &u);
            for (x, y) in t.iter_mut().zip(u.iter()) {
                *x ^= y;
            }
        }
        out.extend_from_slice(&t);
        bloco += 1;
    }
    out.truncate(tamanho);
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

pub fn psk(ssid: &str, senha: &str) -> Result<String, String> {
    let n = senha.chars().count();
    if !(8..=63).contains(&n) {
        return Err("a senha WPA tem de 8 a 63 caracteres".into());
    }
    Ok(hex(&pbkdf2_sha1(senha.as_bytes(), ssid.as_bytes(), 4096, 32)))
}

// ---------- configuração e varredura ----------

pub fn interfaces(sys_net: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(sys_net).map(|it| {
        it.flatten().map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|i| std::path::Path::new(&format!("{}/{}/wireless", sys_net, i)).is_dir()).collect()
    }).unwrap_or_default();
    v.sort();
    v
}

fn aspas(ssid: &str) -> String {
    if ssid.contains(['"', '\n', '\r']) {
        hex(ssid.as_bytes()) // formato hex do wpa_supplicant: sem aspas
    } else {
        format!("\"{}\"", ssid)
    }
}

pub fn configuracao(ssid: &str, senha: Option<&str>) -> Result<String, String> {
    let mut rede = vec![format!("    ssid={}", aspas(ssid)), "    scan_ssid=1".to_string()];
    match senha {
        Some(s) if !s.is_empty() => rede.push(format!("    psk={}", psk(ssid, s)?)),
        _ => rede.push("    key_mgmt=NONE".into()),
    }
    Ok(format!("ctrl_interface=/run/wpa_supplicant\nupdate_config=0\n\nnetwork={{\n{}\n}}\n", rede.join("\n")))
}

/// Grava com permissão 600 (pasta 700) e troca atômica.
pub fn gravar(caminho: &str, texto: &str) -> std::io::Result<()> {
    if let Some(pai) = std::path::Path::new(caminho).parent() {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(pai)?;
    }
    let tmp = format!("{}.tmp", caminho);
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(texto.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, caminho)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rede {
    pub ssid: String,
    pub sinal: f64,
    pub seguranca: String,
}

/// Interpreta `iw dev <if> scan`: SSID, sinal (dBm) e segurança; junta repetidas pelo melhor sinal.
pub fn ler_varredura(saida: &str) -> Vec<Rede> {
    let mut redes: Vec<Rede> = Vec::new();
    let mut atual: Option<Rede> = None;
    let guardar = |redes: &mut Vec<Rede>, r: &Rede| {
        if r.ssid.is_empty() {
            return;
        }
        match redes.iter_mut().find(|x| x.ssid == r.ssid) {
            Some(x) => {
                if r.sinal > x.sinal {
                    *x = r.clone();
                }
            }
            None => redes.push(r.clone()),
        }
    };
    for linha in saida.lines() {
        if linha.starts_with("BSS ") {
            atual = Some(Rede { ssid: String::new(), sinal: -100.0, seguranca: "aberta".into() });
            continue;
        }
        let Some(a) = atual.as_mut() else { continue };
        let t = linha.trim();
        if let Some(r) = t.strip_prefix("signal:") {
            a.sinal = r.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(-100.0);
        } else if let Some(r) = t.strip_prefix("SSID:") {
            a.ssid = r.trim().to_string();
            let copia = a.clone();
            guardar(&mut redes, &copia);
        } else if t.starts_with("RSN:") {
            a.seguranca = "WPA2/WPA3".into();
            let copia = a.clone();
            if let Some(x) = redes.iter_mut().find(|x| x.ssid == copia.ssid && x.sinal == copia.sinal) {
                x.seguranca = copia.seguranca;
            }
        } else if t.starts_with("WPA:") && a.seguranca == "aberta" {
            a.seguranca = "WPA".into();
            let copia = a.clone();
            if let Some(x) = redes.iter_mut().find(|x| x.ssid == copia.ssid && x.sinal == copia.sinal) {
                x.seguranca = copia.seguranca;
            }
        }
    }
    redes.sort_by(|a, b| b.sinal.partial_cmp(&a.sinal).unwrap_or(std::cmp::Ordering::Equal));
    redes
}

fn varrer(iface: &str) -> Result<Vec<Rede>, String> {
    comum::rodar(&["ip", "link", "set", iface, "up"], 15.0, None, Juntar::Sim);
    let r = comum::rodar(&["iw", "dev", iface, "scan"], 30.0, None, Juntar::Sim);
    if r.codigo != Some(0) {
        let t = r.texto.trim();
        return Err(if t.is_empty() { "iw scan falhou".into() } else { t.to_string() });
    }
    Ok(ler_varredura(&r.texto))
}

fn conectar(iface: &str, conf: &str) -> bool {
    comum::rodar(&["pkill", "-f", &format!("wpa_supplicant.*-i *{}", iface)], 10.0, None, Juntar::Sim);
    comum::rodar(&["ip", "link", "set", iface, "up"], 15.0, None, Juntar::Sim);
    if comum::rodar(&["wpa_supplicant", "-B", "-i", iface, "-c", conf], 30.0, None, Juntar::Sim).codigo != Some(0) {
        return false;
    }
    let mut associou = false;
    for _ in 0..20 {
        // até 20 s para associar
        if comum::rodar(&["iw", "dev", iface, "link"], 10.0, None, Juntar::Sim).texto.contains("Connected to") {
            associou = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    associou && comum::rodar(&["udhcpc", "-i", iface, "-n", "-q", "-t", "10"], 120.0, None, Juntar::Sim).codigo == Some(0)
}

// ---------- senha sem eco (como getpass) ----------

#[repr(C)]
#[derive(Clone, Copy)]
struct Termios {
    c_iflag: u32,
    c_oflag: u32,
    c_cflag: u32,
    c_lflag: u32,
    c_line: u8,
    c_cc: [u8; 32],
    c_ispeed: u32,
    c_ospeed: u32,
}

extern "C" {
    fn tcgetattr(fd: i32, t: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, acao: i32, t: *const Termios) -> i32;
}

fn pedir_senha(pergunta: &str) -> Option<String> {
    use std::os::fd::AsRawFd;
    let tty = fs::OpenOptions::new().read(true).write(true).open("/dev/tty");
    let (mut leitor, mut escritor): (Box<dyn BufRead>, Box<dyn Write>, ) ;
    let fd;
    match tty {
        Ok(t) => {
            fd = t.as_raw_fd();
            let t2 = t.try_clone().ok()?;
            leitor = Box::new(std::io::BufReader::new(t));
            escritor = Box::new(t2);
        }
        Err(_) => {
            fd = 0;
            leitor = Box::new(std::io::BufReader::new(std::io::stdin()));
            escritor = Box::new(std::io::stderr());
        }
    }
    let _ = write!(escritor, "{}", pergunta);
    let _ = escritor.flush();
    let mut original: Termios = unsafe { std::mem::zeroed() };
    let tem_termios = unsafe { tcgetattr(fd, &mut original) } == 0;
    if tem_termios {
        let mut sem_eco = original;
        sem_eco.c_lflag &= !0o10; // ECHO
        unsafe { tcsetattr(fd, 2, &sem_eco) };
    }
    let mut linha = String::new();
    let lido = leitor.read_line(&mut linha);
    if tem_termios {
        unsafe { tcsetattr(fd, 2, &original) };
    }
    let _ = writeln!(escritor);
    match lido {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(linha.trim_end_matches(['\n', '\r']).to_string()),
    }
}

const USO: &str = "uso: minivideo-wifi [-h] [--workspace WORKSPACE] {redes,conectar,estado,reconectar,esquecer} ...";

pub fn main(args: Vec<String>) -> i32 {
    let mut ws: Option<String> = None;
    let mut cmd: Option<String> = None;
    let mut ssid: Option<String> = None;
    let mut aberta = false;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" => {
                println!("{}\n\nWi-Fi: procurar redes e conectar.\n\ncomandos:\n  \
                          redes        procura redes (root)\n  \
                          conectar     conecta e guarda a rede para os próximos boots (root): conectar SSID [--aberta]\n  \
                          estado       interfaces sem fio e conexão atual\n  \
                          reconectar   usa a rede guardada (chamado pelo S35wifi no boot)\n  \
                          esquecer     apaga a rede guardada", USO);
                return 0;
            }
            "--workspace" => {
                i += 1;
                ws = args.get(i).cloned();
                if ws.is_none() {
                    eprintln!("{}\nminivideo-wifi: erro: --workspace precisa de uma pasta", USO);
                    return 2;
                }
            }
            "--aberta" if cmd.as_deref() == Some("conectar") => aberta = true,
            _ if a.starts_with("--workspace=") => ws = Some(a["--workspace=".len()..].to_string()),
            _ if cmd.is_none() && ["redes", "conectar", "estado", "reconectar", "esquecer"].contains(&a) => {
                cmd = Some(a.to_string())
            }
            _ if cmd.as_deref() == Some("conectar") && ssid.is_none() && !a.starts_with('-') => ssid = Some(a.to_string()),
            _ => {
                eprintln!("{}\nminivideo-wifi: erro: argumento inválido: {}", USO, a);
                return 2;
            }
        }
        i += 1;
    }
    let Some(cmd) = cmd else {
        eprintln!("{}\nminivideo-wifi: erro: falta o comando", USO);
        return 2;
    };
    if cmd == "conectar" && ssid.is_none() {
        eprintln!("{}\nminivideo-wifi: erro: conectar precisa do SSID", USO);
        return 2;
    }
    let conf = format!("{}/{}", ws.unwrap_or_else(comum::raiz_padrao).trim_end_matches('/'), CONF_REL);
    let ifs = interfaces("/sys/class/net");
    let guardada = std::path::Path::new(&conf).exists();
    match cmd.as_str() {
        "estado" => {
            if ifs.is_empty() {
                println!("Nenhuma interface Wi-Fi (placa ausente ou sem driver/firmware). Veja: minivideo-diagnostico");
            }
            for i in &ifs {
                let r = comum::rodar(&["iw", "dev", i, "link"], 10.0, None, Juntar::Sim);
                println!("{}: {}", i, r.texto.trim());
            }
            println!("Rede guardada: {} ({})", if guardada { "sim" } else { "não" }, conf);
            return 0;
        }
        "esquecer" => {
            if guardada {
                let _ = fs::remove_file(&conf);
            }
            println!("Rede esquecida.");
            return 0;
        }
        _ => {}
    }
    if ifs.is_empty() {
        eprintln!("Nenhuma interface Wi-Fi encontrada.");
        return 1;
    }
    if !comum::eh_root() {
        eprintln!("Precisa de root: saia da interface (Q) e escolha [w].");
        return 2;
    }
    let iface = &ifs[0];
    match cmd.as_str() {
        "redes" => match varrer(iface) {
            Ok(redes) => {
                for r in redes {
                    println!("{:>6.0} dBm  {:<10} {}", r.sinal, r.seguranca, r.ssid);
                }
                0
            }
            Err(e) => {
                eprintln!("{}", e);
                1
            }
        },
        "reconectar" => {
            if !guardada {
                return 0;
            }
            if conectar(iface, &conf) { 0 } else { 1 }
        }
        _ => {
            let ssid = ssid.unwrap_or_default();
            let senha = if aberta { None } else { Some(pedir_senha(&format!("Senha de {}: ", ssid)).unwrap_or_default()) };
            let texto = match configuracao(&ssid, senha.as_deref()) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("recusado: {}", e);
                    return 2;
                }
            };
            if let Err(e) = gravar(&conf, &texto) {
                eprintln!("recusado: {}: {}", conf, e);
                return 2;
            }
            if conectar(iface, &conf) {
                println!("Conectado a {}. A rede fica guardada (sem a senha em texto) para os próximos boots.", ssid);
                0
            } else {
                eprintln!("Não conectou (senha errada, sinal fraco ou rede só-WPA3). 'minivideo-wifi estado' mostra detalhes.");
                1
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const VARREDURA: &str = "BSS 00:11:22:33:44:55(on wlan0)\n\tfreq: 2437\n\tsignal: -71.00 dBm\n\tSSID: Casa\n\tRSN:\t * Version: 1\n\
BSS 66:77:88:99:aa:bb(on wlan0)\n\tsignal: -48.00 dBm\n\tSSID: Casa\n\tRSN:\t * Version: 1\n\
BSS 00:00:00:00:00:01(on wlan0)\n\tsignal: -80.00 dBm\n\tSSID: Cafe Aberto\n\
BSS 00:00:00:00:00:02(on wlan0)\n\tsignal: -60.00 dBm\n\tSSID:\n";

    #[test]
    fn sha1_e_psk_conferem_com_os_vetores() {
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        // IEEE 802.11i, anexo H.4
        assert_eq!(psk("IEEE", "password").unwrap(), "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e");
        assert!(psk("x", "curta").is_err());
        assert!(psk("x", &"a".repeat(64)).is_err());
    }

    #[test]
    fn configuracao_nao_contem_a_senha() {
        let t = configuracao("Casa", Some("minha senha secreta")).unwrap();
        assert!(!t.contains("minha senha secreta") && t.contains("psk=") && t.contains("ssid=\"Casa\""));
        assert!(configuracao("Cafe", None).unwrap().contains("key_mgmt=NONE"));
        assert!(configuracao("Ca\"sa", Some("12345678")).unwrap().contains(&format!("ssid={}", hex(b"Ca\"sa"))));
        let d = std::env::temp_dir().join(format!("mv-wifi-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let c = d.join("rede/wifi.conf").to_string_lossy().into_owned();
        gravar(&c, &t).unwrap();
        gravar(&c, &t).unwrap(); // regrava por cima
        assert_eq!(fs::metadata(&c).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(d.join("rede")).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn varredura_ordena_por_sinal_e_junta_repetidas() {
        let r: Vec<(String, f64, String)> = ler_varredura(VARREDURA).into_iter().map(|r| (r.ssid, r.sinal, r.seguranca)).collect();
        assert_eq!(r, [("Casa".into(), -48.0, "WPA2/WPA3".into()), ("Cafe Aberto".into(), -80.0, "aberta".into())]);
    }

    #[test]
    fn interfaces_sem_fio() {
        let d = std::env::temp_dir().join(format!("mv-net-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("eth0")).unwrap();
        fs::create_dir_all(d.join("wlan0/wireless")).unwrap();
        assert_eq!(interfaces(&d.to_string_lossy()), ["wlan0"]);
    }
}
