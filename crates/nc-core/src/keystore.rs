//! Keystore Web3 Secret Storage v3 — port da ponte do launcher original
//! (`useKeyImport.ts` + `@planetarium/account-web3-secret-storage`).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::address;
use crate::signer;
use ctr::cipher::{KeyIvInit, StreamCipher};
use sha2::Sha256;
use sha3::digest::Update;
use sha3::{Digest, Keccak256};

type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

/// Tetos de custo para keystores importados (evita DoS por KDF).
const PBKDF2_MAX_C: u32 = 1_000_000;
const SCRYPT_MAX_LOG_N: u8 = 20;
const SCRYPT_MAX_R: u32 = 16;
const SCRYPT_MAX_P: u32 = 16;
const SCRYPT_MAX_MEM: u64 = 512 << 20; // 512 MiB
const SCRYPT_MAX_WORK: u64 = 1 << 25; // n*r*p

fn validate_pbkdf2_c(c: u32) -> Result<()> {
    if c == 0 || c > PBKDF2_MAX_C {
        bail!("kdfparams.c fora do limite (1..={PBKDF2_MAX_C})");
    }
    Ok(())
}

fn validate_scrypt_params(n: u64, r: u32, p: u32) -> Result<()> {
    if n < 2 || !n.is_power_of_two() || n > (1u64 << SCRYPT_MAX_LOG_N) {
        bail!("kdfparams.n fora do limite (potência de 2 até 2^{SCRYPT_MAX_LOG_N})");
    }
    if r == 0 || r > SCRYPT_MAX_R {
        bail!("kdfparams.r fora do limite (1..={SCRYPT_MAX_R})");
    }
    if p == 0 || p > SCRYPT_MAX_P {
        bail!("kdfparams.p fora do limite (1..={SCRYPT_MAX_P})");
    }
    let work = n
        .checked_mul(r as u64)
        .and_then(|v| v.checked_mul(p as u64))
        .ok_or_else(|| anyhow!("kdfparams scrypt overflow"))?;
    if work > SCRYPT_MAX_WORK {
        bail!("kdfparams scrypt custo alto demais ({work} > {SCRYPT_MAX_WORK})");
    }
    let mem = n
        .checked_mul(r as u64)
        .and_then(|v| v.checked_mul(128))
        .ok_or_else(|| anyhow!("kdfparams scrypt overflow"))?;
    if mem > SCRYPT_MAX_MEM {
        bail!("kdfparams scrypt exige {mem} bytes (máx {SCRYPT_MAX_MEM})");
    }
    Ok(())
}

/// Diretório de keystore padrão do ecossistema (`getKeyStorePath` do TS).
pub fn keystore_dir() -> PathBuf {
    crate::config::config_dir().join("planetarium").join("keystore")
}

/// Valida se uma string é um UUID v4/hex canônico `8-4-4-4-12`.
pub fn is_valid_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
    && [8, 4, 4, 4, 12]
    .iter()
    .zip(parts.iter())
    .all(|(len, part)| part.len() == *len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `isValidFileName` de useKeyImport.ts: `UTC--...--<uuid>.json` ou `<uuid>.json`.
pub fn is_valid_file_name(file_name: &str) -> bool {
    let base = file_name.strip_suffix(".json").unwrap_or(file_name);
    let body = base
    .strip_prefix("UTC--")
    .and_then(|rest| rest.split_once("--").map(|(_, uuid)| uuid))
    .unwrap_or(base);
    is_valid_uuid(body)
}

fn get_crypto_obj(root: &Value) -> Option<&Value> {
    root.get("crypto").or_else(|| root.get("Crypto"))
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
    let Some(crypto) = get_crypto_obj(&root) else {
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

/// Limpa bytes sensíveis na memória sem depender de crates externos.
fn wipe_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Grava arquivo de keystore com permissões restritas (`0600` no Unix).
fn write_keystore_secure(dir: &Path, file_name: &str, content: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).context("falha ao criar o diretório de keystore")?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }

    let path = dir.join(file_name);

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)
        .context("falha ao abrir arquivo de keystore com modo 0600")?;
        file.write_all(content.as_bytes())
        .context("falha ao gravar keystore")?;
    }

    #[cfg(not(unix))]
    {
        std::fs::write(&path, content).context("falha ao gravar keystore")?;
    }

    Ok(path)
}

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
pub fn create_key(passphrase: &str, params: &KdfParams) -> Result<(String, PathBuf)> {
    let (addr, path, mut hex_priv) = create_key_with_private(passphrase, params)?;
    unsafe { wipe_bytes(hex_priv.as_bytes_mut()) };
    Ok((addr, path))
}

/// Igual a `create_key`, mas devolve a private key em hex para exibição única
/// na UI. O chamador DEVE limpar a string depois de usar.
pub fn create_key_with_private(
    passphrase: &str,
    params: &KdfParams,
) -> Result<(String, PathBuf, String)> {
    let mut private_bytes = [0u8; 32];
    getrandom::fill(&mut private_bytes)
        .map_err(|e| anyhow!("falha ao obter entropia do SO: {e}"))?;

    let res = (|| -> Result<(String, PathBuf, String)> {
        let path = save_key(&private_bytes, passphrase, params)?;
        let hex_priv = hex::encode(private_bytes);
        let key = signer::private_key_from_hex(&hex_priv)?;
        let addr = checksummed_from_key(&key);
        Ok((addr, path, hex_priv))
    })();

    wipe_bytes(&mut private_bytes);
    res
}

/// Cifra uma private key existente e grava (paridade do "recover" do TS).
pub fn save_key(private_key_bytes: &[u8; 32], passphrase: &str, params: &KdfParams) -> Result<PathBuf> {
    if passphrase.len() < 8 {
        bail!("senha muito curta (mínimo 8 caracteres, como o launcher original)");
    }

    let salt: [u8; 16] = rand_bytes_16()?;
    let iv: [u8; 16] = rand_bytes_16()?;
    let uuid = uuid::Uuid::new_v4();

    let (mut derived, kdf_name, kdfparams) = match params {
        KdfParams::Pbkdf2 { c } => {
            validate_pbkdf2_c(*c)?;
            let mut dk = vec![0u8; 32];
            pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, *c, &mut dk);
            (
                dk,
             "pbkdf2",
             json!({"c": c, "dklen": 32, "prf": "hmac-sha256", "salt": hex::encode(salt)}),
            )
        }
        KdfParams::Scrypt { n_log2, r, p } => {
            if *n_log2 == 0 || *n_log2 > SCRYPT_MAX_LOG_N {
                bail!("n_log2 inválido para scrypt (1..={SCRYPT_MAX_LOG_N})");
            }
            validate_scrypt_params(1u64 << *n_log2, *r, *p)?;
            let mut dk = vec![0u8; 32];
            let sc_params = scrypt::Params::new(*n_log2, *r, *p, 32).context("params scrypt")?;
            scrypt::scrypt(passphrase.as_bytes(), &salt, &sc_params, &mut dk)?;
            (
                dk,
             "scrypt",
             json!({
                 "dklen": 32,
                 "n": 1u64 << *n_log2,
                 "r": r,
                 "p": p,
                 "salt": hex::encode(salt),
             }),
            )
        }
    };

    let mut cipher = Aes128Ctr::new_from_slices(&derived[..16], &iv)
    .context("parâmetros AES-CTR inválidos")?;
    let mut ciphertext = private_key_bytes.to_vec();
    cipher.apply_keystream(&mut ciphertext);
    let mac = Keccak256::new()
    .chain(&derived[16..32])
    .chain(&ciphertext)
    .finalize();
    wipe_bytes(&mut derived);

    let mut hex_priv = hex::encode(private_key_bytes);
    let key = signer::private_key_from_hex(&hex_priv)?;
    unsafe { wipe_bytes(hex_priv.as_bytes_mut()) };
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

    let file_name = format!("UTC--{}--{}.json", utc_timestamp(), uuid.hyphenated());
    write_keystore_secure(&keystore_dir(), &file_name, &keystore_json)
}

fn utc_timestamp() -> String {
    let now = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs() as i64;
    let days_secs = 86_400;
    let mut days = now.div_euclid(days_secs);
    let secs_of_day = now.rem_euclid(days_secs);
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

fn rand_bytes_16() -> Result<[u8; 16]> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("falha ao obter entropia do SO: {e}"))?;
    Ok(buf)
}

fn checksummed_from_key(key: &k256::ecdsa::SigningKey) -> String {
    let addr20 = address::derive_address(key);
    address::checksummed(&hex::encode(addr20), None).unwrap_or_default()
}

// ---------------------------------------------------------------------
// import / list / unlock
// ---------------------------------------------------------------------

/// `handleSubmit` do useKeyImport.ts: valida schema e UUID (evita path traversal),
/// grava como `UTC--<ts>--<uuid-do-keystore>.json`.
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
    if !is_valid_uuid(id) {
        bail!("id do keystore não é um UUID válido");
    }

    let address = doc
    .get("address")
    .and_then(|v| v.as_str())
    .ok_or_else(|| anyhow!("keystore sem address"))?;

    let file_name = format!("UTC--{}--{}.json", utc_timestamp(), id.to_ascii_lowercase());
    let path = write_keystore_secure(&keystore_dir(), &file_name, keystore_json)?;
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

/// Desbloqueia: devolve os 32 bytes da private key diretamente (sem passar por String hex).
pub fn unlock_key(path: &Path, passphrase: &str) -> Result<[u8; 32]> {
    let json_text = std::fs::read_to_string(path)
    .with_context(|| format!("falha ao ler {}", path.display()))?;
    decrypt_keystore_bytes(&json_text, passphrase)
}

/// Decrypt Web3 Secret Storage v3 devolvendo `[u8; 32]` diretamente.
pub fn decrypt_keystore_bytes(json_text: &str, passphrase: &str) -> Result<[u8; 32]> {
    let root: Value =
    serde_json::from_str(json_text).context("keystore não é JSON válido")?;
    let crypto = get_crypto_obj(&root)
    .ok_or_else(|| anyhow!("keystore sem crypto"))?;

    let cipher_name = crypto
    .get("cipher")
    .and_then(|v| v.as_str())
    .ok_or_else(|| anyhow!("cipher ausente"))?;
    if cipher_name != "aes-128-ctr" {
        bail!("cipher não suportado: {cipher_name}");
    }

    let ciphertext = hex_field(crypto, "ciphertext")?;
    let iv_hex = crypto
    .get("cipherparams")
    .and_then(|cp| cp.get("iv"))
    .and_then(|v| v.as_str())
    .ok_or_else(|| anyhow!("cipherparams.iv ausente"))?;
    let iv_raw = hex::decode(iv_hex).context("iv inválido")?;
    let iv: [u8; 16] = iv_raw
    .try_into()
    .map_err(|_| anyhow!("iv deve ter 16 bytes"))?;
    let mac = hex_field(crypto, "mac")?;

    let kdf = crypto
    .get("kdf")
    .and_then(|v| v.as_str())
    .ok_or_else(|| anyhow!("kdf ausente"))?;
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
    let dklen_raw = get_int("dklen")?;
    if dklen_raw < 32 || dklen_raw > 1024 {
        bail!("dklen inválido: {dklen_raw}");
    }
    let dklen = dklen_raw as usize;
    let mut derived = vec![0u8; dklen];

    let decrypt_res = (|| -> Result<[u8; 32]> {
        match kdf {
            "pbkdf2" => {
                let c = u32::try_from(get_int("c")?).context("kdfparams.c inválido")?;
                validate_pbkdf2_c(c)?;
                pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), &salt, c, &mut derived);
            }
            "scrypt" => {
                let n = u64::try_from(get_int("n")?).context("kdfparams.n inválido")?;
                let r = u32::try_from(get_int("r")?).context("kdfparams.r inválido")?;
                let p = u32::try_from(get_int("p")?).context("kdfparams.p inválido")?;
                validate_scrypt_params(n, r, p)?;
                let log_n = n.trailing_zeros() as u8;
                let sc_params = scrypt::Params::new(log_n, r, p, dklen)?;
                scrypt::scrypt(passphrase.as_bytes(), &salt, &sc_params, &mut derived)?;
            }
            other => bail!("kdf não suportado: {other}"),
        }

        let computed_mac = Keccak256::new()
        .chain(&derived[16..32])
        .chain(&ciphertext)
        .finalize();
        if computed_mac.as_slice() != mac.as_slice() {
            bail!("senha incorreta (MAC não bate)");
        }

        let mut plaintext = ciphertext;
        let mut cipher = Aes128Ctr::new_from_slices(&derived[..16], &iv)
        .context("parâmetros AES-CTR inválidos")?;
        cipher.apply_keystream(&mut plaintext);

        let out: [u8; 32] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| anyhow!("chave decriptada deve ter 32 bytes"))?;
        wipe_bytes(&mut plaintext);
        Ok(out)
    })();

    wipe_bytes(&mut derived);
    decrypt_res
}

/// Wrapper de compatibilidade caso algum caller espere hex String.
pub fn decrypt_keystore(json_text: &str, passphrase: &str) -> Result<String> {
    let mut key = decrypt_keystore_bytes(json_text, passphrase)?;
    let hex_str = hex::encode(key);
    wipe_bytes(&mut key);
    Ok(hex_str)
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

    #[test]
    fn valid_uuid_and_file_name_rules() {
        assert!(is_valid_uuid("0d1a2e01-189f-46f1-b831-c4d95205aa49"));
        assert!(!is_valid_uuid("not-a-uuid"));
        assert!(is_valid_file_name(
            "UTC--2026-03-17T20-32-26Z--0d1a2e01-189f-46f1-b831-c4d95205aa49.json"
        ));
        assert!(is_valid_file_name(
            "f063d4e2-68b3-4db8-920f-8a7e60c35ce8"
        ));
        assert!(!is_valid_file_name("nao-e-uuid.json"));
    }

    #[test]
    fn schema_validation_accepts_lowercase_and_uppercase_crypto() {
        let lower = r#"{
            "version": 3, "id": "x", "address": "0xabc",
            "crypto": {"ciphertext": "aa", "cipherparams": {"iv": "bb"},
                       "cipher": "aes-128-ctr", "kdf": "pbkdf2",
                       "kdfparams": {"dklen": 32, "c": 10240, "prf": "hmac-sha256", "salt": "cc"},
                       "mac": "dd"}
        }"#;
        let upper = lower.replace("\"crypto\"", "\"Crypto\"");
        assert!(validate_keystore_json(lower));
        assert!(validate_keystore_json(&upper));
        assert!(!validate_keystore_json("{\"version\": \"3\"}"));
    }

    #[test]
    fn kdf_limits_reject_expensive_keystores() {
        let doc = |kdf: &str, params: Value| {
            json!({
                "version": 3, "id": "x", "address": "0xabc",
                "crypto": {
                    "ciphertext": "00",
                    "cipherparams": {"iv": "00000000000000000000000000000000"},
                    "cipher": "aes-128-ctr",
                    "kdf": kdf,
                    "kdfparams": params,
                    "mac": "0000000000000000000000000000000000000000000000000000000000000000"
                }
            })
            .to_string()
        };

        let pbkdf2 = doc(
            "pbkdf2",
            json!({"dklen": 32, "c": PBKDF2_MAX_C + 1, "prf": "hmac-sha256", "salt": "00"}),
        );
        let err = decrypt_keystore_bytes(&pbkdf2, "x").unwrap_err().to_string();
        assert!(err.contains("limite"), "{err}");

        let scrypt_n = doc(
            "scrypt",
            json!({"dklen": 32, "n": 1u64 << (SCRYPT_MAX_LOG_N + 1), "r": 8, "p": 1, "salt": "00"}),
        );
        let err = decrypt_keystore_bytes(&scrypt_n, "x").unwrap_err().to_string();
        assert!(err.contains("limite"), "{err}");

        let scrypt_mem = doc(
            "scrypt",
            json!({"dklen": 32, "n": 1u64 << SCRYPT_MAX_LOG_N, "r": 16, "p": 1, "salt": "00"}),
        );
        let err = decrypt_keystore_bytes(&scrypt_mem, "x").unwrap_err().to_string();
        assert!(err.contains("bytes"), "{err}");

        let scrypt_p = doc(
            "scrypt",
            json!({"dklen": 32, "n": 1024, "r": 8, "p": SCRYPT_MAX_P + 1, "salt": "00"}),
        );
        let err = decrypt_keystore_bytes(&scrypt_p, "x").unwrap_err().to_string();
        assert!(err.contains("limite"), "{err}");

        // memória ok, mas n*r*p estoura o teto de CPU
        let scrypt_work = doc(
            "scrypt",
            json!({"dklen": 32, "n": 1u64 << 19, "r": 8, "p": 16, "salt": "00"}),
        );
        let err = decrypt_keystore_bytes(&scrypt_work, "x").unwrap_err().to_string();
        assert!(err.contains("custo"), "{err}");
    }

    #[test]
    fn decrypt_bytes_roundtrip_and_wrong_password_fails() {
        // Vetor Web3 Secret Storage v3 (pbkdf2, c=1024, passphrase="test-password")
        let key_bytes: [u8; 32] = [0x11; 32];
        let salt = [0x22u8; 32];
        let iv = [0x33u8; 16];
        let mut derived = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(b"test-password", &salt, 1024, &mut derived);
        let mut ciphertext = key_bytes.to_vec();
        let mut cipher = Aes128Ctr::new_from_slices(&derived[..16], &iv).unwrap();
        cipher.apply_keystream(&mut ciphertext);
        let mac = Keccak256::new()
            .chain(&derived[16..32])
            .chain(&ciphertext)
            .finalize();

        let doc = json!({
            "version": 3,
            "id": "0d1a2e01-189f-46f1-b831-c4d95205aa49",
            "address": "f063d4e268b3db820f8a7e60c35ce8208816e285",
            "crypto": {
                "ciphertext": hex::encode(&ciphertext),
                "cipherparams": { "iv": hex::encode(iv) },
                "cipher": "aes-128-ctr",
                "kdf": "pbkdf2",
                "kdfparams": { "dklen": 32, "c": 1024, "prf": "hmac-sha256", "salt": hex::encode(salt) },
                "mac": hex::encode(mac),
            }
        });
        let json_text = doc.to_string();
        assert!(validate_keystore_json(&json_text));
        assert_eq!(decrypt_keystore_bytes(&json_text, "test-password").unwrap(), key_bytes);
        assert!(decrypt_keystore_bytes(&json_text, "wrong-password").is_err());
    }
}
