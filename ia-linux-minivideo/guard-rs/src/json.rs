//! JSON mínimo (só a biblioteca padrão): configuração, estado da política e saída da CLI.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum Valor {
    Nulo,
    Bool(bool),
    Num(f64),
    Texto(String),
    Lista(Vec<Valor>),
    /// Objeto com a ordem das chaves preservada (a ordem dos limites importa nos motivos).
    Obj(Vec<(String, Valor)>),
}

impl Valor {
    pub fn obj() -> Valor {
        Valor::Obj(Vec::new())
    }

    pub fn get(&self, chave: &str) -> Option<&Valor> {
        match self {
            Valor::Obj(pares) => pares.iter().find(|(k, _)| k == chave).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Insere ou substitui mantendo a posição de uma chave que já existe.
    pub fn set(&mut self, chave: &str, valor: Valor) {
        if let Valor::Obj(pares) = self {
            if let Some(p) = pares.iter_mut().find(|(k, _)| k == chave) {
                p.1 = valor;
            } else {
                pares.push((chave.to_string(), valor));
            }
        }
    }

    pub fn num(&self) -> Option<f64> {
        match self {
            Valor::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn texto(&self) -> Option<&str> {
        match self {
            Valor::Texto(s) => Some(s),
            _ => None,
        }
    }

    pub fn de_opcao(v: Option<f64>) -> Valor {
        v.map(Valor::Num).unwrap_or(Valor::Nulo)
    }

    pub fn textos<I: IntoIterator<Item = S>, S: Into<String>>(itens: I) -> Valor {
        Valor::Lista(itens.into_iter().map(|s| Valor::Texto(s.into())).collect())
    }

    pub fn escrever(&self) -> String {
        let mut s = String::new();
        self.escrever_em(&mut s, None, 0);
        s
    }

    pub fn escrever_bonito(&self) -> String {
        let mut s = String::new();
        self.escrever_em(&mut s, Some(2), 0);
        s
    }

    fn escrever_em(&self, s: &mut String, recuo: Option<usize>, nivel: usize) {
        let quebra = |s: &mut String, n: usize| {
            if let Some(r) = recuo {
                s.push('\n');
                s.push_str(&" ".repeat(r * n));
            }
        };
        let sep = if recuo.is_some() { ": " } else { ": " };
        match self {
            Valor::Nulo => s.push_str("null"),
            Valor::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
            Valor::Num(n) => escrever_num(s, *n),
            Valor::Texto(t) => escrever_texto(s, t),
            Valor::Lista(itens) => {
                if itens.is_empty() {
                    s.push_str("[]");
                    return;
                }
                s.push('[');
                for (i, v) in itens.iter().enumerate() {
                    if i > 0 {
                        s.push_str(if recuo.is_some() { "," } else { ", " });
                    }
                    quebra(s, nivel + 1);
                    v.escrever_em(s, recuo, nivel + 1);
                }
                quebra(s, nivel);
                s.push(']');
            }
            Valor::Obj(pares) => {
                if pares.is_empty() {
                    s.push_str("{}");
                    return;
                }
                s.push('{');
                for (i, (k, v)) in pares.iter().enumerate() {
                    if i > 0 {
                        s.push_str(if recuo.is_some() { "," } else { ", " });
                    }
                    quebra(s, nivel + 1);
                    escrever_texto(s, k);
                    s.push_str(sep);
                    v.escrever_em(s, recuo, nivel + 1);
                }
                quebra(s, nivel);
                s.push('}');
            }
        }
    }
}

fn escrever_num(s: &mut String, n: f64) {
    if !n.is_finite() {
        s.push_str("null");
    } else if n == n.trunc() && n.abs() < 1e15 {
        let _ = write!(s, "{}", n as i64);
    } else {
        let _ = write!(s, "{}", n);
    }
}

fn escrever_texto(s: &mut String, t: &str) {
    s.push('"');
    for c in t.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(s, "\\u{:04x}", c as u32);
            }
            c => s.push(c),
        }
    }
    s.push('"');
}

pub fn ler(texto: &str) -> Result<Valor, String> {
    let mut p = Leitor { b: texto.as_bytes(), i: 0 };
    p.espacos();
    let v = p.valor()?;
    p.espacos();
    if p.i != p.b.len() {
        return Err(format!("JSON: sobra texto na posição {}", p.i));
    }
    Ok(v)
}

struct Leitor<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Leitor<'a> {
    fn espacos(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn erro<T>(&self, msg: &str) -> Result<T, String> {
        Err(format!("JSON: {} na posição {}", msg, self.i))
    }

    fn literal(&mut self, palavra: &str, v: Valor) -> Result<Valor, String> {
        if self.b[self.i..].starts_with(palavra.as_bytes()) {
            self.i += palavra.len();
            Ok(v)
        } else {
            self.erro("valor inválido")
        }
    }

    fn valor(&mut self) -> Result<Valor, String> {
        if self.i >= self.b.len() {
            return self.erro("fim inesperado");
        }
        match self.b[self.i] {
            b'{' => self.objeto(),
            b'[' => self.lista(),
            b'"' => Ok(Valor::Texto(self.texto()?)),
            b't' => self.literal("true", Valor::Bool(true)),
            b'f' => self.literal("false", Valor::Bool(false)),
            b'n' => self.literal("null", Valor::Nulo),
            b'-' | b'0'..=b'9' => self.numero(),
            _ => self.erro("caractere inesperado"),
        }
    }

    fn objeto(&mut self) -> Result<Valor, String> {
        self.i += 1;
        let mut pares = Vec::new();
        self.espacos();
        if self.i < self.b.len() && self.b[self.i] == b'}' {
            self.i += 1;
            return Ok(Valor::Obj(pares));
        }
        loop {
            self.espacos();
            if self.i >= self.b.len() || self.b[self.i] != b'"' {
                return self.erro("esperava chave entre aspas");
            }
            let k = self.texto()?;
            self.espacos();
            if self.i >= self.b.len() || self.b[self.i] != b':' {
                return self.erro("esperava ':'");
            }
            self.i += 1;
            self.espacos();
            let v = self.valor()?;
            match pares.iter_mut().find(|(chave, _): &&mut (String, Valor)| *chave == k) {
                Some(p) => p.1 = v,
                None => pares.push((k, v)),
            }
            self.espacos();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Valor::Obj(pares));
                }
                _ => return self.erro("esperava ',' ou '}'"),
            }
        }
    }

    fn lista(&mut self) -> Result<Valor, String> {
        self.i += 1;
        let mut itens = Vec::new();
        self.espacos();
        if self.i < self.b.len() && self.b[self.i] == b']' {
            self.i += 1;
            return Ok(Valor::Lista(itens));
        }
        loop {
            self.espacos();
            itens.push(self.valor()?);
            self.espacos();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Valor::Lista(itens));
                }
                _ => return self.erro("esperava ',' ou ']'"),
            }
        }
    }

    fn texto(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut bytes = Vec::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(bytes).or_else(|_| self.erro("UTF-8 inválido")),
                b'\\' => {
                    let e = *self.b.get(self.i).ok_or("JSON: escape incompleto")?;
                    self.i += 1;
                    match e {
                        b'"' => bytes.push(b'"'),
                        b'\\' => bytes.push(b'\\'),
                        b'/' => bytes.push(b'/'),
                        b'b' => bytes.push(8),
                        b'f' => bytes.push(12),
                        b'n' => bytes.push(b'\n'),
                        b'r' => bytes.push(b'\r'),
                        b't' => bytes.push(b'\t'),
                        b'u' => {
                            let mut cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp) && self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let baixo = self.hex4()?;
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (baixo.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            let mut buf = [0u8; 4];
                            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return self.erro("escape inválido"),
                    }
                }
                c => bytes.push(c),
            }
        }
        self.erro("texto sem fim")
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let fim = self.i + 4;
        let h = self.b.get(self.i..fim).ok_or("JSON: \\u incompleto")?;
        let s = std::str::from_utf8(h).map_err(|_| "JSON: \\u inválido".to_string())?;
        self.i = fim;
        u32::from_str_radix(s, 16).map_err(|_| "JSON: \\u inválido".to_string())
    }

    fn numero(&mut self) -> Result<Valor, String> {
        let ini = self.i;
        while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[ini..self.i]).unwrap_or("");
        s.parse::<f64>().map(Valor::Num).or_else(|_| self.erro("número inválido"))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta_preserva_ordem_e_acentos() {
        let v = ler(r#"{"b": 1, "a": [true, null, "ão \"x\" \u00e9"], "c": {"d": -2.5e1}}"#).unwrap();
        assert_eq!(v.get("a").unwrap(), &Valor::Lista(vec![Valor::Bool(true), Valor::Nulo, Valor::Texto("ão \"x\" é".into())]));
        assert_eq!(v.get("c").unwrap().get("d").unwrap().num(), Some(-25.0));
        let s = v.escrever();
        assert!(s.starts_with("{\"b\": 1, \"a\""));
        assert_eq!(ler(&s).unwrap(), v);
        assert_eq!(ler(&v.escrever_bonito()).unwrap(), v);
    }

    #[test]
    fn recusa_json_quebrado() {
        assert!(ler("{\"a\": }").is_err());
        assert!(ler("[1, 2").is_err());
        assert!(ler("{} lixo").is_err());
    }
}
