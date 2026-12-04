use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use bridge_core::model::{Import, ImportSummary};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

const MAX_ID_LENGTH: usize = 128;
const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("This playlist changed in another tab. Reload it.")]
    Stale,
    #[error("That ID is not valid. Open the playlist again from the list.")]
    BadId,
    #[error("This saved playlist was damaged and has been set aside. Import it again.")]
    Corrupt,
    #[error("Your data could not be saved or read. Try again later.")]
    Io(#[from] io::Error),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stored<T> {
    pub revision: u64,
    pub value: T,
}

pub fn is_safe_id(id: &str) -> bool {
    (1..=MAX_ID_LENGTH).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn check_id(id: &str) -> Result<(), StoreError> {
    if is_safe_id(id) {
        Ok(())
    } else {
        Err(StoreError::BadId)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn set_aside(path: &Path) -> io::Result<()> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    let mut target = with_suffix(path, &format!(".corrupt-{time}"));
    let mut copy = 1;
    while target.try_exists()? {
        copy += 1;
        target = with_suffix(path, &format!(".corrupt-{time}-{copy}"));
    }
    fs::rename(path, &target)?;
    tracing::warn!(file = %target.display(), "damaged file set aside");
    Ok(())
}

fn read_import(path: &Path, import_id: &str) -> Result<Option<Import>, StoreError> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    match serde_json::from_slice::<Import>(&data) {
        Ok(import) if import.id == import_id => Ok(Some(import)),
        _ => {
            set_aside(path)?;
            Err(StoreError::Corrupt)
        }
    }
}

fn write_new_file(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

fn replace_file(dir: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let temporary = with_suffix(path, ".tmp");
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = write_new_file(&temporary, data).and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = written {
        if let Err(cause) = fs::remove_file(&temporary)
            && cause.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%cause, "temporary file left behind");
        }
        return Err(error);
    }
    File::open(dir)?.sync_all()
}

pub struct Store {
    dir: PathBuf,
    files: Mutex<()>,
    users: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    lidarr: Arc<AsyncMutex<()>>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            files: Mutex::default(),
            users: Mutex::default(),
            lidarr: Arc::default(),
        }
    }

    fn imports_dir(&self, uid: &str) -> Result<PathBuf, StoreError> {
        check_id(uid)?;
        Ok(self.dir.join("users").join(uid).join("imports"))
    }

    fn import_path(&self, uid: &str, import_id: &str) -> Result<(PathBuf, PathBuf), StoreError> {
        let dir = self.imports_dir(uid)?;
        check_id(import_id)?;
        let path = dir.join(format!("{import_id}.json"));
        Ok((dir, path))
    }

    pub fn list_imports(&self, uid: &str) -> Result<Vec<ImportSummary>, StoreError> {
        let dir = self.imports_dir(uid)?;
        let _files = lock(&self.files);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut found = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .filter(|id| is_safe_id(id))
            else {
                continue;
            };
            match read_import(&dir.join(&name), id) {
                Ok(Some(import)) => found.push(import.summary()),
                Ok(None) | Err(StoreError::Corrupt) => {}
                Err(error) => return Err(error),
            }
        }
        found.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(found)
    }

    pub fn load_import(
        &self,
        uid: &str,
        import_id: &str,
    ) -> Result<Option<Stored<Import>>, StoreError> {
        let (_, path) = self.import_path(uid, import_id)?;
        let _files = lock(&self.files);
        Ok(read_import(&path, import_id)?.map(|value| Stored {
            revision: value.revision,
            value,
        }))
    }

    pub fn save_import(
        &self,
        uid: &str,
        import_id: &str,
        value: &Import,
        expected_revision: Option<u64>,
    ) -> Result<u64, StoreError> {
        let (dir, path) = self.import_path(uid, import_id)?;
        if value.id != import_id {
            return Err(StoreError::BadId);
        }
        let _files = lock(&self.files);
        let current = read_import(&path, import_id)?.map(|import| import.revision);
        if current != expected_revision {
            return Err(StoreError::Stale);
        }
        let revision = current.unwrap_or(0) + 1;
        let mut saved = value.clone();
        saved.revision = revision;
        let data = serde_json::to_vec_pretty(&saved).map_err(io::Error::from)?;
        DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&dir)?;
        replace_file(&dir, &path, &data)?;
        Ok(revision)
    }

    pub fn remove_import(&self, uid: &str, import_id: &str) -> Result<(), StoreError> {
        let (_, path) = self.import_path(uid, import_id)?;
        let _files = lock(&self.files);
        match fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    pub async fn user_lock(&self, uid: &str) -> OwnedMutexGuard<()> {
        let user = lock(&self.users)
            .entry(uid.to_string())
            .or_default()
            .clone();
        user.lock_owned().await
    }

    pub async fn lidarr_lock(&self) -> OwnedMutexGuard<()> {
        self.lidarr.clone().lock_owned().await
    }
}
