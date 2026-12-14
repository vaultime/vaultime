// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

mod auth;
mod challenges;
mod config;
mod connections;
mod constants;
mod error;
mod failures;
mod files;
mod keys;
mod limits;
mod models;
mod replay;
mod requests;
mod routes;
#[cfg(all(test, feature = "db-tests"))]
mod testing;
mod tls;

use std::io::IsTerminal;
use std::sync::Arc;

use config::Config;
use constants::DB_MAX_CONNECTIONS;
use error::AppError;
use limits::Limits;
use requests::Deadlines;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: PgPool,
    pub limits: Arc<Limits>,
}

#[tokio::main]
async fn main() -> Result<(), AppError> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("vaultime_api=info,tower_http=info")),
        )
        // Color codes only clutter docker logs and journals.
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    let config = Arc::new(Config::from_env()?);
    for retired in Config::retired_settings() {
        warn!("{retired}");
    }

    // Signals count from the start. As PID 1 in a container the server
    // would ignore them otherwise while it waits for its database.
    let mut shutdown = Box::pin(shutdown_signal());
    let (state, listener) = tokio::select! {
        started = start(config) => started?,
        () = &mut shutdown => return Ok(()),
    };
    limits::spawn_pruning(Arc::clone(&state.limits));
    routes::spawn_maintenance(state.clone());
    routes::spawn_sweep(state.clone());

    let code_set = state.config.signup_code_digest.is_some();
    info!(
        "vaultime-api listening on {}, sign-ups {}",
        listener.local_addr()?,
        match (state.config.open_signups, code_set) {
            (false, _) => "closed",
            (true, true) => "open with a sign-up code",
            (true, false) => "open to anyone",
        }
    );
    if let (true, Some(max)) = (state.config.open_signups, state.config.max_accounts) {
        info!("the server takes up to {max} accounts");
    }
    let proxies = &state.config.trusted_proxies;
    if !state.config.own_certificate && !proxies.is_empty() {
        let listed: Vec<String> = proxies.iter().map(ToString::to_string).collect();
        info!(
            "the address of each player comes from X-Forwarded-For of {}",
            listed.join(", ")
        );
    }
    if state.config.open_signups && !code_set {
        warn!(
            "anyone who reaches this server can create an account, set VAULTIME_SIGNUP_CODE to let in only people who know it"
        );
    }

    let router = routes::router(state.clone());
    if state.config.own_certificate {
        let own = tls::own_certificate(&state.config.backup_root)?;
        info!(
            "answering over https with its own certificate, whose fingerprint players compare: {}",
            own.fingerprint
        );
        let listener = tls::TlsListener::new(listener, own.config);
        requests::serve(listener, router, Deadlines::direct(), shutdown).await;
    } else {
        let proxies = state.config.trusted_proxies.clone();
        let listener = connections::PlainListener::new(listener, proxies);
        requests::serve(listener, router, Deadlines::proxied(), shutdown).await;
    }

    Ok(())
}

/// Connects to the database, brings its schema up to date and takes the port.
async fn start(config: Arc<Config>) -> Result<(AppState, TcpListener), AppError> {
    files::make_folder(&config.backup_root, None).await?;

    let db = PgPoolOptions::new()
        .max_connections(DB_MAX_CONNECTIONS)
        .connect(&config.database_url)
        .await?;

    // A release rolled back after a newer one ran keeps working, since
    // migrations only add or drop what no release reads. The exceptions are
    // 0008, which removed what the hosted beta needed, and 0010, which named
    // accounts by a username.
    let mut migrator = sqlx::migrate!();
    migrator.set_ignore_missing(true);
    migrator.run(&db).await?;

    let listener = TcpListener::bind(config.bind).await?;
    let state = AppState {
        config,
        db,
        limits: Arc::new(Limits::new()),
    };
    Ok((state, listener))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[cfg(test)]
impl AppState {
    /// The pool connects only once a request uses it.
    pub fn for_tests(config: Config) -> Self {
        Self {
            db: PgPoolOptions::new()
                .connect_lazy(&config.database_url)
                .expect("the test database address parses"),
            config: Arc::new(config),
            limits: Arc::new(Limits::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    /// Checksums that databases recorded for each shipped migration. sqlx
    /// refuses to start once one changes, line endings included.
    const APPLIED: &[(i64, &str)] = &[
        (
            1,
            "e92b3daac42b4fe2baa7a858e9ce1b332068fcc7850eea3c171deead15c8f0be073c4a3a538176dd732707d13216eb83",
        ),
        (
            2,
            "674f0f38eec20b32c67f5f1cb7b8a2aa4af007d5ccae79c64568ef6a9c7b8633435e95201305fa7891a19adaa8c6532d",
        ),
        (
            3,
            "2135971a75776eaeeaf9c191428d840d11d552c609e48ad8b3813f6076af35d683c197d5790d59a67093c33d6492ca55",
        ),
        (
            4,
            "e390d4a743d6ffe0257bfb2aa11992788ab85f4580462c63f93249b2ab4b3d8ee60f7d39e9e7b3955cfbc9e5f5992c68",
        ),
        (
            5,
            "08520b6eba886012668100ec200a50dae20008915215da28bc9c1cb7747a6239c0b10a1447d0f33db883978782dfc366",
        ),
        (
            6,
            "ef36b8b07c2fe5d257df7f8e5d26ec58b72ef092710f2705879457402069d05768100781b02ad1676fc9056e8b848092",
        ),
        (
            7,
            "71b69b8279874626c131101c87ffb17e0e54090a3277f213fe0f24a834892e61789e6e3280fe817ac329a013dffb0757",
        ),
        (
            8,
            "ebbf3ed6c2f84a78cffc846674c0b5f84b2ef808f0238b61f4a132f6f7939008685923cbd22b351e524ba04155294b3b",
        ),
        (
            9,
            "1dfec64b1c5dece7b5f05b3c52e04a1cad86fce6b8da401b00da6d293993c42ab65131fe2de809d21859319c07d8456b",
        ),
        (
            10,
            "13a19cb862adb82a38df86c245ff4c3b3965790e7bba0ec3c4a3b0a2e1272ceb35a6901667f153428aaa7009ed8866af",
        ),
        (
            11,
            "8322d39439d8a0437ecd6a37c1767b728c077e9c10b7309a8974988986e63f56f0bf3ea9621b77eea91fc27fab0cf81f",
        ),
        (
            12,
            "c42ea1436c56596c84837a33c60674d3ae5c46e6488f3aa8d335b07a48cca904e2e41f27075faa21979ca9180e9667ce",
        ),
        (
            13,
            "3431bb43a3fbecf24df6c8312d09e25ae7571f6b8570e47036849758be2827f0256b84f8ff794e84cea625e4c057a9f2",
        ),
        (
            14,
            "e9d3281b0fc3d3ace7e65da3adba4da237ff16e68cc38638e41e13833418d87bce564ed9ec20173d8464c36f8a5ea6f9",
        ),
        (
            15,
            "026e0f8f7a714a9920e5403d8428146fb1db32f59c3fd59224b889fbc6a8a5762a2d8eb6e619a8e1e1bbd355edb38833",
        ),
        (
            16,
            "d6daed8cf899739d2ccd1ceeda83a2a654f95d188c8b97a7ce91c457318751969ea2c65f22ad347a65df310b8ae7e500",
        ),
        (
            17,
            "27f70d556923d4907ed91a2debc75035ef70a021156968ef541655087894e7180f3b69cc69456f35b06d72f2eae6bdcc",
        ),
        (
            18,
            "867b844be9072f055c8b0185ef8f581ec3e1c7b35749bf839aa4ec63ea7df907d5482999bf0c05220533dd8c8e741ed3",
        ),
        (
            19,
            "cb5ca282b196d4d853cec0ae789b31d8c1465bc16c27ee5628aed52ad8e08ed4361ca40eb54b7b06684b8d27acf732a4",
        ),
        (
            20,
            "b8486938fee69a7c665d9fd188f70ed0a8cadffe9dd127dc6de481d692b88759cbc857f84857eb5fcb4ad0d5d8537c34",
        ),
        (
            21,
            "c029b0add717a64d9f8a92aa6bc9aa3a1a5686a359971a2a9ed8795a298fea00bb9b93e96c5c68fcb9192ee15ddeea29",
        ),
        (
            22,
            "fa39b41e128194add977d4d5a8e1f0c2788e49a83740f8eb0f3787d721233acfc7879cd371b6ffaf7413d6ebd4025b00",
        ),
        (
            23,
            "0194aaa88bab78afb91a79e88000eaa45ea3c937b7f829894595fd9fe3f8e77a24f1bbc5bf304d7c3cb0aa28ae3c0fb3",
        ),
        (
            24,
            "6557e1ce3f31705a543f378753f6b16b968417b201a0377145da13d182bfa1250417305df7bca9ebec281ad70a58eeb0",
        ),
        (
            25,
            "d99d88ab1047fc930b39a29c6703272bf4088503c0a204b162edfc5468d7289b3a79bab8ad650e1dcc109c9a4c11a5ff",
        ),
        (
            26,
            "50d4b4115373600352de9c156b41404d8bbb762b9560a97c72f46585dffa22ca4431773b24ac22c53ffcca49650fed18",
        ),
        (
            27,
            "94ac1e65e501ffc45ae3ca65b353be7bc6007615bef5d720d6bebaffe5802539e332b4bf0bfd925ca147722c66c80d20",
        ),
        (
            28,
            "1b9a5698220d956f149305c02a73dbd3fff19e626199e6061a97693f1072def5cee45599a0ecb255456748ae1c7428c6",
        ),
        (
            29,
            "0e663ee24c5b5362c285488636e8f7908cb4f055b4eae2a21cee7e1f6a6f5875a724875686b734440abdcb59220047c6",
        ),
        (
            30,
            "3c6a1baa1a8e2db5f1b69c6769e46a399fd3c00ca2844948aa41379275741141fe56904a531f18af3c84848c9c26cb5b",
        ),
        (
            31,
            "96f24ed9d634227f2503bd322c19ced6d4b20c4a73548ef6e9cfba40bbc1b10bc95e4f480f2c5c6c385d7de9353293ea",
        ),
        (
            32,
            "fea2cacb55de1d92703a5bc3569f7dd55fdff248613f3a3ec21a72473cb10be7c9cca45fd3e55e89a7c38e43f4a91ab8",
        ),
        (
            33,
            "30e18e3b356c7ab9e60d54b3939ed2731fe368e59a497bfc869e73608bf38aedfdfd18584e06be9f006971f58db817de",
        ),
    ];

    #[test]
    fn shipped_migrations_keep_their_bytes() {
        let migrator = sqlx::migrate!();
        for (version, checksum) in APPLIED {
            let migration = migrator
                .iter()
                .find(|migration| migration.version == *version)
                .expect("the migration exists");
            assert_eq!(
                hex::encode(&migration.checksum),
                *checksum,
                "migration {version} changed, databases that ran it would refuse it"
            );
        }
        for migration in migrator.iter() {
            assert!(
                APPLIED
                    .iter()
                    .any(|(version, _)| *version == migration.version),
                "pin the checksum of migration {} here",
                migration.version
            );
        }
    }
}

#[cfg(all(test, feature = "db-tests"))]
mod db_tests {
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::constants::{
        MAX_BACKUP_METADATA_BYTES, MAX_DEVICE_FIELD_CHARS, MAX_SEALED_NAME_CHARS,
    };

    /// The migration that holds rows to the caps the server checks now.
    const WITHIN_CAPS: i64 = 30;

    /// Adds a backup of 0.7 to `account` and returns its id.
    async fn old_backup(db: &PgPool, account: Uuid, label: &str, metadata: &Value) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO cloud_backups (id, account_id, storage_key, checksum, size_bytes,
                 backup_created_at, status, label, metadata_json)
             VALUES ($1, $2, $2::TEXT || '/' || $1::TEXT || '.vaultime.enc', repeat('a', 64), 0,
                 NOW(), 'complete', $3, $4)",
        )
        .bind(id)
        .bind(account)
        .bind(label)
        .bind(metadata)
        .execute(db)
        .await
        .unwrap();
        id
    }

    #[sqlx::test(migrations = false)]
    async fn old_rows_held_to_caps(db: PgPool) {
        // Rows that 0.7 wrote past the caps of this version.
        let migrator = sqlx::migrate!();
        migrator.run_to(WITHIN_CAPS - 1, &db).await.unwrap();
        let account: Uuid = sqlx::query_scalar(
            "INSERT INTO cloud_accounts (username, last_login_at)
             VALUES ('old@example.com', NOW()) RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        // 0.7 took sealed names of up to 512 hex.
        let longest = i32::try_from(MAX_SEALED_NAME_CHARS).unwrap();
        sqlx::query(
            "INSERT INTO cloud_devices (account_id, client_device_id, device_name, platform,
                 app_version, sealed_name)
             VALUES ($1, 'short', 'PC', 'windows', '0.7.1', repeat('a', $2)),
                    ($1, 'long', 'PC', 'windows', '0.7.1', repeat('a', 512))",
        )
        .bind(account)
        .bind(longest)
        .execute(&db)
        .await
        .unwrap();
        // Text past the cap by a little, and a note whose JSONB text is the
        // cap: `{"note": ""}` takes 12 bytes.
        let over = "x".repeat(MAX_BACKUP_METADATA_BYTES);
        let at_cap = json!({ "note": "x".repeat(MAX_BACKUP_METADATA_BYTES - 12) });
        // Numbers a list writes longer than their JSONB text, here at the cap
        // with a note: `{"n": [], "note": ""}` takes 21 bytes.
        let wide = vec!["12345678901234567.5"; 300].join(", ");
        let note = "x".repeat(MAX_BACKUP_METADATA_BYTES - wide.len() - 21);
        let numbers = format!(r#"{{"n": [{wide}], "note": "{note}"}}"#);
        let long_label = "\u{e9}".repeat(MAX_DEVICE_FIELD_CHARS + 1);
        let named = old_backup(
            &db,
            account,
            &long_label,
            &json!({ "source_device_id": "desk", "summary": over }),
        )
        .await;
        let unnamed = old_backup(&db, account, "Evening", &json!({ "summary": over })).await;
        let long_name = old_backup(
            &db,
            account,
            "Evening",
            &json!({ "source_device_id": "d".repeat(MAX_DEVICE_FIELD_CHARS + 1), "summary": over }),
        )
        .await;
        let kept = old_backup(&db, account, "Evening", &at_cap).await;
        // As text, as a number of JSON in Rust would lose its fraction.
        let wider = old_backup(&db, account, "Evening", &json!({})).await;
        let text: i32 = sqlx::query_scalar(
            "UPDATE cloud_backups SET metadata_json = $1::TEXT::JSONB WHERE id = $2
             RETURNING octet_length(metadata_json::TEXT)",
        )
        .bind(&numbers)
        .bind(wider)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(usize::try_from(text).unwrap(), MAX_BACKUP_METADATA_BYTES);

        migrator.run(&db).await.unwrap();

        let row = |id: Uuid| {
            sqlx::query_as::<_, (Option<String>, Value)>(
                "SELECT label, metadata_json FROM cloud_backups WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&db)
        };
        let (label, metadata) = row(named).await.unwrap();
        assert_eq!(label, Some("\u{e9}".repeat(MAX_DEVICE_FIELD_CHARS)));
        assert_eq!(metadata, json!({ "source_device_id": "desk" }));
        assert_eq!(row(unnamed).await.unwrap().1, json!({}));
        assert_eq!(row(long_name).await.unwrap().1, json!({}));
        assert_eq!(row(kept).await.unwrap(), (Some("Evening".into()), at_cap));
        assert_eq!(row(wider).await.unwrap().1, json!({}));
        // Every list writes each row within the cap.
        let listed: Vec<Value> = sqlx::query_scalar("SELECT metadata_json FROM cloud_backups")
            .fetch_all(&db)
            .await
            .unwrap();
        for metadata in listed {
            assert!(serde_json::to_vec(&metadata).unwrap().len() <= MAX_BACKUP_METADATA_BYTES);
        }
        let names: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT client_device_id, sealed_name FROM cloud_devices ORDER BY client_device_id",
        )
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(
            names,
            [
                ("long".to_owned(), None),
                ("short".to_owned(), Some("a".repeat(MAX_SEALED_NAME_CHARS)))
            ]
        );
    }
}
