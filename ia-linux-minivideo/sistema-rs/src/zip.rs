//! Leitura de arquivos zip (só "stored" e "deflate", sem zip64 nem criptografia), com
//! DEFLATE (RFC 1951) e CRC32 próprios: o Rust sem crates externos não traz descompressão.
//!
//! `extrair` recusa caminhos absolutos, ".." e links simbólicos antes de gravar qualquer coisa.

use std::fs;
use std::path::Path;

pub struct Entrada {
    pub nome: String,
    pub metodo: u16,
    pub crc: u32,
    pub comprimido: u64,
    pub tamanho: u64,
    pub atributos_externos: u32,
    pub deslocamento: u64,
    pub flags: u16,
}

impl Entrada {
    pub fn link(&self) -> bool {
        (self.atributos_externos >> 16) & 0o170000 == 0o120000
    }

    pub fn pasta(&self) -> bool {
        self.nome.ends_with('/')
    }
}

fn u16le(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn u32le(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*b.get(i)?, *b.get(i + 1)?, *b.get(i + 2)?, *b.get(i + 3)?]))
}

/// Diretório central do zip.
pub fn listar(dados: &[u8]) -> Result<Vec<Entrada>, String> {
    let ruim = || "zip inválido".to_string();
    // fim do diretório central: assinatura 0x06054b50 nos últimos 64 KiB + 22 bytes
    let ini = dados.len().saturating_sub(65557);
    let fim = (ini..dados.len().saturating_sub(21)).rev().find(|&i| u32le(dados, i) == Some(0x06054b50)).ok_or_else(ruim)?;
    let total = u16le(dados, fim + 10).ok_or_else(ruim)? as usize;
    let mut p = u32le(dados, fim + 16).ok_or_else(ruim)? as usize;
    let mut out = Vec::with_capacity(total);
    for _ in 0..total {
        if u32le(dados, p) != Some(0x02014b50) {
            return Err(ruim());
        }
        let n = u16le(dados, p + 28).ok_or_else(ruim)? as usize;
        let extra = u16le(dados, p + 30).ok_or_else(ruim)? as usize;
        let coment = u16le(dados, p + 32).ok_or_else(ruim)? as usize;
        let nome = dados.get(p + 46..p + 46 + n).ok_or_else(ruim)?;
        out.push(Entrada {
            nome: String::from_utf8_lossy(nome).into_owned(),
            flags: u16le(dados, p + 8).ok_or_else(ruim)?,
            metodo: u16le(dados, p + 10).ok_or_else(ruim)?,
            crc: u32le(dados, p + 16).ok_or_else(ruim)?,
            comprimido: u32le(dados, p + 20).ok_or_else(ruim)? as u64,
            tamanho: u32le(dados, p + 24).ok_or_else(ruim)? as u64,
            atributos_externos: u32le(dados, p + 38).ok_or_else(ruim)?,
            deslocamento: u32le(dados, p + 42).ok_or_else(ruim)? as u64,
        });
        p += 46 + n + extra + coment;
    }
    Ok(out)
}

/// Conteúdo descompactado de uma entrada (CRC conferido).
pub fn ler(dados: &[u8], e: &Entrada, limite: u64) -> Result<Vec<u8>, String> {
    let ruim = || format!("zip inválido: {}", e.nome);
    if e.flags & 1 != 0 {
        return Err(format!("zip criptografado: {}", e.nome));
    }
    if e.tamanho > limite {
        return Err(format!("{}: maior que o limite", e.nome));
    }
    let p = e.deslocamento as usize;
    if u32le(dados, p) != Some(0x04034b50) {
        return Err(ruim());
    }
    let n = u16le(dados, p + 26).ok_or_else(ruim)? as usize;
    let extra = u16le(dados, p + 28).ok_or_else(ruim)? as usize;
    let ini = p + 30 + n + extra;
    let bruto = dados.get(ini..ini + e.comprimido as usize).ok_or_else(ruim)?;
    let saida = match e.metodo {
        0 => bruto.to_vec(),
        8 => inflar(bruto, e.tamanho as usize)?,
        m => return Err(format!("{}: compressão {} não suportada", e.nome, m)),
    };
    if saida.len() as u64 != e.tamanho || crc32(&saida) != e.crc {
        return Err(format!("Bad CRC-32 for file '{}'", e.nome));
    }
    Ok(saida)
}

/// Recusa nomes inseguros; devolve o motivo.
pub fn conferir(entradas: &[Entrada]) -> Result<(), String> {
    for e in entradas {
        if e.nome.starts_with('/') || e.nome.split('/').any(|c| c == "..") {
            return Err(format!("zip com caminho inseguro: {}", e.nome));
        }
        if e.link() {
            return Err(format!("zip com link simbólico: {}", e.nome));
        }
    }
    Ok(())
}

/// Extrai tudo em `destino` (depois de `conferir`).
pub fn extrair(arquivo: &str, destino: &str) -> Result<(), String> {
    let dados = fs::read(arquivo).map_err(|e| format!("{}: {}", arquivo, e))?;
    let entradas = listar(&dados)?;
    conferir(&entradas)?;
    fs::create_dir_all(destino).map_err(|e| format!("{}: {}", destino, e))?;
    for e in &entradas {
        let alvo = Path::new(destino).join(e.nome.trim_start_matches("./"));
        if e.pasta() {
            fs::create_dir_all(&alvo).map_err(|x| format!("{}: {}", alvo.display(), x))?;
            continue;
        }
        if let Some(pai) = alvo.parent() {
            fs::create_dir_all(pai).map_err(|x| format!("{}: {}", pai.display(), x))?;
        }
        let conteudo = ler(&dados, e, 4 << 30)?;
        fs::write(&alvo, conteudo).map_err(|x| format!("{}: {}", alvo.display(), x))?;
    }
    Ok(())
}

// ---------------- CRC32 ----------------

pub fn crc32(dados: &[u8]) -> u32 {
    let mut tabela = [0u32; 256];
    for (i, t) in tabela.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut c = 0xFFFF_FFFFu32;
    for &b in dados {
        c = tabela[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

// ---------------- DEFLATE ----------------

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    fn ler(&mut self, k: u32) -> Result<u32, String> {
        while self.n < k {
            let b = *self.d.get(self.pos).ok_or("deflate truncado")?;
            self.pos += 1;
            self.buf |= (b as u64) << self.n;
            self.n += 8;
        }
        let v = (self.buf & ((1u64 << k) - 1)) as u32;
        self.buf >>= k;
        self.n -= k;
        Ok(v)
    }

    fn alinhar(&mut self) {
        let r = self.n % 8;
        self.buf >>= r;
        self.n -= r;
    }
}

/// Huffman canônico: contagem por comprimento e símbolos ordenados.
struct Huffman {
    contagem: [u16; 16],
    simbolos: Vec<u16>,
}

impl Huffman {
    fn novo(comprimentos: &[u8]) -> Result<Huffman, String> {
        let mut contagem = [0u16; 16];
        for &c in comprimentos {
            contagem[c as usize] += 1;
        }
        contagem[0] = 0;
        let mut offs = [0u16; 16];
        for i in 1..16 {
            offs[i] = offs[i - 1] + contagem[i - 1];
        }
        let mut simbolos = vec![0u16; comprimentos.len()];
        for (s, &c) in comprimentos.iter().enumerate() {
            if c != 0 {
                simbolos[offs[c as usize] as usize] = s as u16;
                offs[c as usize] += 1;
            }
        }
        Ok(Huffman { contagem, simbolos })
    }

    fn decodificar(&self, b: &mut Bits) -> Result<u16, String> {
        let (mut codigo, mut primeiro, mut indice) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            codigo |= b.ler(1)? as i32;
            let c = self.contagem[len] as i32;
            if codigo - c < primeiro {
                return self.simbolos.get((indice + (codigo - primeiro)) as usize).copied().ok_or_else(|| "deflate inválido".into());
            }
            indice += c;
            primeiro += c;
            primeiro <<= 1;
            codigo <<= 1;
        }
        Err("deflate: código inválido".into())
    }
}

const BASE_COMP: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const EXTRA_COMP: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const BASE_DIST: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
                              6145, 8193, 12289, 16385, 24577];
const EXTRA_DIST: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

pub fn inflar(d: &[u8], previsto: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(previsto);
    let mut b = Bits { d, pos: 0, buf: 0, n: 0 };
    loop {
        let ultimo = b.ler(1)?;
        match b.ler(2)? {
            0 => {
                b.alinhar();
                let len = b.ler(16)? as usize;
                let nlen = b.ler(16)? as usize;
                if len != (!nlen & 0xFFFF) {
                    return Err("deflate: bloco sem compressão inválido".into());
                }
                // os bits restantes já foram consumidos byte a byte
                for _ in 0..len {
                    out.push(b.ler(8)? as u8);
                }
            }
            1 => {
                let mut c = [0u8; 288];
                c[..144].fill(8);
                c[144..256].fill(9);
                c[256..280].fill(7);
                c[280..].fill(8);
                let lit = Huffman::novo(&c)?;
                let dist = Huffman::novo(&[5u8; 30])?;
                bloco(&mut b, &mut out, &lit, &dist)?;
            }
            2 => {
                let hlit = b.ler(5)? as usize + 257;
                let hdist = b.ler(5)? as usize + 1;
                let hclen = b.ler(4)? as usize + 4;
                const ORDEM: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cc = [0u8; 19];
                for &o in ORDEM.iter().take(hclen) {
                    cc[o] = b.ler(3)? as u8;
                }
                let hc = Huffman::novo(&cc)?;
                let mut comps = vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < hlit + hdist {
                    let s = hc.decodificar(&mut b)?;
                    let (val, rep) = match s {
                        0..=15 => (s as u8, 1),
                        16 => (*comps.get(i.wrapping_sub(1)).ok_or("deflate: repetição sem anterior")?, 3 + b.ler(2)? as usize),
                        17 => (0, 3 + b.ler(3)? as usize),
                        _ => (0, 11 + b.ler(7)? as usize),
                    };
                    if i + rep > comps.len() {
                        return Err("deflate: comprimentos demais".into());
                    }
                    comps[i..i + rep].fill(val);
                    i += rep;
                }
                let lit = Huffman::novo(&comps[..hlit])?;
                let dist = Huffman::novo(&comps[hlit..])?;
                bloco(&mut b, &mut out, &lit, &dist)?;
            }
            _ => return Err("deflate: tipo de bloco inválido".into()),
        }
        if ultimo == 1 {
            return Ok(out);
        }
    }
}

fn bloco(b: &mut Bits, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman) -> Result<(), String> {
    loop {
        let s = lit.decodificar(b)? as usize;
        if s < 256 {
            out.push(s as u8);
        } else if s == 256 {
            return Ok(());
        } else {
            let k = s - 257;
            if k >= 29 {
                return Err("deflate: comprimento inválido".into());
            }
            let len = BASE_COMP[k] as usize + b.ler(EXTRA_COMP[k] as u32)? as usize;
            let ds = dist.decodificar(b)? as usize;
            if ds >= 30 {
                return Err("deflate: distância inválida".into());
            }
            let d = BASE_DIST[ds] as usize + b.ler(EXTRA_DIST[ds] as u32)? as usize;
            if d > out.len() {
                return Err("deflate: distância antes do início".into());
            }
            let ini = out.len() - d;
            for j in 0..len {
                let c = out[ini + j];
                out.push(c);
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn crc_e_deflate_fixo() {
        assert_eq!(crc32(b"123456789"), 0xCBF43926);
        // zlib.compress(b"abcabcabcabc")[2:-4] (bloco com Huffman fixo e uma repetição)
        let d = [75, 76, 74, 78, 132, 33, 0];
        assert_eq!(inflar(&d, 12).unwrap(), b"abcabcabcabc");
        // bloco sem compressão
        let s = [0x01, 0x03, 0x00, 0xfc, 0xff, b'o', b'l', b'a'];
        assert_eq!(inflar(&s, 3).unwrap(), b"ola");
    }
}
