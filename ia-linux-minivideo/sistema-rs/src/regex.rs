//! Expressões regulares pequenas (subconjunto do `re` do Python), sem crates.
//!
//! Suporta: literais, `.`, classes `[...]`/`[^...]` com intervalos, `\d \w \s \D \W \S \b \B`,
//! `^ $`, grupos `( )` e `(?: )`, alternância `|`, quantificadores `* + ? {n} {n,} {n,m}`
//! (gulosos ou preguiçosos com `?`). Casamento por retrocesso, sobre caracteres Unicode;
//! `\w` e `\d` seguem o Python 3 (letras e dígitos Unicode). Feito para textos curtos
//! (pedidos e roteiros), não para logs grandes.

#[derive(Debug, Clone)]
enum Item {
    Char(char),
    Faixa(char, char),
    Digito(bool),
    Palavra(bool),
    Espaco(bool),
}

#[derive(Debug, Clone)]
enum No {
    Char(char),
    Qualquer,
    Classe(Vec<Item>, bool),
    Inicio,
    Fim,
    Fronteira(bool),
    Grupo(Vec<Vec<No>>, Option<usize>),
    Repetir(Box<No>, usize, usize, bool),
}

#[derive(Debug, Clone)]
pub struct Regex {
    nos: Vec<No>,
    grupos: usize,
}

pub type Grupos = Vec<Option<(usize, usize)>>;

/// Um casamento: posições em caracteres e o texto de cada grupo.
#[derive(Debug, Clone, PartialEq)]
pub struct Casamento {
    pub inicio: usize,
    pub fim: usize,
    pub grupos: Vec<Option<String>>,
    pub texto: String,
}

impl Casamento {
    pub fn grupo(&self, i: usize) -> Option<&str> {
        if i == 0 {
            Some(&self.texto)
        } else {
            self.grupos.get(i - 1).and_then(|g| g.as_deref())
        }
    }
}

fn eh_palavra(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn eh_digito(c: char) -> bool {
    c.is_numeric() && c.to_digit(10).is_some() || c.is_ascii_digit()
}

impl Item {
    fn casa(&self, c: char) -> bool {
        match *self {
            Item::Char(x) => x == c,
            Item::Faixa(a, b) => a <= c && c <= b,
            Item::Digito(s) => eh_digito(c) == s,
            Item::Palavra(s) => eh_palavra(c) == s,
            Item::Espaco(s) => c.is_whitespace() == s,
        }
    }
}

struct Leitor<'a> {
    p: &'a [char],
    i: usize,
    grupos: usize,
}

impl<'a> Leitor<'a> {
    fn alternativas(&mut self) -> Result<Vec<Vec<No>>, String> {
        let mut alts = vec![self.sequencia()?];
        while self.p.get(self.i) == Some(&'|') {
            self.i += 1;
            alts.push(self.sequencia()?);
        }
        Ok(alts)
    }

    fn sequencia(&mut self) -> Result<Vec<No>, String> {
        let mut seq = Vec::new();
        while let Some(&c) = self.p.get(self.i) {
            if c == '|' || c == ')' {
                break;
            }
            let atomo = self.atomo()?;
            let atomo = self.quantificador(atomo)?;
            seq.push(atomo);
        }
        Ok(seq)
    }

    fn numero(&mut self) -> Option<usize> {
        let ini = self.i;
        while self.p.get(self.i).map_or(false, |c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.p[ini..self.i].iter().collect::<String>().parse().ok()
    }

    fn quantificador(&mut self, atomo: No) -> Result<No, String> {
        let (min, max) = match self.p.get(self.i) {
            Some('*') => (0, usize::MAX),
            Some('+') => (1, usize::MAX),
            Some('?') => (0, 1),
            Some('{') => {
                let volta = self.i;
                self.i += 1;
                let min = self.numero();
                let max = if self.p.get(self.i) == Some(&',') {
                    self.i += 1;
                    self.numero().unwrap_or(usize::MAX)
                } else {
                    min.unwrap_or(0)
                };
                if min.is_none() || self.p.get(self.i) != Some(&'}') {
                    self.i = volta; // como no Python: '{' sem forma de quantificador é literal
                    return Ok(atomo);
                }
                (min.unwrap_or(0), max)
            }
            _ => return Ok(atomo),
        };
        if matches!(atomo, No::Inicio | No::Fim | No::Fronteira(_)) {
            return Err("quantificador sobre âncora".into());
        }
        self.i += 1;
        let guloso = if self.p.get(self.i) == Some(&'?') {
            self.i += 1;
            false
        } else {
            true
        };
        Ok(No::Repetir(Box::new(atomo), min, max, guloso))
    }

    fn escape(&mut self) -> Result<Item, String> {
        let c = *self.p.get(self.i).ok_or("barra no fim do padrão")?;
        self.i += 1;
        Ok(match c {
            'd' => Item::Digito(true),
            'D' => Item::Digito(false),
            'w' => Item::Palavra(true),
            'W' => Item::Palavra(false),
            's' => Item::Espaco(true),
            'S' => Item::Espaco(false),
            'n' => Item::Char('\n'),
            't' => Item::Char('\t'),
            'r' => Item::Char('\r'),
            x if x.is_alphanumeric() => return Err(format!("escape não suportado: \\{}", x)),
            x => Item::Char(x),
        })
    }

    fn atomo(&mut self) -> Result<No, String> {
        let c = self.p[self.i];
        self.i += 1;
        Ok(match c {
            '.' => No::Qualquer,
            '^' => No::Inicio,
            '$' => No::Fim,
            '(' => {
                let indice = if self.p[self.i..].starts_with(&['?', ':']) {
                    self.i += 2;
                    None
                } else if self.p.get(self.i) == Some(&'?') {
                    return Err("grupo especial não suportado".into());
                } else {
                    self.grupos += 1;
                    Some(self.grupos - 1)
                };
                let alts = self.alternativas()?;
                if self.p.get(self.i) != Some(&')') {
                    return Err("parêntese sem fechar".into());
                }
                self.i += 1;
                No::Grupo(alts, indice)
            }
            '[' => {
                let negada = self.p.get(self.i) == Some(&'^');
                if negada {
                    self.i += 1;
                }
                let mut itens = Vec::new();
                let mut primeiro = true;
                loop {
                    let c = *self.p.get(self.i).ok_or("colchete sem fechar")?;
                    if c == ']' && !primeiro {
                        self.i += 1;
                        break;
                    }
                    primeiro = false;
                    self.i += 1;
                    let item = if c == '\\' { self.escape()? } else { Item::Char(c) };
                    if let Item::Char(a) = item {
                        if self.p.get(self.i) == Some(&'-') && self.p.get(self.i + 1).map_or(false, |x| *x != ']') {
                            self.i += 1;
                            let mut b = self.p[self.i];
                            self.i += 1;
                            if b == '\\' {
                                b = match self.escape()? {
                                    Item::Char(x) => x,
                                    _ => return Err("intervalo inválido".into()),
                                };
                            }
                            itens.push(Item::Faixa(a, b));
                            continue;
                        }
                    }
                    itens.push(item);
                }
                No::Classe(itens, negada)
            }
            '\\' => match self.p.get(self.i) {
                Some('b') => {
                    self.i += 1;
                    No::Fronteira(true)
                }
                Some('B') => {
                    self.i += 1;
                    No::Fronteira(false)
                }
                _ => match self.escape()? {
                    Item::Char(x) => No::Char(x),
                    item => No::Classe(vec![item], false),
                },
            },
            '*' | '+' | '?' => return Err("quantificador sem nada antes".into()),
            x => No::Char(x),
        })
    }
}

struct Busca<'a> {
    t: &'a [char],
}

type Cont<'k> = &'k mut dyn FnMut(usize, &mut Grupos) -> bool;

impl<'a> Busca<'a> {
    fn um(&self, n: &No, i: usize) -> bool {
        let Some(&c) = self.t.get(i) else { return false };
        match n {
            No::Char(x) => *x == c,
            No::Qualquer => c != '\n',
            No::Classe(itens, negada) => itens.iter().any(|it| it.casa(c)) != *negada,
            _ => false,
        }
    }

    fn sequencia(&self, nos: &[No], i: usize, g: &mut Grupos, k: Cont) -> bool {
        match nos.split_first() {
            None => k(i, g),
            Some((n, resto)) => self.no(n, i, g, &mut |j, g| self.sequencia(resto, j, g, k)),
        }
    }

    fn no(&self, n: &No, i: usize, g: &mut Grupos, k: Cont) -> bool {
        match n {
            No::Char(_) | No::Qualquer | No::Classe(..) => self.um(n, i) && k(i + 1, g),
            No::Inicio => i == 0 && k(i, g),
            No::Fim => (i == self.t.len() || (i + 1 == self.t.len() && self.t[i] == '\n')) && k(i, g),
            No::Fronteira(sim) => {
                let antes = i > 0 && eh_palavra(self.t[i - 1]);
                let depois = i < self.t.len() && eh_palavra(self.t[i]);
                ((antes != depois) == *sim) && k(i, g)
            }
            No::Grupo(alts, indice) => {
                for alt in alts {
                    let salvo = g.clone();
                    let ok = self.sequencia(alt, i, g, &mut |j, g| match indice {
                        Some(x) => {
                            let antigo = g[*x];
                            g[*x] = Some((i, j));
                            if k(j, g) {
                                true
                            } else {
                                g[*x] = antigo;
                                false
                            }
                        }
                        None => k(j, g),
                    });
                    if ok {
                        return true;
                    }
                    *g = salvo;
                }
                false
            }
            No::Repetir(sub, min, max, guloso) => self.repetir(sub, *min, *max, *guloso, 0, i, g, k),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn repetir(&self, sub: &No, min: usize, max: usize, guloso: bool, feitas: usize, i: usize, g: &mut Grupos, k: Cont) -> bool {
        // atalho para átomos de um caractere: conta direto, sem recursão por caractere
        if matches!(sub, No::Char(_) | No::Qualquer | No::Classe(..)) {
            let mut n = 0;
            while n < max && self.um(sub, i + n) {
                n += 1;
            }
            if n < min {
                return false;
            }
            if guloso {
                (min..=n).rev().any(|m| k(i + m, g))
            } else {
                (min..=n).any(|m| k(i + m, g))
            }
        } else {
            let mais = |g: &mut Grupos, k: Cont| -> bool {
                feitas < max
                    && self.no(sub, i, g, &mut |j, g| {
                        (j != i || feitas < min) && self.repetir(sub, min, max, guloso, feitas + 1, j, g, k)
                    })
            };
            if feitas < min {
                mais(g, k)
            } else if guloso {
                mais(g, k) || k(i, g)
            } else {
                k(i, g) || mais(g, k)
            }
        }
    }
}

impl Regex {
    pub fn new(padrao: &str) -> Result<Regex, String> {
        let p: Vec<char> = padrao.chars().collect();
        let mut l = Leitor { p: &p, i: 0, grupos: 0 };
        let alts = l.alternativas()?;
        if l.i != p.len() {
            return Err(format!("padrão inválido perto da posição {}", l.i));
        }
        Ok(Regex { nos: vec![No::Grupo(alts, None)], grupos: l.grupos })
    }

    /// Como `Regex::new`, para padrões fixos do programa (erro é bug).
    pub fn de(padrao: &str) -> Regex {
        Regex::new(padrao).unwrap_or_else(|e| panic!("regex {:?}: {}", padrao, e))
    }

    fn em(&self, t: &[char], ini: usize, ancorado: bool) -> Option<Casamento> {
        let busca = Busca { t };
        for s in ini..=t.len() {
            let mut trab: Grupos = vec![None; self.grupos];
            let mut g: Grupos = Vec::new();
            let mut fim = None;
            if busca.sequencia(&self.nos, s, &mut trab, &mut |j, gg| {
                fim = Some(j);
                g = gg.clone();
                true
            }) {
                let f = fim.unwrap_or(s);
                let txt = |a: usize, b: usize| t[a..b].iter().collect::<String>();
                return Some(Casamento { inicio: s, fim: f, texto: txt(s, f),
                                        grupos: g.iter().map(|x| x.map(|(a, b)| txt(a, b))).collect() });
            }
            if ancorado {
                break;
            }
        }
        None
    }

    /// `re.search`
    pub fn buscar(&self, texto: &str) -> Option<Casamento> {
        let t: Vec<char> = texto.chars().collect();
        self.em(&t, 0, false)
    }

    /// `re.match` (só no início)
    pub fn no_inicio(&self, texto: &str) -> Option<Casamento> {
        let t: Vec<char> = texto.chars().collect();
        self.em(&t, 0, true)
    }

    pub fn casa(&self, texto: &str) -> bool {
        self.buscar(texto).is_some()
    }

    /// `re.finditer`
    pub fn todos(&self, texto: &str) -> Vec<Casamento> {
        let t: Vec<char> = texto.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i <= t.len() {
            let Some(m) = self.em(&t, i, false) else { break };
            i = if m.fim > m.inicio { m.fim } else { m.fim + 1 };
            out.push(m);
        }
        out
    }

    /// `re.findall`: o grupo 1 quando há grupos (como no Python com um grupo só), senão o casamento.
    pub fn achar_todos(&self, texto: &str) -> Vec<String> {
        self.todos(texto).into_iter()
            .map(|m| if self.grupos > 0 { m.grupos[0].clone().unwrap_or_default() } else { m.texto })
            .collect()
    }

    /// `re.sub` com texto fixo (sem referências a grupos).
    pub fn trocar(&self, texto: &str, por: &str) -> String {
        let t: Vec<char> = texto.chars().collect();
        let mut out = String::new();
        let mut ult = 0;
        for m in self.todos(texto) {
            out.extend(&t[ult..m.inicio]);
            out.push_str(por);
            ult = m.fim;
        }
        out.extend(&t[ult..]);
        out
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn g1(p: &str, t: &str) -> Option<String> {
        Regex::de(p).buscar(t).and_then(|m| m.grupos[0].clone())
    }

    #[test]
    fn basicos() {
        assert!(Regex::de(r"\bcort|trecho").casa("corte isso"));
        assert!(!Regex::de(r"\bcort").casa("recorte"));
        assert!(Regex::de(r"limp\w* (o )?audio").casa("limpe audio"));
        assert!(Regex::de(r"limp\w* (o )?audio").casa("limpar o audio"));
        assert!(Regex::de(r"\bcenas?\b").casa("as cenas."));
        assert!(!Regex::de(r"\bcenas?\b").casa("cenario"));
        assert!(Regex::de(r"slow ?motion|60 ?fps").casa("em 60fps"));
        assert_eq!(g1(r"\b(\d{3,4})p\b", "para 1080p já"), Some("1080".into()));
        assert_eq!(g1(r"\b(\d{3,4})p\b", "para 10800p"), None);
        assert!(Regex::de(r"\b(gere|gerar|crie|criar)\b.*\bvideo").casa("crie um video"));
        assert!(!Regex::de(r"\b(gere|gerar|crie|criar)\b.*\bvideo").casa("criei um video"));
    }

    #[test]
    fn tempos_e_findall() {
        let tempo = r"(\d{1,2}:\d{2}(?::\d{2})?(?:\.\d+)?)";
        let r = Regex::de(&format!(r"{}\s*(?:ate|a|-|–)\s*{}", tempo, tempo));
        let m = r.buscar("corte 00:00:15 ate 00:00:30.5 agora").unwrap();
        assert_eq!((m.grupo(1), m.grupo(2)), (Some("00:00:15"), Some("00:00:30.5")));
        assert!(r.buscar("1:02–1:05").is_some());
        let alvos = Regex::de(r"\bremov\w* (?:a|o|as|os|essa|esse|essas|esses) (\w+)").achar_todos("remova os silencios e remova o carro");
        assert_eq!(alvos, ["silencios", "carro"]);
        assert!(Regex::de("silencio|pausa").no_inicio("silencios").is_some());
        assert!(Regex::de("silencio|pausa").no_inicio("os silencios").is_none());
    }

    #[test]
    fn classes_quantificadores_e_ancoras() {
        assert!(Regex::de(r"^[A-Za-z0-9._-]{1,128}$").casa("job-1.a_b"));
        assert!(!Regex::de(r"^[A-Za-z0-9._-]{1,128}$").casa("job 1"));
        assert!(Regex::de(r"^[^/]+$").casa("abc") && !Regex::de(r"^[^/]+$").casa("a/b"));
        assert_eq!(Regex::de(r"a.*?b").buscar("aXbYb").unwrap().texto, "aXb");
        assert_eq!(Regex::de(r"a.*b").buscar("aXbYb").unwrap().texto, "aXbYb");
        assert_eq!(Regex::de(r"(ab)+").buscar("xababy").unwrap().texto, "abab");
        assert_eq!(Regex::de(r"\s+").trocar("a  b \t c", " "), "a b c");
        assert!(Regex::de(r"x{2}").casa("axxb") && !Regex::de(r"x{2}").casa("axb"));
        assert!(Regex::de(r"\w+").casa("ação"));
        assert!(Regex::new("(abc").is_err() && Regex::new("*a").is_err());
    }
}
