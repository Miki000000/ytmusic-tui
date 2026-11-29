use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use aes::Aes128;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut as _, KeyIvInit as _};
use color_eyre::Result;
use color_eyre::eyre::{WrapErr as _, bail, eyre};
use rusqlite::{Connection, OpenFlags, Row, params_from_iter};

use crate::model::{CookieStore, Keyring};

pub const COOKIE_HOST: &str = ".youtube.com";

pub const YOUTUBE_MUSIC_COOKIES: [&str; 5] = [
    // The key the SAPISIDHASH authorization header is computed from, so authenticated requests fail without it.
    "SAPISID",
    // Google's base session id, because the signed request is checked against the session it belongs to.
    "SID",
    // The legacy API-signing companion of SAPISID, since requests were rejected in testing once it was dropped.
    "APISID",
    // The secure-origin session id, because the library endpoints returned nothing without it.
    "__Secure-3PSID",
    // The session timestamp token, since the session was refused in testing once it was dropped.
    "__Secure-1PSIDTS",
];

const CHROMIUM_IV: [u8; 16] = [b' '; 16];
const CHROMIUM_SALT: &[u8] = b"saltysalt";
const CHROMIUM_V10_PASSWORD: &[u8] = b"peanuts";
const CHROMIUM_KEY_LEN: usize = 16;
const CHROMIUM_PREFIX_LEN: usize = 3;
const CHROMIUM_HASH_PREFIX_LEN: usize = 32;
const CHROMIUM_HASH_PREFIX_SINCE: i64 = 24;
const WINDOWS_TO_UNIX_SECS: i64 = 11_644_473_600;
const MICROS_PER_SEC: i64 = 1_000_000;
const MILLIS_PER_SEC: i64 = 1_000;
const MILLIS_EXPIRY_FLOOR: i64 = 100_000_000_000;
type KeyringReader = fn(Keyring) -> Result<String>;

const KWALLET_DEFAULT_WALLET: &str = "kdewallet";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringAccess {
    Prompt,
    Silent,
}

#[derive(Debug)]
pub struct KeyringNeeded;

impl std::fmt::Display for KeyringNeeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the browser's cookies are locked behind your keyring")
    }
}

impl std::error::Error for KeyringNeeded {}

pub struct Cookie {
    pub name: String,
    pub value: String,
    pub path: String,
    pub expires: i64,
    pub secure: bool,
    pub http_only: bool,
}

impl std::fmt::Debug for Cookie {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cookie")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        let base = dirs::runtime_dir().unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("ytmusic-tui-{}-cookies", std::process::id()));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        Ok(Self(dir))
    }

    fn copy_of(&self, db: &Path) -> Result<PathBuf> {
        let name = db
            .file_name()
            .ok_or_else(|| eyre!("cookie store has no file name"))?;
        let copy = self.0.join(name);
        std::fs::copy(db, &copy).map(|_| ())?;
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        if Path::new(&wal).is_file() {
            let mut wal_copy = copy.as_os_str().to_owned();
            wal_copy.push("-wal");
            std::fs::copy(&wal, &wal_copy).map(|_| ())?;
        }
        Ok(copy)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_err() {
            // Nothing can be done here because Drop cannot report errors, and the 0700 dir is inside the user's runtime dir.
        }
    }
}

fn placeholders(count: usize) -> String {
    vec!["?"; count].join(",")
}

fn firefox_sql(names: usize) -> String {
    format!(
        "SELECT name, value, path, expiry, isSecure, isHttpOnly FROM moz_cookies \
         WHERE host = '{COOKIE_HOST}' AND originAttributes = '' AND name IN ({})",
        placeholders(names)
    )
}

fn chromium_sql(names: usize) -> String {
    format!(
        "SELECT name, value, path, expires_utc, is_secure, is_httponly, encrypted_value FROM cookies \
         WHERE host_key = '{COOKIE_HOST}' AND name IN ({})",
        placeholders(names)
    )
}

fn open_copy(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}

pub fn read(store: &CookieStore, access: KeyringAccess) -> Result<Vec<Cookie>> {
    match store {
        CookieStore::Firefox { profile } => {
            read_firefox(&profile.join("cookies.sqlite"), &YOUTUBE_MUSIC_COOKIES)
        }
        CookieStore::Chromium { db, keyring } => read_chromium(db, *keyring, access),
    }
}

fn read_firefox(db: &Path, names: &[&str]) -> Result<Vec<Cookie>> {
    let scratch = Scratch::new()?;
    let connection = open_copy(&scratch.copy_of(db)?)?;
    let mut statement = connection.prepare(&firefox_sql(names.len()))?;
    let rows = statement.query_map(params_from_iter(names), |row| {
        let expiry: i64 = row.get("expiry")?;
        Ok(Cookie {
            name: row.get("name")?,
            value: row.get("value")?,
            path: row.get("path")?,
            expires: if expiry > MILLIS_EXPIRY_FLOOR {
                expiry / MILLIS_PER_SEC
            } else {
                expiry
            },
            secure: row.get("isSecure")?,
            http_only: row.get("isHttpOnly")?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn derive_key(password: &[u8]) -> [u8; CHROMIUM_KEY_LEN] {
    let mut key = [0_u8; CHROMIUM_KEY_LEN];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, CHROMIUM_SALT, 1, &mut key);
    key
}

fn decrypt_with(key: &[u8; CHROMIUM_KEY_LEN], ciphertext: &[u8]) -> Result<Vec<u8>> {
    cbc::Decryptor::<Aes128>::new_from_slices(key, &CHROMIUM_IV)
        .map_err(|error| eyre!("bad cookie key: {error}"))?
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .map_err(|error| eyre!("cookie decryption failed: {error}"))
}

#[derive(Debug, Clone, Copy)]
enum HostHash {
    Prefixed,
    Plain,
}

struct Decryptor {
    v10: [u8; CHROMIUM_KEY_LEN],
    v11: Option<[u8; CHROMIUM_KEY_LEN]>,
    keyring: Keyring,
    access: KeyringAccess,
    host_hash: HostHash,
}

impl Decryptor {
    fn new(keyring: Keyring, access: KeyringAccess, host_hash: HostHash) -> Self {
        Self {
            v10: derive_key(CHROMIUM_V10_PASSWORD),
            v11: None,
            keyring,
            access,
            host_hash,
        }
    }

    fn decrypt(&mut self, blob: &[u8]) -> Result<String> {
        let (version, ciphertext) = blob
            .split_at_checked(CHROMIUM_PREFIX_LEN)
            .unwrap_or_default();
        let key = match version {
            b"v10" => self.v10,
            b"v11" => self.v11_key()?,
            _ => bail!("unsupported cookie encryption (not v10/v11)"),
        };
        let plain = decrypt_with(&key, ciphertext)?;
        let value = match self.host_hash {
            HostHash::Prefixed => plain.get(CHROMIUM_HASH_PREFIX_LEN..).unwrap_or_default(),
            HostHash::Plain => &plain,
        };
        Ok(String::from_utf8(value.to_vec())?)
    }

    fn v11_key(&mut self) -> Result<[u8; CHROMIUM_KEY_LEN]> {
        if let Some(key) = self.v11 {
            return Ok(key);
        }
        if self.access == KeyringAccess::Silent {
            return Err(KeyringNeeded.into());
        }
        let key = derive_key(keyring_password(self.keyring)?.as_bytes());
        self.v11 = Some(key);
        Ok(key)
    }
}

fn chromium_cookie(row: &Row<'_>, decryptor: &mut Decryptor) -> Result<Cookie> {
    let blob: Vec<u8> = row.get("encrypted_value")?;
    let value = if blob.is_empty() {
        row.get("value")?
    } else {
        decryptor.decrypt(&blob)?
    };
    let micros: i64 = row.get("expires_utc")?;
    Ok(Cookie {
        name: row.get("name")?,
        value,
        path: row.get("path")?,
        expires: if micros == 0 {
            0
        } else {
            micros / MICROS_PER_SEC - WINDOWS_TO_UNIX_SECS
        },
        secure: row.get("is_secure")?,
        http_only: row.get("is_httponly")?,
    })
}

fn read_chromium(db: &Path, keyring: Keyring, access: KeyringAccess) -> Result<Vec<Cookie>> {
    let scratch = Scratch::new()?;
    let connection = open_copy(&scratch.copy_of(db)?)?;
    let version: i64 = connection
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0);
    let mut decryptor = Decryptor::new(
        keyring,
        access,
        if version >= CHROMIUM_HASH_PREFIX_SINCE {
            HostHash::Prefixed
        } else {
            HostHash::Plain
        },
    );
    let mut statement = connection.prepare(&chromium_sql(YOUTUBE_MUSIC_COOKIES.len()))?;
    let mut rows = statement.query(params_from_iter(YOUTUBE_MUSIC_COOKIES))?;
    let mut cookies = Vec::new();
    while let Some(row) = rows.next()? {
        cookies.push(chromium_cookie(row, &mut decryptor)?);
    }
    Ok(cookies)
}

fn run_tool(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .wrap_err_with(|| format!("`{program}` is not installed or could not run"))?;
    let secret = String::from_utf8(output.stdout)?;
    let secret = secret.trim_end_matches('\n');
    if !output.status.success() || secret.is_empty() {
        bail!("`{program}` found no storage password");
    }
    Ok(secret.to_owned())
}

fn kwallet_password(keyring: Keyring) -> Result<String> {
    run_tool(
        "kwallet-query",
        &[
            "--folder",
            keyring.wallet_folder,
            "--read-password",
            keyring.entry,
            KWALLET_DEFAULT_WALLET,
        ],
    )
}

fn secret_service_password(keyring: Keyring) -> Result<String> {
    run_tool(
        "secret-tool",
        &["lookup", "application", keyring.application],
    )
}

fn keyring_password(keyring: Keyring) -> Result<String> {
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.contains("KDE"));
    let (first, second): (KeyringReader, KeyringReader) = if kde {
        (kwallet_password, secret_service_password)
    } else {
        (secret_service_password, kwallet_password)
    };
    first(keyring).or_else(|first_error| {
        second(keyring).wrap_err_with(|| {
            format!("no keyring gave the browser's storage password ({first_error})")
        })
    })
}

#[cfg(test)]
mod tests {
    use aes::Aes128;
    use cbc::cipher::BlockEncryptMut as _;
    use cbc::cipher::block_padding::Pkcs7;

    use super::*;

    fn encrypt(version: &[u8], key: &[u8; CHROMIUM_KEY_LEN], plain: &[u8]) -> Vec<u8> {
        let body = cbc::Encryptor::<Aes128>::new_from_slices(key, &CHROMIUM_IV)
            .map(|encryptor| encryptor.encrypt_padded_vec_mut::<Pkcs7>(plain))
            .unwrap_or_default();
        [version, &body].concat()
    }

    fn keyring() -> Keyring {
        Keyring {
            wallet_folder: "Test Keys",
            entry: "Test Safe Storage",
            application: "test",
        }
    }

    #[test]
    fn v10_blob_decrypts_with_the_peanuts_key() {
        let blob = encrypt(b"v10", &derive_key(b"peanuts"), b"secret-value");
        let mut decryptor = Decryptor::new(keyring(), KeyringAccess::Prompt, HostHash::Plain);
        assert_eq!(
            decryptor.decrypt(&blob).ok().as_deref(),
            Some("secret-value")
        );
    }

    #[test]
    fn host_hash_prefix_is_stripped_for_new_databases() {
        let plain = [&[0_u8; CHROMIUM_HASH_PREFIX_LEN][..], b"value"].concat();
        let blob = encrypt(b"v10", &derive_key(b"peanuts"), &plain);
        let mut decryptor = Decryptor::new(keyring(), KeyringAccess::Prompt, HostHash::Prefixed);
        assert_eq!(decryptor.decrypt(&blob).ok().as_deref(), Some("value"));
    }

    #[test]
    fn v11_blob_uses_the_keyring_password_key() {
        let key = derive_key(b"from-keyring");
        let blob = encrypt(b"v11", &key, b"keyring-value");
        let mut decryptor = Decryptor::new(keyring(), KeyringAccess::Prompt, HostHash::Plain);
        decryptor.v11 = Some(key);
        assert_eq!(
            decryptor.decrypt(&blob).ok().as_deref(),
            Some("keyring-value")
        );
    }

    #[test]
    fn silent_access_never_reaches_the_keyring() {
        let blob = encrypt(b"v11", &derive_key(b"from-keyring"), b"value");
        let mut decryptor = Decryptor::new(keyring(), KeyringAccess::Silent, HostHash::Plain);
        let error = decryptor.decrypt(&blob).err();
        assert!(
            error.is_some_and(|error| error.downcast_ref::<KeyringNeeded>().is_some()),
            "v11 without permission must report KeyringNeeded"
        );
    }

    #[test]
    fn unknown_prefix_is_rejected() {
        let mut decryptor = Decryptor::new(keyring(), KeyringAccess::Prompt, HostHash::Plain);
        assert!(
            decryptor.decrypt(b"v99xxxx").is_err(),
            "v99 is not supported"
        );
    }

    #[test]
    fn sql_filters_host_and_names_in_the_query_itself() {
        for sql in [firefox_sql(3), chromium_sql(3)] {
            assert!(sql.contains(COOKIE_HOST), "host filter missing in {sql}");
            assert!(
                sql.contains("name IN (?,?,?)"),
                "name filter missing in {sql}"
            );
        }
    }
}
