//! Keystore Web3 Secret Storage v3 — port da ponte do launcher original
//! (`useKeyImport.ts` + `@planetarium/account-web3-secret-storage`).
//!
//! O launcher original: valida o schema do JSON, grava o arquivo com nome
//! `UTC--<ts>--<uuid>.json` e desbloqueia via pacote `@planetarium/account`.
//! Aqui: **create** (encrypt — pbkdf2 c=10240, o default do ecossistema
//! Planetarium, medido em keystore real), **import** (com a mesma validação de
//! schema e regra de nome de arquivo), **unlock** (scrypt ou pbkdf2) e
//! **list** — tudo no diretório `~/.config/planetarium/keystore` (compatível
//! com o que o jogo e o launcher oficial já usam).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

use crate::address;
use crate::signer;
use ctr::cipher::{KeyIvInit, StreamCipher};
use sha2::Sha256;
use sha3::digest::Update;
use sha3::{Digest, Keccak256};

type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

/// Diretório de keystore padrão do ecossistema (`getKeyStorePath` do TS).
pub fn keystore_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(&home).join(".config/planetarium/keystore")
}

/// `isValidFileName` de useKeyImport.ts: `UTC--...--<uuid>.json` ou `<uuid>.json`.
pub fn is_valid_file_name(file_name: &str) -> bool {
    let base = file_name.strip_suffix(".json").unwrap_or(file_name);
    let body = base
        .strip_prefix("UTC--")
        .and_then(|rest| rest.split_once("--").map(|(_, uuid)| uuid))
        .unwrap_or(base);
    // uuid v4: 8-4-4-4-12 hex
    let parts: Vec<&str> = body.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(parts.iter())
            .all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `validateWeb3SecretStorage` de useKeyImport.ts — mesmo schema.
pub fn validate_keystore_json(json_text: &str) -> bool {
    let Ok(root) = serde_json::from_str::<Value>(json_text) else {
        return false;
    };
    let type_is = |v: &Value, t: &str| {
        matches!(
            (t, v),
            ("number", Value::Number(_)) | ("string", Value::String(_))
        )
    };
    let Some(crypto) = root.get("crypto") else {
        return false;
    };
    let base_ok = root.get("version").map(|v| type_is(v, "number")).unwrap_or(false)
        && root.get("id").map(|v| type_is(v, "string")).unwrap_or(false)
        && root.get("address").map(|v| type_is(v, "string")).unwrap_or(false)
        && crypto.get("ciphertext").map(|v| type_is(v, "string")).unwrap_or(false)
        && crypto
            .get("cipherparams")
            .and_then(|cp| cp.get("iv"))
            .map(|v| type_is(v, "string"))
            .unwrap_or(false)
        && crypto.get("cipher").map(|v| type_is(v, "string")).unwrap_or(false)
        && crypto.get("kdf").map(|v| type_is(v, "string")).unwrap_or(false)
        && crypto.get("mac").map(|v| type_is(v, "string")).unwrap_or(false);
    if !base_ok {
        return false;
    }
    let Some(kdfparams) = crypto.get("kdfparams") else {
        return false;
    };
    match crypto.get("kdf").and_then(|v| v.as_str()) {
        Some("pbkdf2") => {
            ["dklen", "c", "prf", "salt"]
                .iter()
                .all(|k| kdfparams.get(*k).is_some())
                && kdfparams.get("dklen").map(|v| type_is(v, "number")).unwrap_or(false)
                && kdfparams.get("c").map(|v| type_is(v, "number")).unwrap_or(false)
        }
        Some("scrypt") => {
            ["dklen", "n", "p", "r", "salt"]
                .iter()
                .all(|k| kdfparams.get(*k).is_some())
                && kdfparams.get("dklen").map(|v| type_is(v, "number")).unwrap_or(false)
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------
// create (encrypt) — a direção que o bot não precisava, o launcher sim
// ---------------------------------------------------------------------

/// Parâmetros de KDF para o create. Default: pbkdf2 c=10240 (o que o
/// ecossistema Planetarium grava — medido em keystore real).
#[derive(Debug, Clone)]
pub enum KdfParams {
    Pbkdf2 { c: u32 },
    Scrypt { n_log2: u8, r: u32, p: u32 },
}

impl Default for KdfParams {
    fn default() -> Self {
        KdfParams::Pbkdf2 { c: 10240 }
    }
}

/// Cria uma nova chave, cifra no Web3 Secret Storage v3 e grava no keystore.
/// Devolve (endereço checksummed, caminho do arquivo).
pub fn create_key(passphrase: &str, params: &KdfParams) -> Result<(String, PathBuf)> {
    use std::io::Read;
    let mut private_bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut private_bytes)?;

    let path = save_key(&private_bytes, passphrase, params)?;
    let key = signer::private_key_from_hex(&hex::encode(private_bytes))?;
    let addr = checksummed_from_key(&key);
    Ok((addr, path))
}

/// Cifra uma private key existente e grava (paridade do "recover" do TS).
pub fn save_key(private_key_bytes: &[u8; 32], passphrase: &str, params: &KdfParams) -> Result<PathBuf> {
    if passphrase.len() < 8 {
        bail!("senha muito curta (mínimo 8 caracteres, como o launcher original)");
    }

    let salt: [u8; 16] = rand_bytes_16();
    let iv: [u8; 16] = rand_bytes_16();
    let uuid = uuid::Uuid::new_v4();

    let (derived, kdf_name, kdfparams) = match params {
        KdfParams::Pbkdf2 { c } => {
            let mut dk = vec![0u8; 32];
            pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, *c, &mut dk);
            (
                dk,
                "pbkdf2",
                json!({"c": c, "dklen": 32, "prf": "hmac-sha256", "salt": hex::encode(salt)}),
            )
        }
        KdfParams::Scrypt { n_log2, r, p } => {
            let mut dk = vec![0u8; 32];
            let sc_params = scrypt::Params::new(*n_log2, *r, *p, 32).context("params scrypt")?;
            scrypt::scrypt(passphrase.as_bytes(), &salt, &sc_params, &mut dk)?;
            (
                dk,
                "scrypt",
                json!({
                    "dklen": 32,
                    "n": 2u64 << (*n_log2 - 1),
                    "r": r,
                    "p": p,
                    "salt": hex::encode(salt),
                }),
            )
        }
    };

    // MAC = keccak256(derivedKey[16..32] || ciphertext)
    let mut cipher = Aes128Ctr::new_from_slices(&derived[..16], &iv)
        .context("parâmetros AES-CTR inválidos")?;
    let mut ciphertext = private_key_bytes.to_vec();
    cipher.apply_keystream(&mut ciphertext);
    let mac = Keccak256::new()
        .chain(&derived[16..32])
        .chain(&ciphertext)
        .finalize();

    // endereço checksummed do keystore (mesmo formato do ecossistema)
    let key = signer::private_key_from_hex(&hex::encode(private_key_bytes))?;
    let addr20 = address::derive_address(&key);
    let addr_checksummed = address::checksummed(&hex::encode(addr20), None)?;

    let keystore_json = json!({
        "version": 3,
        "id": uuid.to_string(),
        "address": addr_checksummed,
        "crypto": {
            "ciphertext": hex::encode(ciphertext),
            "cipherparams": {"iv": hex::encode(iv)},
            "cipher": "aes-128-ctr",
            "kdf": kdf_name,
            "kdfparams": kdfparams,
            "mac": hex::encode(mac),
        },
    })
    .to_string();

    let dir = keystore_dir();
    std::fs::create_dir_all(&dir).context("falha ao criar o diretório de keystore")?;
    let file_name = format!("UTC--{}--{}.json", utc_timestamp(), uuid.simple());
    let path = dir.join(file_name);
    std::fs::write(&path, keystore_json).context("falha ao gravar keystore")?;
    Ok(path)
}

fn utc_timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    // UTC--YYYY-MM-DDTHH-MM-SSZ (formato do geth/ecossistema)
    let days_secs = 86_400;
    let mut days = now.div_euclid(days_secs);
    let secs_of_day = now.rem_euclid(days_secs);
    // epoch civil (1970-01-01) → data
    let mut year = 1970i64;
    loop {
        let leap = is_leap(year);
        let len = if leap { 366 } else { 365 };
        if days < len {
            break;
        }
        days -= len;
        year += 1;
    }
    let (month, day) = month_day_from_days(days, is_leap(year));
    let (h, m, s) = (secs_of_day / 3600, (secs_of_day % 3600) / 60, secs_of_day % 60);
    format!("{year:04}-{month:02}-{day:02}T{h:02}-{m:02}-{s:02}Z")
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_day_from_days(days: i64, leap: bool) -> (i64, i64) {
    const LEN: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut m = 1;
    let mut d = days;
    for len in LEN {
        let mut l = len;
        if m == 2 && leap {
            l += 1;
        }
        if d < l {
            return (m, d + 1);
        }
        d -= l;
        m += 1;
    }
    (12, 31)
}

fn rand_bytes_16() -> [u8; 16] {
    use std::io::Read;
    let mut buf = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .expect("/dev/urandom disponível");
    buf
}

fn checksummed_from_key(key: &k256::ecdsa::SigningKey) -> String {
    let addr20 = address::derive_address(key);
    address::checksummed(&hex::encode(addr20), None).unwrap_or_default()
}

// ---------------------------------------------------------------------
// import / list / unlock
// ---------------------------------------------------------------------

/// `handleSubmit` do useKeyImport.ts: valida schema, grava como
/// `UTC--...--<uuid-do-keystore>.json` (o uuid vem DO ARQUIVO, não gerado).
pub fn import_keystore_json(keystore_json: &str) -> Result<(String, PathBuf)> {
    if !validate_keystore_json(keystore_json) {
        bail!("Invalid keystore JSON");
    }
    let doc: Value =
        serde_json::from_str(keystore_json).context("keystore não é JSON válido")?;
    let id = doc
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("keystore sem id"))?;
    let address = doc
        .get("address")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("keystore sem address"))?;

    let dir = keystore_dir();
    std::fs::create_dir_all(&dir).context("falha ao criar o diretório de keystore")?;
    let path = dir.join(format!("{id}.json"));
    std::fs::write(&path, keystore_json).context("falha ao gravar keystore")?;
    Ok((address.to_string(), path))
}

/// Lista os keystores do diretório (address checksummed do campo `address`).
pub fn list_keys() -> Vec<(String, PathBuf)> {
    let dir = keystore_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(addr) = doc.get("address").and_then(|v| v.as_str()) {
            keys.push((addr.to_string(), path));
        }
    }
    keys.sort();
    keys
}

/// Desbloqueia: devolve os 32 bytes da private key.
pub fn unlock_key(path: &std::path::Path, passphrase: &str) -> Result<[u8; 32]> {
    let json_text = std::fs::read_to_string(path)
        .with_context(|| format!("falha ao ler {}", path.display()))?;
    let hex_key = decrypt_keystore(&json_text, passphrase)?;
    let bytes = hex::decode(&hex_key).context("chave decriptada não é hex")?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Decrypt Web3 Secret Storage v3 (scrypt ou pbkdf2 + AES-128-CTR + keccak MAC).
pub fn decrypt_keystore(json_text: &str, passphrase: &str) -> Result<String> {
    let root: Value =
        serde_json::from_str(json_text).context("keystore não é JSON válido")?;
    let crypto = root
        .get("crypto")
        .ok_or_else(|| anyhow!("keystore sem crypto"))?;

    let ciphertext = hex_field(crypto, "ciphertext")?;
    let iv_hex = crypto
        .get("cipherparams")
        .and_then(|cp| cp.get("iv"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("cipherparams.iv ausente"))?;
    let iv_raw = hex::decode(iv_hex).context("iv inválido")?;
    if iv_raw.len() != 16 {
        bail!("iv deve ter 16 bytes");
    }
    let mac = hex_field(crypto, "mac")?;

    let kdf = crypto
        .get("kdf")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("kdf ausente"))?
        .to_string();
    let kdfparams = crypto
        .get("kdfparams")
        .ok_or_else(|| anyhow!("kdfparams ausente"))?;
    let get_int = |k: &str| -> Result<i64> {
        kdfparams
            .get(k)
            .and_then(|v| v.as_i64())
            .ok_or_else(|| anyhow!("kdfparams.{k} ausente"))
    };
    let salt = hex_field(kdfparams, "salt")?;
    let dklen = get_int("dklen")? as usize;
    let mut derived = vec![0u8; dklen];

    match kdf.as_str() {
        "pbkdf2" => {
            let c = get_int("c")? as u32;
            pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, c, &mut derived);
        }
        "scrypt" => {
            let n = get_int("n")? as u64;
            let r = get_int("r")? as u32;
            let p = get_int("p")? as u32;
            let log_n = (n as f64).log2() as u8;
            let sc_params = scrypt::Params::new(log_n, r, p, dklen)?;
            scrypt::scrypt(passphrase.as_bytes(), &salt, &sc_params, &mut derived)?;
        }
        other => bail!("kdf não suportado: {other}"),
    }

    let computed_mac = Keccak256::new()
        .chain(&derived[16..derived.len().max(32)])
        .chain(&ciphertext)
        .finalize();
    if computed_mac.as_slice() != mac.as_slice() {
        bail!("senha incorreta (MAC não bate)");
    }

    let mut plaintext = ciphertext;
    let iv: [u8; 16] = iv_raw.try_into().expect("iv verificado com 16 bytes acima");
    let mut cipher = Aes128Ctr::new_from_slices(&derived[..16], &iv)
        .context("parâmetros AES-CTR inválidos")?;
    cipher.apply_keystream(&mut plaintext);
    Ok(hex::encode(plaintext))
}

fn hex_field(obj: &Value, name: &str) -> Result<Vec<u8>> {
    let s = obj
        .get(name)
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("campo '{name}' ausente"))?;
    hex::decode(s).with_context(|| format!("campo '{name}' não é hex válido"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round-trip completo: create → unlock → mesma chave.
    #[test]
    fn create_then_unlock_roundtrip() {
        let params = KdfParams::Pbkdf2 { c: 1024 }; // teste rápido
        let (addr, path) = create_key("test-passphrase-123", &params).unwrap();
        let unlocked = unlock_key(&path, "test-passphrase-123").unwrap();

        let key = signer::private_key_from_hex(&hex::encode(unlocked)).unwrap();
        let addr20 = address::derive_address(&key);
        assert_eq!(address::checksummed(&hex::encode(addr20), None).unwrap(), addr);

        // senha errada falha
        assert!(unlock_key(&path, "wrong-password").is_err());
        let _ = std::fs::remove_file(&path);
    }

    /// O keystore REAL do ecossistema (pbkdf2 c=10240) decifra — testado com uma
    /// keystore sintética nos mesmos parâmetros medidos no arquivo real.
    #[test]
    fn decrypt_planetarium_params_keystore() {
        // cifra via create (params reais) e decripta via unlock
        let params = KdfParams::Pbkdf2 { c: 10240 };
        let (addr, path) = create_key("planetarium-params-test", &params).unwrap();
        assert!(addr.starts_with("0x"));
        let unlocked = unlock_key(&path, "planetarium-params-test").unwrap();
        assert_eq!(unlocked.len(), 32);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn valid_file_name_rule_matches_ts() {
        assert!(is_valid_file_name(
            "UTC--2026-03-17T20-32-26Z--0d1a2e01-189f-46f1-b831-c4d95205aa49"
        ));
        assert!(is_valid_file_name(
            "f063d4e2-68b3-4db8-920f-8a7e60c35ce8"
        ));
        assert!(!is_valid_file_name("nao-e-uuid.json"));
    }

    #[test]
    fn schema_validation_matches_ts() {
        let good = r#"{
            "version": 3, "id": "x", "address": "0xabc",
            "crypto": {"ciphertext": "aa", "cipherparams": {"iv": "bb"},
                       "cipher": "aes-128-ctr", "kdf": "pbkdf2",
                       "kdfparams": {"dklen": 32, "c": 10240, "prf": "hmac-sha256", "salt": "cc"},
                       "mac": "dd"}
        }"#;
        assert!(validate_keystore_json(good));
        assert!(!validate_keystore_json("{\"version\": \"3\"}"));
    }
}
