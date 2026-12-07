//! Append-only encrypted recovery receiver for an independent host.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as OperationPath, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, put},
};
use serde::Serialize;
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::payment::JournalRecord;

const MAX_RECORD: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum JournalError {
    Terms,
    Conflict,
    Storage,
}

pub struct RecoveryReceiver {
    directory: PathBuf,
    expected_authorization: Vec<u8>,
    writes: Arc<Semaphore>,
}

#[derive(Serialize)]
struct Ack {
    operation: Uuid,
    digest: String,
}

pub(crate) fn valid_journal_key_id(key_id: &str) -> bool {
    (1..=64).contains(&key_id.len())
        && key_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub fn read_exported_record(path: &Path) -> io::Result<JournalRecord> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid recovery record");
    let parent = path
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(invalid)?;
    let directory = fs::symlink_metadata(parent)?;
    let entry = fs::symlink_metadata(path)?;
    if !directory.is_dir()
        || directory.permissions().mode() & 0o077 != 0
        || !entry.is_file()
        || entry.permissions().mode() & 0o077 != 0
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_RECORD + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_RECORD {
        return Err(invalid());
    }
    let record: JournalRecord = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let canonical = format!("{}.json", record.operation);
    if path.file_name().and_then(|name| name.to_str()) != Some(canonical.as_str()) {
        return Err(invalid());
    }
    Ok(record)
}

impl RecoveryReceiver {
    pub fn new(directory: PathBuf, bearer: &str) -> io::Result<Self> {
        let info = fs::symlink_metadata(&directory)?;
        if !directory.is_absolute()
            || !info.is_dir()
            || info.permissions().mode() & 0o077 != 0
            || !(32..=2048).contains(&bearer.len())
            || !bearer.bytes().all(|c| c.is_ascii_graphic())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid recovery directory or token",
            ));
        }
        Ok(Self {
            directory,
            expected_authorization: format!("Bearer {bearer}").into_bytes(),
            writes: Arc::new(Semaphore::new(4)),
        })
    }

    fn persist(&self, record: JournalRecord) -> Result<Ack, JournalError> {
        if record.operation.is_nil()
            || !valid_journal_key_id(&record.key_id)
            || !(17..=65_536).contains(&record.ciphertext.len())
        {
            return Err(JournalError::Terms);
        }
        let filename = format!("{}.json", record.operation);
        let target = self.directory.join(filename);
        let serialized = serde_json::to_vec(&record).map_err(|_| JournalError::Terms)?;
        let acknowledge = || Ack {
            operation: record.operation,
            digest: hex::encode(record.digest()),
        };
        if let Some(equal) = disk_matches(&target, &serialized)? {
            if !equal {
                return Err(JournalError::Conflict);
            }
            return settle_directory(&self.directory).map(|()| acknowledge());
        }

        let temp = self.directory.join(format!(".{}.pending", Uuid::new_v4()));
        let pending = Pending(temp);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&pending.0)
            .map_err(|_| JournalError::Storage)?;
        file.write_all(&serialized)
            .map_err(|_| JournalError::Storage)?;
        file.sync_all().map_err(|_| JournalError::Storage)?;

        match fs::hard_link(&pending.0, &target) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if disk_matches(&target, &serialized)? != Some(true) {
                    return Err(JournalError::Conflict);
                }
            }
            Err(_) => return Err(JournalError::Storage),
        }
        fs::remove_file(&pending.0).map_err(|_| JournalError::Storage)?;
        settle_directory(&self.directory).map(|()| acknowledge())
    }
}

fn disk_matches(path: &Path, expected: &[u8]) -> Result<Option<bool>, JournalError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(JournalError::Storage),
    };
    let info = file.metadata().map_err(|_| JournalError::Storage)?;
    if !info.is_file() || info.permissions().mode() & 0o077 != 0 {
        return Err(JournalError::Storage);
    }
    let mut bytes = Vec::new();
    file.take((MAX_RECORD + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| JournalError::Storage)?;
    Ok(Some(bytes == expected))
}

fn settle_directory(directory: &Path) -> Result<(), JournalError> {
    File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|_| JournalError::Storage)
}

struct Pending(PathBuf);

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn router(storage: Arc<RecoveryReceiver>) -> Router {
    Router::new()
        .route("/private/cas/v1/recovery/ready", get(ready))
        .route("/private/cas/v1/recovery/{operation}", put(append))
        .layer(DefaultBodyLimit::max(MAX_RECORD))
        .with_state(storage)
}

fn authenticate(storage: &RecoveryReceiver, headers: &HeaderMap) -> Result<(), StatusCode> {
    let mut tokens = headers.get_all(header::AUTHORIZATION).iter();
    let token = tokens.next().ok_or(StatusCode::UNAUTHORIZED)?;
    if tokens.next().is_some()
        || !bool::from(token.as_bytes().ct_eq(&storage.expected_authorization))
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

async fn ready(
    State(storage): State<Arc<RecoveryReceiver>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
    authenticate(&storage, &headers)?;
    let ready = tokio::fs::symlink_metadata(&storage.directory)
        .await
        .is_ok_and(|info| info.is_dir() && info.permissions().mode() & 0o777 == 0o700);
    if !ready {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({"directory_ready":true})),
    ))
}

async fn append(
    State(storage): State<Arc<RecoveryReceiver>>,
    OperationPath(operation): OperationPath<Uuid>,
    headers: HeaderMap,
    Json(record): Json<JournalRecord>,
) -> Result<Json<Ack>, StatusCode> {
    authenticate(&storage, &headers)?;
    if record.operation != operation {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let write = storage
        .writes
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _write = write;
        storage
            .persist(record)
            .map(Json)
            .map_err(|error| match error {
                JournalError::Terms => StatusCode::UNPROCESSABLE_ENTITY,
                JournalError::Conflict => StatusCode::CONFLICT,
                JournalError::Storage => StatusCode::SERVICE_UNAVAILABLE,
            })
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}
