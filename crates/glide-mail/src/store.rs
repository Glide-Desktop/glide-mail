use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::message::Mail;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Inbox,
    Archive,
}

impl Folder {
    fn key(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Archive => "archive",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StoredMail {
    pub id: i64,
    pub account_id: i64,
    pub folder: Folder,
    pub mail: Mail,
}

#[derive(Clone, Debug)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub provider: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub accounts: Vec<Account>,
    pub messages: Vec<StoredMail>,
}

pub struct Store(Connection);

impl Store {
    pub fn open() -> Result<Self, String> {
        let base = match std::env::var_os("XDG_DATA_HOME") {
            Some(path) if Path::new(&path).is_absolute() => PathBuf::from(path),
            _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".local/share"),
        };
        Self::open_at(&base.join("glide-mail"))
    }

    fn open_at(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?.file_type().is_symlink() {
            return Err(format!("{}: symbolic links are not allowed for the mail directory", dir.display()));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        let path = dir.join("mail.sqlite3");
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(format!("{}: mail database is not a regular file", path.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        let connection = Connection::open(&path).map_err(|e| e.to_string())?;
        Self::init(connection)
    }

    fn init(mut connection: Connection) -> Result<Self, String> {
        connection.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        connection.pragma_update(None, "foreign_keys", true).map_err(|e| e.to_string())?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(|e| e.to_string())?;
        if version > 1 {
            return Err(format!("mail database version {version} is newer than this application"));
        }
        if version == 0 {
            let existing: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'messages')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            if existing {
                let columns: Vec<String> = {
                    let mut query = transaction.prepare("PRAGMA table_info(messages)").map_err(|e| e.to_string())?;
                    let rows = query.query_map([], |row| row.get(1)).map_err(|e| e.to_string())?;
                    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?
                };
                let extra_objects: i64 = transaction
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE
                         (type = 'trigger' AND tbl_name = 'messages') OR
                         (type = 'index' AND tbl_name = 'messages' AND sql IS NOT NULL) OR type = 'view'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if columns != ["id", "digest", "source_name", "raw", "folder"] || extra_objects != 0 {
                    return Err("unrecognized legacy mail database schema".into());
                }
                transaction.execute_batch("ALTER TABLE messages RENAME TO messages_v0;").map_err(|e| e.to_string())?;
            }
            transaction
                .execute_batch(
                    "CREATE TABLE accounts (
                    id INTEGER PRIMARY KEY,
                    provider TEXT NOT NULL,
                    name TEXT NOT NULL
                );
                INSERT INTO accounts (id, provider, name) VALUES (1, 'local', 'Local');
                CREATE UNIQUE INDEX one_local_account ON accounts(provider) WHERE provider = 'local';
                CREATE TABLE messages (
                    id INTEGER PRIMARY KEY,
                    account_id INTEGER NOT NULL REFERENCES accounts(id),
                    digest BLOB,
                    source_name TEXT NOT NULL,
                    raw BLOB NOT NULL,
                    folder TEXT NOT NULL DEFAULT 'inbox' CHECK (folder IN ('inbox', 'archive')),
                    UNIQUE(account_id, digest)
                );",
                )
                .map_err(|e| e.to_string())?;
            if existing {
                transaction
                    .execute_batch(
                        "INSERT INTO messages (id, account_id, digest, source_name, raw, folder)
                     SELECT id, 1, digest, source_name, raw, folder FROM messages_v0;
                     DROP TABLE messages_v0;",
                    )
                    .map_err(|e| e.to_string())?;
            }
            transaction.pragma_update(None, "user_version", 1).map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        Ok(Self(connection))
    }

    pub fn import(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        let transaction = self.0.transaction().map_err(|e| e.to_string())?;
        for path in paths {
            let raw = Mail::read(path)?;
            let digest = Sha256::digest(&raw);
            let source_name = path.file_name().unwrap_or_default().to_string_lossy();
            transaction
                .execute(
                    "INSERT INTO messages (account_id, digest, source_name, raw)
                 VALUES (1, ?1, ?2, ?3) ON CONFLICT(account_id, digest) DO NOTHING",
                    params![digest.as_slice(), source_name.as_ref(), raw],
                )
                .map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())
    }

    pub fn move_to(&self, id: i64, folder: Folder) -> Result<(), String> {
        let changed = self
            .0
            .execute("UPDATE messages SET folder = ?1 WHERE id = ?2", params![folder.key(), id])
            .map_err(|e| e.to_string())?;
        if changed != 1 {
            return Err("message no longer exists".into());
        }
        Ok(())
    }

    pub fn load(&self) -> Result<Snapshot, String> {
        let mut accounts_query =
            self.0.prepare("SELECT id, name, provider FROM accounts ORDER BY id").map_err(|e| e.to_string())?;
        let accounts = accounts_query
            .query_map([], |row| Ok(Account { id: row.get(0)?, name: row.get(1)?, provider: row.get(2)? }))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut query = self
            .0
            .prepare("SELECT id, account_id, folder, source_name, raw FROM messages ORDER BY id DESC")
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut messages = Vec::new();
        for row in rows {
            let (id, account_id, folder, source_name, raw) = row.map_err(|e| e.to_string())?;
            let folder = match folder.as_str() {
                "inbox" => Folder::Inbox,
                "archive" => Folder::Archive,
                _ => return Err(format!("unknown folder for message {id}")),
            };
            let mail =
                Mail::parse(PathBuf::from(source_name), &raw).ok_or_else(|| format!("invalid stored message {id}"))?;
            messages.push(StoredMail { id, account_id, folder, mail });
        }
        Ok(Snapshot { accounts, messages })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir() -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("glide-mail-store-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&base).unwrap();
        base
    }

    #[test]
    fn imports_deduplicates_and_persists_folder() {
        let base = test_dir();
        let eml = base.join("mail.eml");
        let db = base.join("mail.sqlite3");
        std::fs::File::create(&eml).unwrap().write_all(b"Subject: Hello\r\n\r\nTest").unwrap();
        {
            let mut store = Store::open_at(&base).unwrap();
            store.import(&[eml.clone(), eml.clone()]).unwrap();
            let messages = store.load().unwrap().messages;
            assert_eq!(messages.len(), 1);
            store.move_to(messages[0].id, Folder::Archive).unwrap();
        }
        assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&db).unwrap().permissions().mode() & 0o777, 0o600);
        let store = Store::open_at(&base).unwrap();
        let messages = store.load().unwrap().messages;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].folder, Folder::Archive);
        assert_eq!(messages[0].mail.subject, "Hello");
        drop(store);
        std::fs::remove_file(eml).unwrap();
        std::fs::remove_file(db).unwrap();
        std::fs::remove_dir(base).unwrap();
    }

    #[test]
    fn failed_batch_rolls_back() {
        let base = test_dir();
        let eml = base.join("valid.eml");
        std::fs::write(&eml, b"Subject: Hello\r\n\r\nTest").unwrap();
        let mut store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        assert!(store.import(&[eml.clone(), base.join("missing.eml")]).is_err());
        assert!(store.load().unwrap().messages.is_empty());
        std::fs::remove_file(eml).unwrap();
        std::fs::remove_dir(base).unwrap();
    }

    #[test]
    fn migrates_legacy_messages_and_preserves_archive_and_identity() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE messages (
                id INTEGER PRIMARY KEY, digest BLOB NOT NULL UNIQUE, source_name TEXT NOT NULL,
                raw BLOB NOT NULL, folder TEXT NOT NULL DEFAULT 'inbox' CHECK (folder IN ('inbox', 'archive'))
            );
            INSERT INTO messages (id, digest, source_name, raw, folder)
            VALUES (42, x'1234', 'original.eml', x'5375626a6563743a2048656c6c6f0d0a0d0a54657374', 'archive');",
            )
            .unwrap();
        let store = Store::init(connection).unwrap();
        let snapshot = store.load().unwrap();
        assert_eq!(snapshot.accounts.len(), 1);
        assert_eq!(snapshot.accounts[0].provider, "local");
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(
            (snapshot.messages[0].id, snapshot.messages[0].account_id, snapshot.messages[0].folder),
            (42, snapshot.accounts[0].id, Folder::Archive)
        );
        assert_eq!(snapshot.messages[0].mail.subject, "Hello");
        let version: i64 = store.0.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, 1);
    }

    #[test]
    fn account_identity_is_separate_from_local_deduplication() {
        let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        store.0.execute("INSERT INTO accounts (id, provider, name) VALUES (2, 'google', 'Test')", []).unwrap();
        let raw = b"Subject: Same\r\n\r\nTest";
        store.0.execute(
            "INSERT INTO messages (account_id, digest, source_name, raw) VALUES (1, x'01', 'a', ?1), (2, x'01', 'b', ?1)",
            [raw.as_slice()],
        ).unwrap();
        let snapshot = store.load().unwrap();
        assert_eq!(snapshot.accounts.len(), 2);
        assert_eq!(snapshot.messages.len(), 2);
        assert_ne!(snapshot.messages[0].account_id, snapshot.messages[1].account_id);
    }

    #[test]
    fn refuses_unknown_future_schema() {
        let connection = Connection::open_in_memory().unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        assert!(Store::init(connection).err().unwrap().contains("newer"));
    }

    #[test]
    fn failed_migration_preserves_original_database() {
        let base = test_dir();
        let db = base.join("mail.sqlite3");
        let connection = Connection::open(&db).unwrap();
        connection.execute_batch(
            "CREATE TABLE messages (id INTEGER PRIMARY KEY, digest BLOB, source_name TEXT, raw BLOB, folder TEXT, extra TEXT);
             INSERT INTO messages VALUES (7, x'01', 'a', x'01', 'inbox', 'keep');",
        ).unwrap();
        drop(connection);
        assert!(Store::open_at(&base).err().unwrap().contains("unrecognized"));
        let connection = Connection::open(&db).unwrap();
        let value: String =
            connection.query_row("SELECT extra FROM messages WHERE id = 7", [], |row| row.get(0)).unwrap();
        assert_eq!(value, "keep");
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        assert_eq!(version, 0);
        drop(connection);
        std::fs::remove_file(db).unwrap();
        std::fs::remove_dir(base).unwrap();
    }
}
