//! Codec Bencodex completo — port do `@planetarium/bencodex` (TypeScript, GPL-3.0).
//!
//! Tipos: null, bool, integer, byte string, text string, list, dict.
//! Dicionários: chaves podem ser Binary OU Text — tipos diferentes são chaves
//! diferentes — e a ordem canônica é **todos os Binary antes de todos os Text**,
//! cada grupo ordenado por bytes. O codec decodifica preservando o tipo de chave
//! e codifica sempre na ordem canônica (round-trip fiel para entrada canônica).

use anyhow::{anyhow, bail, Context, Result};

/// Chave de dicionário Bencodex (Binary ou Text — tipos distintos).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BKey {
    /// Chave de byte string — precede todas as Text na ordem canônica.
    Binary(Vec<u8>),
    /// Chave de texto — ordenada pelos bytes UTF-8, depois dos Binary.
    Text(String),
}

/// Valor Bencodex.
#[derive(Debug, Clone, PartialEq)]
pub enum BValue {
    Null,
    Bool(bool),
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    List(Vec<BValue>),
    Dict(Vec<(BKey, BValue)>),
}

impl BValue {
    /// Chave binária de um byte (ex.: 'S' = 0x53 nas transações Libplanet).
    pub fn byte_key(b: u8) -> BKey {
        BKey::Binary(vec![b])
    }

    pub fn as_dict(&self) -> Option<&Vec<(BKey, BValue)>> {
        match self {
            BValue::Dict(entries) => Some(entries),
            _ => None,
        }
    }

    /// Lookup por chave binária de 1 byte (o 'S' das transações).
    pub fn get_byte(&self, b: u8) -> Option<&BValue> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| *k == BKey::Binary(vec![b]))
            .map(|(_, v)| v)
    }

    /// Lookup por chave de texto.
    pub fn get_text(&self, key: &str) -> Option<&BValue> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| *k == BKey::Text(key.to_string()))
            .map(|(_, v)| v)
    }
}

// ---------------------------------------------------------------------
// decode
// ---------------------------------------------------------------------

/// Decodifica bytes Bencodex. Aceita entrada canônica; dicts decodificados
/// preservam a ordem/typedness das chaves tal como vieram.
pub fn decode(input: &[u8]) -> Result<BValue> {
    let mut pos = 0usize;
    let value = decode_value(input, &mut pos)?;
    if pos != input.len() {
        bail!("bytes sobrando após o valor principal (pos {}/{})", pos, input.len());
    }
    Ok(value)
}

fn decode_value(b: &[u8], pos: &mut usize) -> Result<BValue> {
    if *pos >= b.len() {
        bail!("entrada truncada");
    }
    match b[*pos] {
        b'n' => {
            *pos += 1;
            Ok(BValue::Null)
        }
        b't' => {
            *pos += 1;
            Ok(BValue::Bool(true))
        }
        b'f' => {
            *pos += 1;
            Ok(BValue::Bool(false))
        }
        b'i' => {
            let end = find(b, *pos, b'e').ok_or_else(|| anyhow!("integer sem 'e'"))?;
            let digits = std::str::from_utf8(&b[*pos + 1..end]).context("integer não é ASCII")?;
            if digits.is_empty() || (digits.len() > 1 && digits.starts_with('0')) {
                bail!("integer inválido: '{digits}'");
            }
            let v: i64 = digits.parse().context("integer fora de i64")?;
            *pos = end + 1;
            Ok(BValue::Int(v))
        }
        b'l' => {
            *pos += 1;
            let mut items = Vec::new();
            while *pos < b.len() && b[*pos] != b'e' {
                items.push(decode_value(b, pos)?);
            }
            if *pos >= b.len() {
                bail!("lista sem 'e' de fechamento");
            }
            *pos += 1;
            Ok(BValue::List(items))
        }
        b'd' => {
            *pos += 1;
            let mut entries = Vec::new();
            while *pos < b.len() && b[*pos] != b'e' {
                let key = decode_key(b, pos)?;
                let value = decode_value(b, pos)?;
                if entries.iter().any(|(k, _)| *k == key) {
                    bail!("chave duplicada no dicionário");
                }
                entries.push((key, value));
            }
            if *pos >= b.len() {
                bail!("dicionário sem 'e' de fechamento");
            }
            *pos += 1;
            Ok(BValue::Dict(entries))
        }
        b'u' => {
            let (s, consumed) = decode_length_prefixed_text(b, *pos)?;
            *pos += consumed;
            Ok(BValue::Text(s))
        }
        c if c.is_ascii_digit() => {
            let (bytes, consumed) = decode_length_prefixed_bytes(b, *pos)?;
            *pos += consumed;
            Ok(BValue::Bytes(bytes))
        }
        other => bail!("prefixo inesperado: 0x{other:02x} ('{}')", other as char),
    }
}

fn decode_key(b: &[u8], pos: &mut usize) -> Result<BKey> {
    if *pos >= b.len() {
        bail!("chave ausente");
    }
    match b[*pos] {
        // byte string → chave Binary
        c if c.is_ascii_digit() => {
            let (bytes, consumed) = decode_length_prefixed_bytes(b, *pos)?;
            *pos += consumed;
            Ok(BKey::Binary(bytes))
        }
        // text string → chave Text
        b'u' => {
            let (s, consumed) = decode_length_prefixed_text(b, *pos)?;
            *pos += consumed;
            Ok(BKey::Text(s))
        }
        other => bail!("chave com prefixo inesperado: 0x{other:02x}"),
    }
}

/// `<len>:<bytes>` — retorna (bytes, bytes consumidos).
fn decode_length_prefixed_bytes(b: &[u8], start: usize) -> Result<(Vec<u8>, usize)> {
    let colon = find(b, start, b':').ok_or_else(|| anyhow!("byte string sem ':'"))?;
    let len: usize = std::str::from_utf8(&b[start..colon])
        .context("comprimento não é ASCII")?
        .parse()
        .context("comprimento inválido")?;
    let end = colon + 1 + len;
    if end > b.len() {
        bail!("byte string truncada (declara {len} bytes)");
    }
    Ok((b[colon + 1..end].to_vec(), end - start))
}

/// `u<len>:<utf8>` — retorna (texto, bytes consumidos).
fn decode_length_prefixed_text(b: &[u8], start: usize) -> Result<(String, usize)> {
    let (raw, consumed) = decode_length_prefixed_bytes(b, start + 1)?;
    let s = String::from_utf8(raw).context("text string não é UTF-8 válido")?;
    Ok((s, consumed + 1))
}

fn find(haystack: &[u8], from: usize, needle: u8) -> Option<usize> {
    haystack[from..].iter().position(|&c| c == needle).map(|p| p + from)
}

// ---------------------------------------------------------------------
// encode
// ---------------------------------------------------------------------

/// Codifica na forma canônica: dicionários com Binary antes de Text, cada grupo
/// ordenado; integers sem zero à esquerda.
pub fn encode(value: &BValue) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(value, &mut out);
    out
}

fn encode_into(value: &BValue, out: &mut Vec<u8>) {
    match value {
        BValue::Null => out.push(b'n'),
        BValue::Bool(true) => out.push(b't'),
        BValue::Bool(false) => out.push(b'f'),
        BValue::Int(v) => {
            out.extend_from_slice(format!("i{v}e").as_bytes());
        }
        BValue::Bytes(bytes) => encode_bytes(bytes, out),
        BValue::Text(s) => encode_text(s, out),
        BValue::List(items) => {
            out.push(b'l');
            for item in items {
                encode_into(item, out);
            }
            out.push(b'e');
        }
        BValue::Dict(entries) => {
            out.push(b'd');
            let mut sorted: Vec<&(BKey, BValue)> = entries.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0)); // BKey::Ord já é a ordem canônica
            for (key, val) in sorted {
                encode_key(key, out);
                encode_into(val, out);
            }
            out.push(b'e');
        }
    }
}

fn encode_key(key: &BKey, out: &mut Vec<u8>) {
    match key {
        BKey::Binary(bytes) => encode_bytes(bytes, out),
        BKey::Text(s) => encode_text(s, out),
    }
}

fn encode_bytes(bytes: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(format!("{}:", bytes.len()).as_bytes());
    out.extend_from_slice(bytes);
}

fn encode_text(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(format!("u{}:", s.len()).as_bytes());
    out.extend_from_slice(s.as_bytes());
}

// ---------------------------------------------------------------------
// hex conveniência (transações circulam em hex)
// ---------------------------------------------------------------------

pub fn decode_hex(hex_str: &str) -> Result<BValue> {
    let hex_str = hex_str.trim();
    let hex_str = hex_str.strip_prefix("0x").unwrap_or(hex_str);
    let bytes = hex::decode(hex_str).context("hex inválido")?;
    decode(&bytes)
}

pub fn encode_hex(value: &BValue) -> String {
    hex::encode(encode(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vetores da testsuite oficial planetarium/bencodex
    /// (github.com/planetarium/bencodex/tree/main/testsuite).
    #[test]
    fn official_testsuite_roundtrip() {
        // (bencodex, valor esperado)
        let cases: Vec<(&str, BValue)> = vec![
            ("n", BValue::Null),
            ("t", BValue::Bool(true)),
            ("f", BValue::Bool(false)),
            ("i0e", BValue::Int(0)),
            ("i42e", BValue::Int(42)),
            ("i-7e", BValue::Int(-7)),
            ("0:", BValue::Bytes(vec![])),
            ("4:spam", BValue::Bytes(b"spam".to_vec())),
            ("u0:", BValue::Text(String::new())),
            ("u6:단팥", BValue::Text("단팥".into())),
            ("d3:cowu3:moou4:spam4:eggse", BValue::Dict(vec![
                (BKey::Binary(b"cow".to_vec()), BValue::Text("moo".into())),
                (BKey::Text("spam".into()), BValue::Bytes(b"eggs".to_vec())),
            ])),
            ("le", BValue::List(vec![])),
            ("l4:spamu4:eggse", BValue::List(vec![
                BValue::Bytes(b"spam".to_vec()),
                BValue::Text("eggs".into()),
            ])),
            ("de", BValue::Dict(vec![])),
        ];
        for (encoded, expected) in cases {
            let decoded = decode(encoded.as_bytes())
                .unwrap_or_else(|e| panic!("decode '{encoded}': {e}"));
            assert_eq!(decoded, expected, "valor divergiu para '{encoded}'");
            assert_eq!(encode(&decoded), encoded.as_bytes(), "round-trip '{encoded}'");
        }
    }

    /// Ordem canônica de dicionários — AUTORITATIVA pela testsuite oficial
    /// (`mixed-dict.dat` do planetarium/bencodex): chaves Binary ANTES de Text.
    #[test]
    fn dict_canonical_order_binary_before_text() {
        let value = BValue::Dict(vec![
            (BKey::Text("k".into()), BValue::Text("v".into())),
            (BKey::Binary(b"k".to_vec()), BValue::Bytes(b"v".to_vec())),
        ]);
        assert_eq!(encode(&value), b"d1:k1:vu1:ku1:ve");
    }

    /// Golden vector da testsuite oficial simplificado (mixed-dict.dat):
    /// `d1:ai1e1:bi2e1:ci3e` + `u1:ai1eu1:bi2eu1:ci3ee` — binary keys primeiro,
    /// depois text keys ordenadas por bytes UTF-8.
    #[test]
    fn official_mixed_dict_golden_vector() {
        let value = BValue::Dict(vec![
            (BKey::Text("a".into()), BValue::Int(1)),
            (BKey::Binary(b"a".to_vec()), BValue::Int(1)),
            (BKey::Text("b".into()), BValue::Int(2)),
            (BKey::Binary(b"b".to_vec()), BValue::Int(2)),
            (BKey::Binary(b"c".to_vec()), BValue::Int(3)),
            (BKey::Text("c".into()), BValue::Int(3)),
        ]);
        assert_eq!(
            encode(&value),
            b"d1:ai1e1:bi2e1:ci3eu1:ai1eu1:bi2eu1:ci3ee".to_vec()
        );
        // round-trip: o decode devolve a forma CANÔNICA (binary keys primeiro)
        let sorted = BValue::Dict(vec![
            (BKey::Binary(b"a".to_vec()), BValue::Int(1)),
            (BKey::Binary(b"b".to_vec()), BValue::Int(2)),
            (BKey::Binary(b"c".to_vec()), BValue::Int(3)),
            (BKey::Text("a".into()), BValue::Int(1)),
            (BKey::Text("b".into()), BValue::Int(2)),
            (BKey::Text("c".into()), BValue::Int(3)),
        ]);
        assert_eq!(decode(&encode(&value)).unwrap(), sorted);
    }

    #[test]
    fn nested_dict_and_reencode() {
        // dicionário aninhado com os 3 tipos de valor
        let value = BValue::Dict(vec![
            (BKey::Text("type_id".into()), BValue::Text("daily_reward7".into())),
            (
                BKey::Text("values".into()),
                BValue::Dict(vec![
                    (BKey::Text("a".into()), BValue::Bytes(vec![0x51; 20])),
                    (BKey::Text("id".into()), BValue::Bytes(vec![1u8; 16])),
                ]),
            ),
        ]);
        let encoded = encode(&value);
        let decoded = decode(&encoded).unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn rejects_leading_zero_and_trailing_garbage() {
        assert!(decode(b"i01e").is_err());
        assert!(decode(b"i42ee").is_err());
        assert!(decode(b"4:spa").is_err());
        assert!(decode(b"d").is_err());
    }

    #[test]
    fn hex_helpers() {
        let v = BValue::Int(42);
        let hex = encode_hex(&v);
        assert_eq!(decode_hex(&hex).unwrap(), v);
        assert_eq!(decode_hex(&format!("0x{hex}")).unwrap(), v);
    }
}
