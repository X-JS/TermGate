//! SQLite persistence for hosts and tunnel definitions.

use std::path::Path;

use rusqlite::{Connection, params};
use thiserror::Error;

use crate::model::{AuthKind, Host, HostStatus, Tunnel, TunnelStatus};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite 错误: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("文件系统错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("不支持的数据库版本 {0}")]
    UnsupportedVersion(i64),
}

pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(path)?;
        Self::init(connection)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(connection: Connection) -> Result<Self, StoreError> {
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 6 {
            return Err(StoreError::UnsupportedVersion(version));
        }
        if version == 0 {
            connection.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS hosts (
                    id INTEGER PRIMARY KEY,
                    alias TEXT NOT NULL UNIQUE,
                    host TEXT NOT NULL,
                    port INTEGER NOT NULL,
                    username TEXT NOT NULL,
                    auth TEXT NOT NULL,
                    key_path TEXT,
                    agent_path TEXT,
                    group_name TEXT NOT NULL DEFAULT '',
                    tags_json TEXT NOT NULL DEFAULT '[]',
                    description TEXT NOT NULL DEFAULT '',
                    proxy_jump_json TEXT NOT NULL DEFAULT '[]',
                    created_at INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0
                );

                CREATE TABLE IF NOT EXISTS tunnels (
                    id INTEGER PRIMARY KEY,
                    host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
                    local_port INTEGER NOT NULL,
                    remote_host TEXT NOT NULL,
                    remote_port INTEGER NOT NULL
                );

                ",
            )?;
        }
        if version < 2 {
            connection.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS groups (
                    name TEXT PRIMARY KEY
                );
                PRAGMA user_version = 2;
                ",
            )?;
        }
        if version < 3 {
            connection.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS secrets (
                    host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
                    kind TEXT NOT NULL,
                    ciphertext BLOB NOT NULL,
                    PRIMARY KEY (host_id, kind)
                );
                PRAGMA user_version = 3;
                ",
            )?;
        }
        if version < 4 {
            connection.execute_batch(
                "
                ALTER TABLE tunnels ADD COLUMN name TEXT NOT NULL DEFAULT '';
                PRAGMA user_version = 4;
                ",
            )?;
        }
        if version < 5 {
            connection.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                PRAGMA user_version = 5;
                ",
            )?;
        }
        if version < 6 {
            connection.execute_batch(
                "
                ALTER TABLE groups ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
                PRAGMA user_version = 6;
                ",
            )?;
        }
        Ok(Self { connection })
    }

    pub fn load_hosts(&self) -> Result<Vec<Host>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT id, alias, host, port, username, auth, key_path, agent_path,
                    group_name, tags_json, description, proxy_jump_json
             FROM hosts ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            let auth_text: String = row.get(5)?;
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, u16>(3)?,
                row.get::<_, String>(4)?,
                auth_text,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, String>(11)?,
            ))
        })?;

        let mut hosts = Vec::new();
        for row in rows {
            let (
                id,
                alias,
                host,
                port,
                username,
                auth,
                key_path,
                agent_path,
                group,
                tags_json,
                description,
                proxy_jump_json,
            ) = row?;
            hosts.push(Host {
                id: id as u64,
                alias,
                host,
                port,
                username,
                auth: AuthKind::parse(&auth).unwrap_or_default(),
                key_path,
                agent_path,
                group,
                tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                description,
                proxy_jump: serde_json::from_str(&proxy_jump_json).unwrap_or_default(),
                password: None,
                passphrase: None,
                status: HostStatus::Disconnected,
            });
        }
        Ok(hosts)
    }

    pub fn load_tunnels(&self) -> Result<Vec<Tunnel>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT id, host_id, local_port, remote_host, remote_port, name
             FROM tunnels ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Tunnel {
                id: row.get::<_, i64>(0)? as u64,
                host_id: row.get::<_, i64>(1)? as u64,
                local_port: row.get::<_, u16>(2)?,
                remote_host: row.get::<_, String>(3)?,
                remote_port: row.get::<_, u16>(4)?,
                name: row.get::<_, String>(5)?,
                status: TunnelStatus::Stopped,
            })
        })?;
        let mut tunnels = Vec::new();
        for row in rows {
            tunnels.push(row?);
        }
        Ok(tunnels)
    }

    /// Encrypted credential blobs, keyed by host and secret kind.
    pub fn load_secrets(&self) -> Result<Vec<(u64, String, Vec<u8>)>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT host_id, kind, ciphertext FROM secrets")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        let mut secrets = Vec::new();
        for row in rows {
            secrets.push(row?);
        }
        Ok(secrets)
    }

    pub fn save_secret(
        &self,
        host_id: u64,
        kind: &str,
        ciphertext: &[u8],
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO secrets (host_id, kind, ciphertext) VALUES (?1, ?2, ?3)
             ON CONFLICT(host_id, kind) DO UPDATE SET ciphertext = excluded.ciphertext",
            params![host_id as i64, kind, ciphertext],
        )?;
        Ok(())
    }

    pub fn delete_secret(&self, host_id: u64, kind: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "DELETE FROM secrets WHERE host_id = ?1 AND kind = ?2",
            params![host_id as i64, kind],
        )?;
        Ok(())
    }

    pub fn load_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT value FROM settings WHERE key = ?1")?;
        let mut rows = statement.query(params![key])?;
        if let Some(row) = rows.next()? {
            return Ok(Some(row.get(0)?));
        }
        Ok(None)
    }

    pub fn save_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.connection.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Write a consistent snapshot of the database to `path`.
    ///
    /// The snapshot is written to a temporary file first so a failed backup
    /// never destroys the previous one.
    pub fn backup_to(&self, path: impl AsRef<Path>) -> Result<(), StoreError> {
        let path = path.as_ref();
        let temp = path.with_extension("bak.tmp");
        if temp.exists() {
            std::fs::remove_file(&temp)?;
        }
        self.connection.execute(
            "VACUUM INTO ?1",
            params![temp.to_string_lossy().into_owned()],
        )?;
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        std::fs::rename(&temp, path)?;
        Ok(())
    }

    pub fn load_groups(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT name FROM groups ORDER BY sort_order, name")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut groups = Vec::new();
        for row in rows {
            groups.push(row?);
        }
        Ok(groups)
    }

    pub fn replace_all(
        &mut self,
        hosts: &[Host],
        tunnels: &[Tunnel],
        groups: &[String],
    ) -> Result<(), StoreError> {
        // Hosts are rewritten wholesale, and the secrets table cascades from
        // hosts, so keep the encrypted blobs in memory and restore the ones
        // whose host still exists.
        let keep: std::collections::HashSet<i64> =
            hosts.iter().map(|host| host.id as i64).collect();
        let secrets = self.load_secrets()?;

        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM tunnels", [])?;
        transaction.execute("DELETE FROM hosts", [])?;
        transaction.execute("DELETE FROM groups", [])?;

        {
            let mut statement = transaction.prepare(
                "INSERT INTO hosts
                 (id, alias, host, port, username, auth, key_path, agent_path,
                  group_name, tags_json, description, proxy_jump_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, 0)",
            )?;
            for host in hosts {
                statement.execute(params![
                    host.id as i64,
                    host.alias,
                    host.host,
                    host.port,
                    host.username,
                    host.auth.as_str(),
                    host.key_path,
                    host.agent_path,
                    host.group,
                    serde_json::to_string(&host.tags)?,
                    host.description,
                    serde_json::to_string(&host.proxy_jump)?,
                ])?;
            }
        }

        {
            let mut statement = transaction.prepare(
                "INSERT INTO tunnels
                 (id, host_id, local_port, remote_host, remote_port, name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for tunnel in tunnels {
                statement.execute(params![
                    tunnel.id as i64,
                    tunnel.host_id as i64,
                    tunnel.local_port,
                    tunnel.remote_host,
                    tunnel.remote_port,
                    tunnel.name,
                ])?;
            }
        }

        {
            let mut statement = transaction
                .prepare("INSERT OR IGNORE INTO groups (name, sort_order) VALUES (?1, ?2)")?;
            for (index, group) in groups.iter().enumerate() {
                statement.execute(params![group, index as i64])?;
            }
        }

        {
            let mut statement = transaction.prepare(
                "INSERT INTO secrets (host_id, kind, ciphertext) VALUES (?1, ?2, ?3)
                 ON CONFLICT(host_id, kind) DO UPDATE SET ciphertext = excluded.ciphertext",
            )?;
            for (host_id, kind, ciphertext) in secrets {
                if keep.contains(&(host_id as i64)) {
                    statement.execute(params![host_id as i64, kind, ciphertext])?;
                }
            }
        }

        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AuthKind;

    fn host() -> Host {
        Host {
            id: 1,
            alias: "web-01".into(),
            host: "10.0.0.5".into(),
            port: 22,
            username: "deploy".into(),
            auth: AuthKind::Key,
            key_path: Some("~/.ssh/id_ed25519".into()),
            agent_path: None,
            group: "生产环境".into(),
            tags: vec!["web".into(), "nginx".into()],
            description: "主站".into(),
            proxy_jump: vec!["bastion".into()],
            password: Some("not-persisted".into()),
            passphrase: Some("also-not-persisted".into()),
            status: HostStatus::Connected,
        }
    }

    #[test]
    fn roundtrip_hosts_and_tunnels() {
        let mut store = Store::open_in_memory().unwrap();
        let tunnel = Tunnel {
            id: 7,
            host_id: 1,
            name: "数据库".into(),
            local_port: 13306,
            remote_host: "127.0.0.1".into(),
            remote_port: 3306,
            status: TunnelStatus::Forwarding,
        };
        store
            .replace_all(
                &[host()],
                &[tunnel],
                &["生产环境".into(), "基础设施".into()],
            )
            .unwrap();

        let hosts = store.load_hosts().unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].alias, "web-01");
        assert_eq!(hosts[0].auth, AuthKind::Key);
        assert_eq!(hosts[0].tags, vec!["web", "nginx"]);
        assert_eq!(hosts[0].proxy_jump, vec!["bastion"]);
        assert!(hosts[0].password.is_none());
        assert!(hosts[0].passphrase.is_none());
        assert_eq!(hosts[0].status, HostStatus::Disconnected);

        let groups = store.load_groups().unwrap();
        assert_eq!(groups, vec!["生产环境", "基础设施"]);

        let tunnels = store.load_tunnels().unwrap();
        assert_eq!(tunnels.len(), 1);
        assert_eq!(tunnels[0].local_port, 13306);
        assert_eq!(tunnels[0].name, "数据库");
        assert_eq!(tunnels[0].status, TunnelStatus::Stopped);
    }

    #[test]
    fn file_store_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "termgate-store-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("termgate.db");
        {
            let mut store = Store::open(&path).unwrap();
            store
                .replace_all(&[host()], &[], &["生产环境".into()])
                .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            let hosts = store.load_hosts().unwrap();
            assert_eq!(hosts.len(), 1);
            assert_eq!(hosts[0].alias, "web-01");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_roundtrip_and_survive_host_rewrites() {
        let mut store = Store::open_in_memory().unwrap();
        store.replace_all(&[host()], &[], &[]).unwrap();
        store.save_secret(1, "password", b"ciphertext").unwrap();
        store.save_secret(1, "passphrase", b"other").unwrap();

        assert_eq!(
            store.load_secrets().unwrap(),
            vec![
                (1, "password".to_owned(), b"ciphertext".to_vec()),
                (1, "passphrase".to_owned(), b"other".to_vec()),
            ]
        );

        // Replacing hosts must keep the blobs for hosts that still exist.
        store.replace_all(&[host()], &[], &[]).unwrap();
        assert_eq!(store.load_secrets().unwrap().len(), 2);

        store.delete_secret(1, "password").unwrap();
        let secrets = store.load_secrets().unwrap();
        assert_eq!(secrets.len(), 1);
        assert_eq!(secrets[0].1, "passphrase");

        // Deleting the host removes its remaining secret too.
        store.replace_all(&[], &[], &[]).unwrap();
        assert!(store.load_secrets().unwrap().is_empty());
    }

    #[test]
    fn settings_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.load_setting("language").unwrap(), None);
        store.save_setting("language", "zh").unwrap();
        assert_eq!(
            store.load_setting("language").unwrap(),
            Some("zh".to_owned())
        );
        store.save_setting("language", "en").unwrap();
        assert_eq!(
            store.load_setting("language").unwrap(),
            Some("en".to_owned())
        );
    }

    #[test]
    fn migrates_tunnels_to_add_name() {
        let dir = std::env::temp_dir().join(format!(
            "termgate-migrate-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "
                    CREATE TABLE hosts (id INTEGER PRIMARY KEY);
                    CREATE TABLE tunnels (
                        id INTEGER PRIMARY KEY,
                        host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
                        local_port INTEGER NOT NULL,
                        remote_host TEXT NOT NULL,
                        remote_port INTEGER NOT NULL
                    );
                    CREATE TABLE groups (name TEXT PRIMARY KEY);
                    CREATE TABLE secrets (
                        host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
                        kind TEXT NOT NULL,
                        ciphertext BLOB NOT NULL,
                        PRIMARY KEY (host_id, kind)
                    );
                    PRAGMA user_version = 3;
                    INSERT INTO hosts (id) VALUES (1);
                    INSERT INTO tunnels (id, host_id, local_port, remote_host, remote_port)
                    VALUES (7, 1, 13306, '127.0.0.1', 3306);
                    ",
                )
                .unwrap();
        }

        let store = Store::open(&path).unwrap();
        let tunnels = store.load_tunnels().unwrap();
        assert_eq!(tunnels.len(), 1);
        assert_eq!(tunnels[0].name, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_writes_a_consistent_copy() {
        let dir = std::env::temp_dir().join(format!(
            "termgate-backup-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source.db");
        let backup = dir.join("source.db.bak");
        {
            let mut store = Store::open(&source).unwrap();
            store.replace_all(&[host()], &[], &[]).unwrap();
            store.backup_to(&backup).unwrap();
        }

        let restored = Store::open(&backup).unwrap();
        let hosts = restored.load_hosts().unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].alias, "web-01");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_all_removes_missing_rows() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .replace_all(&[host()], &[], &["生产环境".into()])
            .unwrap();
        store.replace_all(&[], &[], &[]).unwrap();
        assert!(store.load_hosts().unwrap().is_empty());
    }
}
