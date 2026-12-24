//! Validador de JSON Schema (o mesmo subconjunto do draft 2020-12 da versão Python).
//!
//! Suporta: type, properties, required, additionalProperties (bool), enum, const, minimum,
//! maximum, minLength, maxLength, pattern, items, minItems, maxItems, anyOf e $ref local
//! ("#/$defs/..."). Palavra-chave fora disso é recusada ao carregar o schema, para não
//! haver validação "silenciosamente frouxa". Os schemas dos papéis vêm embutidos.

use crate::json::{self, Valor};
use crate::regex::Regex;

pub const NOMES: [&str; 5] = ["diretor", "editor", "fiscal", "continuista", "job"];

pub fn texto(nome: &str) -> Option<&'static str> {
    Some(match nome {
        "diretor" => include_str!("../dados/schemas/diretor.schema.json"),
        "editor" => include_str!("../dados/schemas/editor.schema.json"),
        "fiscal" => include_str!("../dados/schemas/fiscal.schema.json"),
        "continuista" => include_str!("../dados/schemas/continuista.schema.json"),
        "job" => include_str!("../dados/schemas/job.schema.json"),
        // assistente de prompts
        "conversa" => include_str!("../dados/schemas/conversa.schema.json"),
        "prompt" => include_str!("../dados/schemas/prompt.schema.json"),
        "refino" => include_str!("../dados/schemas/refino.schema.json"),
        _ => return None,
    })
}

const SUPORTADAS: [&str; 22] = ["$schema", "$id", "$defs", "$ref", "title", "description", "type", "properties", "required",
                                "additionalProperties", "enum", "const", "minimum", "maximum", "minLength", "maxLength",
                                "pattern", "items", "minItems", "maxItems", "anyOf", "default"];

/// JSON não obedece ao schema: cada caminho e motivo.
#[derive(Debug, Clone, PartialEq)]
pub struct ErroDeSchema(pub Vec<String>);

impl std::fmt::Display for ErroDeSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let n = self.0.len().min(8);
        write!(f, "{}{}", self.0[..n].join("; "), if self.0.len() > 8 { " …" } else { "" })
    }
}

/// `repr()` do Python para valores JSON (mensagens iguais às da versão Python).
pub fn repr(v: &Valor) -> String {
    match v {
        Valor::Nulo => "None".into(),
        Valor::Bool(b) => if *b { "True".into() } else { "False".into() },
        Valor::Num(x) => crate::agentes::num(*x),
        Valor::Texto(t) => {
            if t.contains('\'') && !t.contains('"') {
                format!("\"{}\"", t.replace('\\', "\\\\"))
            } else {
                format!("'{}'", t.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n"))
            }
        }
        Valor::Lista(l) => format!("[{}]", l.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Valor::Obj(o) => format!("{{{}}}", o.iter().map(|(k, v)| format!("{}: {}", repr(&Valor::Texto(k.clone())), repr(v)))
            .collect::<Vec<_>>().join(", ")),
    }
}

fn nome_do_tipo(v: &Valor) -> &'static str {
    match v {
        Valor::Nulo => "NoneType",
        Valor::Bool(_) => "bool",
        Valor::Num(x) => if x.fract() == 0.0 { "int" } else { "float" },
        Valor::Texto(_) => "str",
        Valor::Lista(_) => "list",
        Valor::Obj(_) => "dict",
    }
}

fn conferir_palavras(s: &Valor, caminho: &str) -> Result<(), String> {
    let Valor::Obj(pares) = s else { return Ok(()) };
    let mut desconhecidas: Vec<&str> = pares.iter().map(|(k, _)| k.as_str()).filter(|k| !SUPORTADAS.contains(k)).collect();
    if !desconhecidas.is_empty() {
        desconhecidas.sort();
        return Err(format!("schema usa palavras-chave não suportadas em {}: {:?}", caminho, desconhecidas));
    }
    for (k, v) in pares {
        match (k.as_str(), v) {
            ("properties" | "$defs", Valor::Obj(subs)) => {
                for (n, sub) in subs {
                    conferir_palavras(sub, &format!("{}/{}/{}", caminho, k, n))?;
                }
            }
            ("items", _) => conferir_palavras(v, &format!("{}/items", caminho))?,
            ("anyOf", Valor::Lista(l)) => {
                for (i, sub) in l.iter().enumerate() {
                    conferir_palavras(sub, &format!("{}/anyOf/{}", caminho, i))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn carregar(nome: &str) -> Result<Valor, String> {
    let t = texto(nome).ok_or_else(|| format!("schema desconhecido: {}", nome))?;
    let s = json::ler(t)?;
    conferir_palavras(&s, "#")?;
    Ok(s)
}

fn tipo_ok(v: &Valor, tipo: &str) -> bool {
    match (tipo, v) {
        ("object", Valor::Obj(_)) | ("array", Valor::Lista(_)) | ("string", Valor::Texto(_)) | ("boolean", Valor::Bool(_))
        | ("null", Valor::Nulo) | ("number", Valor::Num(_)) => true,
        ("integer", Valor::Num(x)) => x.fract() == 0.0,
        _ => false,
    }
}

fn num_de(s: &Valor, k: &str) -> Option<f64> {
    s.get(k).and_then(Valor::num)
}

fn validar_em(v: &Valor, schema: &Valor, raiz: &Valor, caminho: &str, erros: &mut Vec<String>) {
    let mut schema = schema;
    if let Some(r) = schema.get("$ref").and_then(Valor::texto) {
        let Some(nome) = r.strip_prefix("#/$defs/") else {
            erros.push(format!("{}: $ref não suportado {}", caminho, r));
            return;
        };
        match raiz.get("$defs").and_then(|d| d.get(nome)) {
            Some(s) => schema = s,
            None => {
                erros.push(format!("{}: $ref não suportado {}", caminho, r));
                return;
            }
        }
    }
    if let Some(Valor::Lista(alts)) = schema.get("anyOf") {
        let algum = alts.iter().any(|sub| {
            let mut tmp = Vec::new();
            validar_em(v, sub, raiz, caminho, &mut tmp);
            tmp.is_empty()
        });
        if !algum {
            erros.push(format!("{}: não corresponde a nenhuma alternativa permitida", caminho));
            return;
        }
    }
    if let Some(tipo) = schema.get("type") {
        let tipos: Vec<&str> = match tipo {
            Valor::Texto(t) => vec![t.as_str()],
            Valor::Lista(l) => l.iter().filter_map(Valor::texto).collect(),
            _ => vec![],
        };
        if !tipos.iter().any(|t| tipo_ok(v, t)) {
            let esperado = match tipo {
                Valor::Texto(t) => t.clone(),
                outro => repr(outro),
            };
            erros.push(format!("{}: tipo {}, esperado {}", caminho, nome_do_tipo(v), esperado));
            return;
        }
    }
    if let Some(c) = schema.get("const") {
        if v != c {
            erros.push(format!("{}: deve ser {}", caminho, repr(c)));
        }
    }
    if let Some(Valor::Lista(en)) = schema.get("enum") {
        if !en.contains(v) {
            erros.push(format!("{}: {} fora de {}", caminho, repr(v), repr(&Valor::Lista(en.clone()))));
        }
    }
    match v {
        Valor::Num(x) => {
            if let Some(m) = num_de(schema, "minimum").filter(|m| x < m) {
                erros.push(format!("{}: {} < mínimo {}", caminho, crate::agentes::num(*x), crate::agentes::num(m)));
            }
            if let Some(m) = num_de(schema, "maximum").filter(|m| x > m) {
                erros.push(format!("{}: {} > máximo {}", caminho, crate::agentes::num(*x), crate::agentes::num(m)));
            }
        }
        Valor::Texto(t) => {
            let n = t.chars().count() as f64;
            if num_de(schema, "minLength").map_or(false, |m| n < m) {
                erros.push(format!("{}: texto curto demais", caminho));
            }
            if let Some(m) = num_de(schema, "maxLength").filter(|m| n > *m) {
                erros.push(format!("{}: texto longo demais (máx. {})", caminho, crate::agentes::num(m)));
            }
            if let Some(p) = schema.get("pattern").and_then(Valor::texto) {
                let ok = Regex::new(&format!("^(?:{})$", p)).map_or(false, |r| r.casa(t));
                if !ok {
                    erros.push(format!("{}: {} não segue o padrão {}", caminho, repr(v), p));
                }
            }
        }
        Valor::Lista(l) => {
            let n = l.len() as f64;
            if let Some(m) = num_de(schema, "minItems").filter(|m| n < *m) {
                erros.push(format!("{}: mínimo {} itens", caminho, crate::agentes::num(m)));
            }
            if let Some(m) = num_de(schema, "maxItems").filter(|m| n > *m) {
                erros.push(format!("{}: máximo {} itens", caminho, crate::agentes::num(m)));
            }
            if let Some(it) = schema.get("items") {
                for (i, item) in l.iter().enumerate() {
                    validar_em(item, it, raiz, &format!("{}/{}", caminho, i), erros);
                }
            }
        }
        Valor::Obj(pares) => {
            let props: &[(String, Valor)] = match schema.get("properties") {
                Some(Valor::Obj(p)) => p,
                _ => &[],
            };
            if let Some(Valor::Lista(req)) = schema.get("required") {
                for r in req.iter().filter_map(Valor::texto) {
                    if !pares.iter().any(|(k, _)| k == r) {
                        erros.push(format!("{}: falta o campo obrigatório '{}'", caminho, r));
                    }
                }
            }
            if schema.get("additionalProperties") == Some(&Valor::Bool(false)) {
                for (k, _) in pares {
                    if !props.iter().any(|(p, _)| p == k) {
                        erros.push(format!("{}: campo não permitido '{}'", caminho, k));
                    }
                }
            }
            for (k, sub) in props {
                if let Some(x) = v.get(k) {
                    validar_em(x, sub, raiz, &format!("{}/{}", caminho, k), erros);
                }
            }
        }
        _ => {}
    }
}

pub fn validar(v: &Valor, schema: &Valor) -> Result<(), ErroDeSchema> {
    let mut erros = Vec::new();
    validar_em(v, schema, schema, "#", &mut erros);
    if erros.is_empty() { Ok(()) } else { Err(ErroDeSchema(erros)) }
}

/// Valida pelo schema embutido do papel.
pub fn conferir(nome: &str, v: &Valor) -> Result<(), ErroDeSchema> {
    let s = carregar(nome).map_err(|e| ErroDeSchema(vec![e]))?;
    validar(v, &s)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn schemas_carregam_e_validam() {
        for n in NOMES {
            carregar(n).unwrap();
        }
        let s = json::ler(r#"{"type": "object", "required": ["a"], "additionalProperties": false,
            "properties": {"a": {"type": "integer", "minimum": 1}, "b": {"type": "string", "pattern": "^c[0-9]{1,2}$"},
                           "c": {"anyOf": [{"type": "null"}, {"enum": ["x", "y"]}]}}}"#).unwrap();
        assert!(validar(&json::ler(r#"{"a": 2, "b": "c1", "c": null}"#).unwrap(), &s).is_ok());
        let e = validar(&json::ler(r#"{"a": 0.5, "b": "d1", "z": 1, "c": "w"}"#).unwrap(), &s).unwrap_err();
        assert_eq!(e.0, ["#: campo não permitido 'z'", "#/a: tipo float, esperado integer", "#/b: 'd1' não segue o padrão ^c[0-9]{1,2}$",
                         "#/c: não corresponde a nenhuma alternativa permitida"]);
        assert!(validar(&json::ler(r#"{"b": 1}"#).unwrap(), &s).unwrap_err().0.contains(&"#: falta o campo obrigatório 'a'".to_string()));
        assert!(conferir_palavras(&json::ler(r#"{"oneOf": []}"#).unwrap(), "#").is_err());
    }
}
