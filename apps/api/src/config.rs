// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;

use crate::auth::signup_code_digest;
use crate::constants::{
    DEFAULT_MAX_ACCOUNT_BYTES, DEFAULT_MAX_BACKUP_BYTES, DEFAULT_MAX_COMPLETE_BACKUPS_PER_ACCOUNT,
    DEFAULT_MAX_PENDING_BACKUPS_PER_ACCOUNT, DEFAULT_MIN_BACKUP_INTERVAL_SECS,
    DEFAULT_OPEN_SIGNUPS, DEFAULT_OWN_CERTIFICATE, DEFAULT_STALE_PENDING_BACKUP_SECS,
    MAX_COMPLETE_BACKUPS_PER_ACCOUNT, MAX_SIGNUP_CODE_BYTES, MIN_SECRET_CHARS,
    MIN_SIGNUP_CODE_CHARS, UNSTARTED_UPLOAD_SECS,
};
use crate::error::AppError;
use crate::limits::AddressRange;

/// Backup limits apply to every account alike. They only exist to stop abuse.
#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub database_url: String,
    pub backup_root: PathBuf,
    pub access_token_secret: String,
    pub refresh_token_pepper: String,
    /// Keys the hashes the server keeps of what it must not keep as typed,
    /// like the names wrong passwords were tried at, and the made-up
    /// settings of names that belong to no account.
    pub hash_secret: String,
    /// Whether the server answers over https with a certificate of its own.
    pub own_certificate: bool,
    /// The reverse proxies whose `X-Forwarded-For` names the client, by
    /// their address as the server sees it. None unless the operator
    /// lists them, as any other could make that header up.
    pub trusted_proxies: Vec<AddressRange>,
    /// Whether the server takes new accounts at all.
    pub open_signups: bool,
    /// The digest of the code new accounts need, when the operator set one.
    pub signup_code_digest: Option<[u8; 32]>,
    /// Accounts past which the server takes no new ones, when the operator
    /// set a number.
    pub max_accounts: Option<i64>,
    pub max_backup_bytes: i64,
    /// Backups and artwork of one account together.
    pub max_account_bytes: i64,
    pub max_pending_backups_per_account: i64,
    /// Older complete backups beyond this count are rotated out after each new upload.
    pub max_complete_backups_per_account: i64,
    pub min_backup_interval_secs: i64,
    /// How long an unfinished upload and artwork no backup refers to may
    /// wait. Never shorter than an upload may pause, or the server would
    /// drop a backup that is still coming in.
    pub stale_pending_backup_secs: i64,
}

/// Settings an earlier server read that this one leaves alone, each with
/// why, which the server says at its start while one is set.
const RETIRED_SETTINGS: [(&str, &str); 1] = [(
    "VAULTIME_REFRESH_REUSE_GRACE_SECONDS",
    "a renewal whose answer got lost now renews again for as long as the token it handed out was never used, so it needs no grace",
)];

impl Config {
    pub fn from_env() -> Result<Self, AppError> {
        Self::read(&Vars(&|name| env::var(name)))
    }

    /// What the server says of each setting of `RETIRED_SETTINGS` that is set.
    pub fn retired_settings() -> Vec<String> {
        retired(&Vars(&|name| env::var(name)))
    }

    fn read(vars: &Vars<'_>) -> Result<Self, AppError> {
        let access_token_secret = vars.secret("VAULTIME_ACCESS_TOKEN_SECRET")?;
        let refresh_token_pepper = vars.secret("VAULTIME_REFRESH_TOKEN_PEPPER")?;
        let hash_secret = vars.secret("VAULTIME_HASH_SECRET")?;
        // One value in two places would let a secret that leaked through one
        // use undo the other as well.
        if access_token_secret == refresh_token_pepper
            || hash_secret == access_token_secret
            || hash_secret == refresh_token_pepper
        {
            return Err(AppError::configuration(
                "VAULTIME_ACCESS_TOKEN_SECRET, VAULTIME_REFRESH_TOKEN_PEPPER and VAULTIME_HASH_SECRET each need a value of their own",
            ));
        }
        Ok(Self {
            bind: vars
                .required("VAULTIME_API_BIND")?
                .parse()
                .map_err(|error| {
                    AppError::configuration(format!("invalid VAULTIME_API_BIND value: {error}"))
                })?,
            database_url: vars.required("VAULTIME_DATABASE_URL")?,
            backup_root: PathBuf::from(vars.required("VAULTIME_BACKUP_ROOT")?),
            access_token_secret,
            refresh_token_pepper,
            hash_secret,
            own_certificate: vars.boolean("VAULTIME_OWN_CERTIFICATE", DEFAULT_OWN_CERTIFICATE)?,
            trusted_proxies: vars.address_ranges("VAULTIME_TRUSTED_PROXIES")?,
            open_signups: vars.boolean("VAULTIME_OPEN_SIGNUPS", DEFAULT_OPEN_SIGNUPS)?,
            signup_code_digest: vars.signup_code("VAULTIME_SIGNUP_CODE")?,
            max_accounts: parse_max_accounts(
                "VAULTIME_MAX_ACCOUNTS",
                vars.get("VAULTIME_MAX_ACCOUNTS"),
            )?,
            max_backup_bytes: vars.number(
                "VAULTIME_MAX_BACKUP_BYTES",
                DEFAULT_MAX_BACKUP_BYTES,
                1,
            )?,
            max_account_bytes: vars.number(
                "VAULTIME_MAX_ACCOUNT_BYTES",
                DEFAULT_MAX_ACCOUNT_BYTES,
                1,
            )?,
            max_pending_backups_per_account: vars.number(
                "VAULTIME_MAX_PENDING_BACKUPS_PER_ACCOUNT",
                DEFAULT_MAX_PENDING_BACKUPS_PER_ACCOUNT,
                1,
            )?,
            max_complete_backups_per_account: vars.number_up_to(
                "VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT",
                DEFAULT_MAX_COMPLETE_BACKUPS_PER_ACCOUNT,
                1,
                MAX_COMPLETE_BACKUPS_PER_ACCOUNT,
            )?,
            min_backup_interval_secs: vars.number(
                "VAULTIME_MIN_BACKUP_INTERVAL_SECONDS",
                DEFAULT_MIN_BACKUP_INTERVAL_SECS,
                0,
            )?,
            stale_pending_backup_secs: vars.number(
                "VAULTIME_STALE_PENDING_BACKUP_SECONDS",
                DEFAULT_STALE_PENDING_BACKUP_SECS,
                UNSTARTED_UPLOAD_SECS,
            )?,
        })
    }
}

/// `Config::retired_settings` of `vars`.
fn retired(vars: &Vars<'_>) -> Vec<String> {
    RETIRED_SETTINGS
        .iter()
        .filter(|(name, _)| !matches!(vars.get(name), Err(env::VarError::NotPresent)))
        .map(|(name, why)| format!("{name} no longer does anything, remove it from .env: {why}"))
        .collect()
}

/// Where the settings come from: the environment, or a test's list.
struct Vars<'a>(&'a dyn Fn(&str) -> Result<String, env::VarError>);

impl Vars<'_> {
    fn get(&self, name: &str) -> Result<String, env::VarError> {
        (self.0)(name)
    }

    fn required(&self, name: &str) -> Result<String, AppError> {
        self.get(name)
            .map_err(|_| AppError::configuration(format!("missing env var {name}")))
    }

    fn secret(&self, name: &str) -> Result<String, AppError> {
        let value = self.get(name).map_err(|_| {
            AppError::configuration(format!(
                "missing env var {name}, set it to a random value of its own, such as one from openssl rand -hex 32"
            ))
        })?;
        check_secret(name, value)
    }

    fn signup_code(&self, name: &str) -> Result<Option<[u8; 32]>, AppError> {
        match self.get(name) {
            Ok(code) => parse_signup_code(name, &code),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => {
                Err(AppError::configuration(format!("invalid env var {name}")))
            }
        }
    }

    fn number(&self, name: &str, default: i64, min: i64) -> Result<i64, AppError> {
        let value = match self.get(name) {
            Ok(value) => value.parse::<i64>().map_err(|error| {
                AppError::configuration(format!("invalid {name} value: {error}"))
            })?,
            Err(env::VarError::NotPresent) => default,
            Err(env::VarError::NotUnicode(_)) => {
                return Err(AppError::configuration(format!("invalid env var {name}")));
            }
        };

        if value < min {
            return Err(AppError::configuration(format!(
                "{name} must be at least {min}"
            )));
        }

        Ok(value)
    }

    /// `number`, which also takes no more than `max`.
    fn number_up_to(&self, name: &str, default: i64, min: i64, max: i64) -> Result<i64, AppError> {
        let value = self.number(name, default, min)?;
        if value > max {
            return Err(AppError::configuration(format!(
                "{name} must be at most {max}"
            )));
        }
        Ok(value)
    }

    fn boolean(&self, name: &str, default: bool) -> Result<bool, AppError> {
        parse_bool(name, self.get(name), default)
    }

    /// Addresses and ranges apart by commas or spaces. Unset or empty
    /// means none.
    fn address_ranges(&self, name: &str) -> Result<Vec<AddressRange>, AppError> {
        let value = match self.get(name) {
            Ok(value) => value,
            Err(env::VarError::NotPresent) => return Ok(Vec::new()),
            Err(env::VarError::NotUnicode(_)) => {
                return Err(AppError::configuration(format!("invalid env var {name}")));
            }
        };
        value
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                entry
                    .parse()
                    .map_err(|error| AppError::configuration(format!("{name}: {error}")))
            })
            .collect()
    }
}

/// A short secret would sign tokens someone could guess.
fn check_secret(name: &str, value: String) -> Result<String, AppError> {
    if value.chars().count() < MIN_SECRET_CHARS {
        return Err(AppError::configuration(format!(
            "{name} must be at least {MIN_SECRET_CHARS} characters long"
        )));
    }
    Ok(value)
}

/// An empty value means no code, as `.env.example` ships it. A short code
/// could be guessed, and one longer than the app sends could never be
/// typed in.
fn parse_signup_code(name: &str, code: &str) -> Result<Option<[u8; 32]>, AppError> {
    let code = code.trim();
    if code.is_empty() {
        return Ok(None);
    }
    let length = code.chars().count();
    if length < MIN_SIGNUP_CODE_CHARS {
        return Err(AppError::configuration(format!(
            "{name} must be at least {MIN_SIGNUP_CODE_CHARS} characters long"
        )));
    }
    if code.len() > MAX_SIGNUP_CODE_BYTES {
        return Err(AppError::configuration(format!(
            "{name} must be at most {MAX_SIGNUP_CODE_BYTES} bytes long, as Vaultime sends none longer"
        )));
    }
    Ok(Some(signup_code_digest(code)))
}

/// Unset or empty means no cap. A cap counts the accounts that exist, so
/// zero would close the server and is refused like any number below one.
fn parse_max_accounts(
    name: &str,
    value: Result<String, env::VarError>,
) -> Result<Option<i64>, AppError> {
    let value = match value {
        Ok(value) if value.trim().is_empty() => return Ok(None),
        Ok(value) => value,
        Err(env::VarError::NotPresent) => return Ok(None),
        Err(env::VarError::NotUnicode(_)) => {
            return Err(AppError::configuration(format!("invalid env var {name}")));
        }
    };
    match value.trim().parse::<i64>() {
        Ok(max) if max >= 1 => Ok(Some(max)),
        _ => Err(AppError::configuration(format!(
            "{name} must be a number of accounts, at least 1"
        ))),
    }
}

/// Takes only `true` or `false`, so a misspelled value stops the start
/// instead of being read as either.
fn parse_bool(
    name: &str,
    value: Result<String, env::VarError>,
    default: bool,
) -> Result<bool, AppError> {
    match value.as_deref() {
        Ok("true") => Ok(true),
        Ok("false") => Ok(false),
        Err(env::VarError::NotPresent) => Ok(default),
        _ => Err(AppError::configuration(format!(
            "{name} must be true or false"
        ))),
    }
}

#[cfg(test)]
impl Config {
    /// Nothing listens at the database address, so a test that reaches the
    /// database fails.
    pub fn for_tests() -> Self {
        Self {
            bind: "127.0.0.1:0".parse().expect("a valid address"),
            database_url: "postgres://vaultime@127.0.0.1:1/vaultime".into(),
            backup_root: env::temp_dir(),
            access_token_secret: "test-access-secret".into(),
            refresh_token_pepper: "test-pepper".into(),
            hash_secret: "test-hash-secret".into(),
            own_certificate: false,
            // The tests send as a proxy on this machine.
            trusted_proxies: vec!["127.0.0.1".parse().expect("an address")],
            open_signups: false,
            signup_code_digest: None,
            max_accounts: None,
            max_backup_bytes: 1024,
            // Room for a few images, as each takes a block.
            max_account_bytes: 16 * crate::constants::IMAGE_BLOCK_BYTES,
            max_pending_backups_per_account: 1,
            max_complete_backups_per_account: 30,
            min_backup_interval_secs: 900,
            stale_pending_backup_secs: 3600,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a server needs to start, each secret of its own.
    fn required() -> Vec<(&'static str, String)> {
        vec![
            ("VAULTIME_API_BIND", "127.0.0.1:8080".into()),
            (
                "VAULTIME_DATABASE_URL",
                "postgres://vaultime@db/vaultime".into(),
            ),
            ("VAULTIME_BACKUP_ROOT", "/data".into()),
            ("VAULTIME_ACCESS_TOKEN_SECRET", "a".repeat(MIN_SECRET_CHARS)),
            (
                "VAULTIME_REFRESH_TOKEN_PEPPER",
                "p".repeat(MIN_SECRET_CHARS),
            ),
            ("VAULTIME_HASH_SECRET", "h".repeat(MIN_SECRET_CHARS)),
        ]
    }

    fn read(set: &[(&'static str, String)]) -> Result<Config, AppError> {
        let lookup = |name: &str| {
            set.iter()
                .find(|(set_name, _)| *set_name == name)
                .map(|(_, value)| value.clone())
                .ok_or(env::VarError::NotPresent)
        };
        Config::read(&Vars(&lookup))
    }

    #[test]
    fn retired_setting_says_so() {
        let lookup = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                set.iter()
                    .find(|(set_name, _)| *set_name == name)
                    .map(|(_, value)| (*value).to_owned())
                    .ok_or(env::VarError::NotPresent)
            }
        };
        assert!(retired(&Vars(&lookup(&[]))).is_empty());
        let said = retired(&Vars(&lookup(&[(
            "VAULTIME_REFRESH_REUSE_GRACE_SECONDS",
            "0",
        )])));
        assert_eq!(said.len(), 1);
        assert!(
            said[0].starts_with("VAULTIME_REFRESH_REUSE_GRACE_SECONDS no longer does anything")
        );
    }

    #[test]
    fn starts_with_every_secret_set() {
        let config = read(&required()).unwrap();
        assert_eq!(config.hash_secret, "h".repeat(MIN_SECRET_CHARS));
        assert!(!config.open_signups);
    }

    #[test]
    fn missing_secret_says_how() {
        let mut set = required();
        set.retain(|(name, _)| *name != "VAULTIME_REFRESH_TOKEN_PEPPER");
        assert!(matches!(
            read(&set),
            Err(AppError::Configuration(message))
                if message.ends_with("such as one from openssl rand -hex 32")
        ));
    }

    #[test]
    fn hash_secret_required() {
        let mut set = required();
        set.retain(|(name, _)| *name != "VAULTIME_HASH_SECRET");
        assert!(matches!(
            read(&set),
            Err(AppError::Configuration(message))
                if message.starts_with("missing env var VAULTIME_HASH_SECRET, set it")
        ));
    }

    #[test]
    fn each_secret_is_its_own() {
        for (from, to) in [
            (
                "VAULTIME_ACCESS_TOKEN_SECRET",
                "VAULTIME_REFRESH_TOKEN_PEPPER",
            ),
            ("VAULTIME_ACCESS_TOKEN_SECRET", "VAULTIME_HASH_SECRET"),
            ("VAULTIME_REFRESH_TOKEN_PEPPER", "VAULTIME_HASH_SECRET"),
        ] {
            let mut set = required();
            let copied = set
                .iter()
                .find(|(name, _)| *name == from)
                .unwrap()
                .1
                .clone();
            set.retain(|(name, _)| *name != to);
            set.push((to, copied));
            assert!(
                matches!(
                    read(&set),
                    Err(AppError::Configuration(message)) if message.ends_with("each need a value of their own")
                ),
                "{from} as {to}"
            );
        }
    }

    #[test]
    fn only_listed_proxies_trusted() {
        assert!(read(&required()).unwrap().trusted_proxies.is_empty());
        let mut set = required();
        set.push((
            "VAULTIME_TRUSTED_PROXIES",
            " 172.16.231.2, fd00::/8 10.0.0.0/8,".into(),
        ));
        let listed: Vec<String> = read(&set)
            .unwrap()
            .trusted_proxies
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(listed, ["172.16.231.2", "fd00::/8", "10.0.0.0/8"]);
        set.pop();
        set.push(("VAULTIME_TRUSTED_PROXIES", "caddy".into()));
        assert!(matches!(
            read(&set),
            Err(AppError::Configuration(message)) if message.starts_with("VAULTIME_TRUSTED_PROXIES: caddy")
        ));
    }

    #[test]
    fn stale_age_covers_pauses() {
        let name = "VAULTIME_STALE_PENDING_BACKUP_SECONDS";
        let stale = |value: &str| {
            let mut set = required();
            set.push((name, value.into()));
            read(&set).map(|config| config.stale_pending_backup_secs)
        };
        let shortest = UNSTARTED_UPLOAD_SECS.to_string();
        assert_eq!(stale(&shortest).unwrap(), UNSTARTED_UPLOAD_SECS);
        for refused in ["0", "1"] {
            assert!(
                matches!(stale(refused), Err(AppError::Configuration(message)) if message.starts_with(name)),
                "{refused}"
            );
        }
    }

    #[test]
    fn kept_backups_capped() {
        let name = "VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT";
        let kept = |value: String| {
            let mut set = required();
            set.push((name, value));
            read(&set).map(|config| config.max_complete_backups_per_account)
        };
        let most = MAX_COMPLETE_BACKUPS_PER_ACCOUNT;
        assert_eq!(kept(most.to_string()).unwrap(), most);
        assert!(matches!(
            kept((most + 1).to_string()),
            Err(AppError::Configuration(message)) if message == format!("{name} must be at most {most}")
        ));
        assert!(kept("0".into()).is_err());
    }

    #[test]
    fn signups_open_only_on_true() {
        // Unset is closed, and any text but true or false is refused.
        let open_signups = |value: Result<&str, env::VarError>| {
            parse_bool(
                "VAULTIME_OPEN_SIGNUPS",
                value.map(str::to_owned),
                DEFAULT_OPEN_SIGNUPS,
            )
        };
        assert!(open_signups(Ok("true")).unwrap());
        assert!(!open_signups(Ok("false")).unwrap());
        assert!(!open_signups(Err(env::VarError::NotPresent)).unwrap());
        for invalid in ["", "yes", "TRUE", " true"] {
            assert!(
                matches!(open_signups(Ok(invalid)), Err(AppError::Configuration(_))),
                "{invalid:?} was taken"
            );
        }
    }

    #[test]
    fn signup_code_optional_never_short() {
        // A blank code means none, and spaces around one are trimmed.
        let name = "VAULTIME_SIGNUP_CODE";
        assert_eq!(parse_signup_code(name, "").unwrap(), None);
        assert_eq!(parse_signup_code(name, "   ").unwrap(), None);
        let code = "c".repeat(MIN_SIGNUP_CODE_CHARS);
        assert_eq!(
            parse_signup_code(name, &format!(" {code} ")).unwrap(),
            Some(signup_code_digest(&code))
        );
        assert!(matches!(
            parse_signup_code(name, &"c".repeat(MIN_SIGNUP_CODE_CHARS - 1)),
            Err(AppError::Configuration(message)) if message.starts_with(name)
        ));
    }

    #[test]
    fn long_signup_code_refused() {
        let name = "VAULTIME_SIGNUP_CODE";
        // Bytes count, as the app counts them, two for each of these.
        let longest = "\u{e9}".repeat(MAX_SIGNUP_CODE_BYTES / 2);
        assert!(parse_signup_code(name, &longest).unwrap().is_some());
        assert!(matches!(
            parse_signup_code(name, &format!("{longest}c")),
            Err(AppError::Configuration(message)) if message.contains("at most")
        ));
    }

    #[test]
    fn account_cap_optional_and_positive() {
        // Unset or blank means no cap, and zero or a fraction is refused.
        let name = "VAULTIME_MAX_ACCOUNTS";
        let cap =
            |value: Result<&str, env::VarError>| parse_max_accounts(name, value.map(str::to_owned));
        assert_eq!(cap(Err(env::VarError::NotPresent)).unwrap(), None);
        assert_eq!(cap(Ok("")).unwrap(), None);
        assert_eq!(cap(Ok(" 3 ")).unwrap(), Some(3));
        for invalid in ["0", "-2", "three", "2.5"] {
            assert!(
                matches!(cap(Ok(invalid)), Err(AppError::Configuration(message)) if message.starts_with(name)),
                "{invalid:?} was taken"
            );
        }
    }

    #[test]
    fn secrets_need_their_minimum_length() {
        let name = "VAULTIME_ACCESS_TOKEN_SECRET";
        let long_enough = "s".repeat(MIN_SECRET_CHARS);
        assert_eq!(
            check_secret(name, long_enough.clone()).unwrap(),
            long_enough
        );
        for short in [String::new(), "s".repeat(MIN_SECRET_CHARS - 1)] {
            assert!(matches!(
                check_secret(name, short),
                Err(AppError::Configuration(message)) if message.starts_with(name)
            ));
        }
    }
}
