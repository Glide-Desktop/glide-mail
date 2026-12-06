use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, params};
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
    pub folder: Folder,
    pub mail: Mail,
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

    fn init(connection: Connection) -> Result<Self, String> {
        connection.busy_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY,
                digest BLOB NOT NULL UNIQUE,
                source_name TEXT NOT NULL,
                raw BLOB NOT NULL,
                folder TEXT NOT NULL DEFAULT 'inbox' CHECK (folder IN ('inbox', 'archive'))
            );",
            )
            .map_err(|e| e.to_string())?;
        Ok(Self(connection))
    }

    pub fn import(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        let transaction = self.0.transaction().map_err(|e| e.to_string())?;
        for path in paths {
            let raw = Mail::read(path)?;
            let digest = Sha256::digest(&raw);
            let source_name = path.file_name().unwrap_or_default().to_string_lossy();
            transaction.execute(
                "INSERT INTO messages (digest, source_name, raw) VALUES (?1, ?2, ?3) ON CONFLICT(digest) DO NOTHING",
                params![digest.as_slice(), source_name.as_ref(), raw],
            ).map_err(|e| e.to_string())?;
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

    pub fn load(&self) -> Result<Vec<StoredMail>, String> {
        let mut query = self
            .0
            .prepare("SELECT id, folder, source_name, raw FROM messages ORDER BY id DESC")
            .map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut messages = Vec::new();
        for row in rows {
            let (id, folder, source_name, raw) = row.map_err(|e| e.to_string())?;
            let folder = match folder.as_str() {
                "inbox" => Folder::Inbox,
                "archive" => Folder::Archive,
                _ => return Err(format!("unknown folder for message {id}")),
            };
            let mail =
                Mail::parse(PathBuf::from(source_name), &raw).ok_or_else(|| format!("invalid stored message {id}"))?;
            messages.push(StoredMail { id, folder, mail });
        }
        Ok(messages)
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
            let messages = store.load().unwrap();
            assert_eq!(messages.len(), 1);
            store.move_to(messages[0].id, Folder::Archive).unwrap();
        }
        assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&db).unwrap().permissions().mode() & 0o777, 0o600);
        let store = Store::open_at(&base).unwrap();
        let messages = store.load().unwrap();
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
        assert!(store.load().unwrap().is_empty());
        std::fs::remove_file(eml).unwrap();
        std::fs::remove_dir(base).unwrap();
    }
}
