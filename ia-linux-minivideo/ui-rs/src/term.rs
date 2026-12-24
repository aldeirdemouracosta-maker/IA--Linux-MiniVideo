//! Terminal sem bibliotecas: modo cbreak pelo termios da glibc, teclas (CSI/SS3) e uma tela
//! em memória que só reescreve as linhas que mudaram (como o curses).

use std::io::{self, Read, Write};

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

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Default)]
struct Winsize {
    row: u16,
    col: u16,
    x: u16,
    y: u16,
}

extern "C" {
    fn tcgetattr(fd: i32, t: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, acao: i32, t: *const Termios) -> i32;
    fn ioctl(fd: i32, req: u64, ...) -> i32;
    fn poll(fds: *mut PollFd, n: u64, espera_ms: i32) -> i32;
}

const TIOCGWINSZ: u64 = 0x5413;
const ISIG: u32 = 0o1;
const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const IXON: u32 = 0o2000;
const VTIME: usize = 5;
const VMIN: usize = 6;

/// Espera por dados na entrada padrão; `false` se o tempo acabou.
fn ha_dados(espera_ms: i32) -> bool {
    let mut p = PollFd { fd: 0, events: 1, revents: 0 };
    unsafe { poll(&mut p, 1, espera_ms) > 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tecla {
    Car(char),
    Enter,
    Esc,
    Tab,
    Apagar,
    Cima,
    Baixo,
    Esquerda,
    Direita,
    PgUp,
    PgDn,
    F1,
    Outra,
}

/// Cores do curses (0 preto ... 7 branco) e atributos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Attr {
    pub fg: Option<u8>,
    pub bg: Option<u8>,
    pub negrito: bool,
    pub inverso: bool,
}

impl Attr {
    pub fn negrito(mut self) -> Attr {
        self.negrito = true;
        self
    }

    fn sgr(&self) -> String {
        let mut s = String::from("\x1b[0");
        if self.negrito {
            s += ";1";
        }
        if self.inverso {
            s += ";7";
        }
        if let Some(f) = self.fg {
            s += &format!(";{}", 30 + f);
        }
        if let Some(b) = self.bg {
            s += &format!(";{}", 40 + b);
        }
        s + "m"
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Celula {
    c: char,
    a: Attr,
}

const VAZIA: Celula = Celula { c: ' ', a: Attr { fg: None, bg: None, negrito: false, inverso: false } };

pub struct Terminal {
    original: Option<Termios>,
    pub altura: usize,
    pub largura: usize,
    tela: Vec<Vec<Celula>>,
    mostrada: Vec<Option<Vec<Celula>>>,
    cursor: Option<(usize, usize)>,
    pendentes: Vec<u8>,
    ativo: bool,
}

impl Terminal {
    pub fn novo() -> Terminal {
        let mut t = Terminal { original: None, altura: 24, largura: 80, tela: Vec::new(), mostrada: Vec::new(),
                               cursor: None, pendentes: Vec::new(), ativo: false };
        t.entrar();
        t
    }

    fn tamanho() -> (usize, usize) {
        let mut w = Winsize::default();
        let ok = unsafe { ioctl(1, TIOCGWINSZ, &mut w as *mut Winsize) } == 0;
        let env = |k: &str, padrao: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(padrao);
        if ok && w.row > 0 && w.col > 0 {
            (w.row as usize, w.col as usize)
        } else {
            (env("LINES", 24), env("COLUMNS", 80))
        }
    }

    /// Modo da janela: cbreak sem eco, tela alternativa, teclado em modo aplicação, sem cursor.
    pub fn entrar(&mut self) {
        let mut t = Termios { c_iflag: 0, c_oflag: 0, c_cflag: 0, c_lflag: 0, c_line: 0, c_cc: [0; 32],
                              c_ispeed: 0, c_ospeed: 0 };
        if unsafe { tcgetattr(0, &mut t) } == 0 {
            if self.original.is_none() {
                self.original = Some(t);
            }
            let mut raw = t;
            raw.c_lflag &= !(ICANON | ECHO | ISIG);
            raw.c_iflag &= !IXON;
            raw.c_cc[VMIN] = 1;
            raw.c_cc[VTIME] = 0;
            unsafe { tcsetattr(0, 0, &raw) };
        }
        self.escrever("\x1b[?1049h\x1b[?1h\x1b=\x1b[?7l\x1b[?25l\x1b[2J");
        self.ativo = true;
        self.invalidar();
    }

    /// Volta o terminal ao normal (para um programa externo ou ao sair).
    pub fn sair(&mut self) {
        if !self.ativo {
            return;
        }
        self.escrever("\x1b[0m\x1b[?7h\x1b[?1l\x1b>\x1b[?25h\x1b[?1049l");
        if let Some(t) = self.original {
            unsafe { tcsetattr(0, 0, &t) };
        }
        self.ativo = false;
    }

    pub fn escrever(&self, s: &str) {
        let mut o = io::stdout().lock();
        let _ = o.write_all(s.as_bytes());
        let _ = o.flush();
    }

    /// Esquece o que está na tela real: o próximo `mostrar` reescreve tudo.
    pub fn invalidar(&mut self) {
        let (h, w) = Terminal::tamanho();
        self.altura = h;
        self.largura = w;
        self.tela = vec![vec![VAZIA; w]; h];
        self.mostrada = vec![None; h];
    }

    /// Confere o tamanho (janela redimensionada) e limpa a tela em memória.
    pub fn apagar(&mut self) {
        let (h, w) = Terminal::tamanho();
        if (h, w) != (self.altura, self.largura) {
            self.escrever("\x1b[2J");
            self.invalidar();
        }
        for l in self.tela.iter_mut() {
            l.iter_mut().for_each(|c| *c = VAZIA);
        }
    }

    /// Escreve `texto` na linha `y` a partir de `x`, completando com espaços até `largura`.
    pub fn por(&mut self, y: usize, x: usize, texto: &str, a: Attr, largura: usize) {
        if y >= self.altura || x >= self.largura {
            return;
        }
        // a última célula da tela fica sempre vazia (escrever nela faria o terminal rolar)
        let limite = self.largura - x - if y == self.altura - 1 { 1 } else { 0 };
        let n = largura.min(limite);
        let mut cs = texto.chars();
        for i in 0..n {
            let c = cs.next().unwrap_or(' ');
            let c = if c.is_control() { ' ' } else { c };
            self.tela[y][x + i] = Celula { c, a };
        }
    }

    pub fn cursor(&mut self, pos: Option<(usize, usize)>) {
        self.cursor = pos;
    }

    /// Manda para o terminal só as linhas que mudaram.
    pub fn mostrar(&mut self) {
        let mut s = String::new();
        for y in 0..self.altura {
            if self.mostrada[y].as_ref() == Some(&self.tela[y]) {
                continue;
            }
            s += &format!("\x1b[{};1H", y + 1);
            let mut atual: Option<Attr> = None;
            let fim = if y == self.altura - 1 { self.largura - 1 } else { self.largura };
            for c in &self.tela[y][..fim] {
                if atual != Some(c.a) {
                    s += &c.a.sgr();
                    atual = Some(c.a);
                }
                s.push(c.c);
            }
            s += "\x1b[0m";
            self.mostrada[y] = Some(self.tela[y].clone());
        }
        match self.cursor {
            Some((y, x)) => s += &format!("\x1b[{};{}H\x1b[?25h", y + 1, x + 1),
            None => s += "\x1b[?25l",
        }
        self.escrever(&s);
    }

    fn ler_bytes(&mut self, espera_ms: i32) {
        if !ha_dados(espera_ms) {
            return;
        }
        let mut buf = [0u8; 256];
        if let Ok(n) = io::stdin().read(&mut buf) {
            self.pendentes.extend_from_slice(&buf[..n]);
        }
    }

    /// Próxima tecla; `None` se nada chegou em `espera_ms` (-1 espera para sempre).
    pub fn tecla(&mut self, espera_ms: i32) -> Option<Tecla> {
        if self.pendentes.is_empty() {
            self.ler_bytes(espera_ms);
        }
        if self.pendentes.is_empty() {
            return None;
        }
        if self.pendentes[0] == 0x1b && self.pendentes.len() == 1 {
            self.ler_bytes(25); // Esc sozinho ou começo de uma sequência
        }
        let (t, n) = decodificar(&self.pendentes);
        self.pendentes.drain(..n.max(1));
        Some(t)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.sair();
    }
}

/// Uma tecla do início de `b` e quantos bytes ela usa.
pub fn decodificar(b: &[u8]) -> (Tecla, usize) {
    match b[0] {
        b'\r' | b'\n' => (Tecla::Enter, 1),
        b'\t' => (Tecla::Tab, 1),
        0x7f | 0x08 => (Tecla::Apagar, 1),
        0x03 => (Tecla::Car('q'), 1), // Ctrl-C sai como Q (o terminal está sem ISIG)
        0x1b => {
            if b.len() == 1 {
                return (Tecla::Esc, 1);
            }
            match b[1] {
                b'O' if b.len() >= 3 => {
                    let t = match b[2] {
                        b'A' => Tecla::Cima,
                        b'B' => Tecla::Baixo,
                        b'C' => Tecla::Direita,
                        b'D' => Tecla::Esquerda,
                        b'P' => Tecla::F1,
                        b'M' => Tecla::Enter,
                        _ => Tecla::Outra,
                    };
                    (t, 3)
                }
                b'[' => {
                    // CSI: parâmetros até o byte final (0x40..0x7e); o console Linux manda F1 como ESC [ [ A
                    if b.get(2) == Some(&b'[') {
                        let t = if b.get(3) == Some(&b'A') { Tecla::F1 } else { Tecla::Outra };
                        return (t, 4.min(b.len()));
                    }
                    let mut i = 2;
                    while i < b.len() && !(0x40..=0x7e).contains(&b[i]) {
                        i += 1;
                    }
                    if i >= b.len() {
                        return (Tecla::Outra, b.len());
                    }
                    let param = String::from_utf8_lossy(&b[2..i]).to_string();
                    let t = match (b[i], param.as_str()) {
                        (b'A', _) => Tecla::Cima,
                        (b'B', _) => Tecla::Baixo,
                        (b'C', _) => Tecla::Direita,
                        (b'D', _) => Tecla::Esquerda,
                        (b'~', "5") => Tecla::PgUp,
                        (b'~', "6") => Tecla::PgDn,
                        (b'~', "11") => Tecla::F1,
                        (b'P', _) => Tecla::F1,
                        _ => Tecla::Outra,
                    };
                    (t, i + 1)
                }
                _ => (Tecla::Esc, 1),
            }
        }
        c if c < 0x80 => (Tecla::Car(c as char), 1),
        c => {
            let n = if c >= 0xf0 { 4 } else if c >= 0xe0 { 3 } else { 2 };
            if b.len() < n {
                return (Tecla::Outra, b.len());
            }
            match std::str::from_utf8(&b[..n]).ok().and_then(|s| s.chars().next()) {
                Some(ch) => (Tecla::Car(ch), n),
                None => (Tecla::Outra, 1),
            }
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn teclas_csi_ss3_e_utf8() {
        assert_eq!(decodificar(b"\x1bOB"), (Tecla::Baixo, 3));
        assert_eq!(decodificar(b"\x1b[A"), (Tecla::Cima, 3));
        assert_eq!(decodificar(b"\x1b[6~x"), (Tecla::PgDn, 4));
        assert_eq!(decodificar(b"\x1bOP"), (Tecla::F1, 3));
        assert_eq!(decodificar(b"\x1b[[A"), (Tecla::F1, 4));
        assert_eq!(decodificar(b"\x1b"), (Tecla::Esc, 1));
        assert_eq!(decodificar("ção".as_bytes()), (Tecla::Car('ç'), 2));
        assert_eq!(decodificar(b"\r"), (Tecla::Enter, 1));
    }
}
