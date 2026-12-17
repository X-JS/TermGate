//! SFTP operations used by the GUI: listing, remote mutations, upload/download.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local};
use russh_sftp::client::SftpSession;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::model::Host;
use crate::ssh::{self, SshError};

#[derive(Debug, Error)]
pub enum SftpError {
    #[error("{0}")]
    Ssh(#[from] SshError),
    #[error("SFTP 错误: {0}")]
    Sftp(String),
    #[error("本地文件错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("远端路径必须是绝对路径")]
    RelativePath,
    #[error("传输已取消")]
    Cancelled,
}

impl From<russh_sftp::client::error::Error> for SftpError {
    fn from(error: russh_sftp::client::error::Error) -> Self {
        Self::Sftp(error.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mode: String,
    pub mtime: String,
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub file: String,
    pub transferred: u64,
    pub total: u64,
}

pub async fn list(
    host: &Host,
    path: &str,
    known_hosts: PathBuf,
    timeout: Duration,
) -> Result<Vec<RemoteEntry>, SftpError> {
    let path = normalize_remote_path(path)?;
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    let entries = sftp.read_dir(&path).await?;
    let mut result = Vec::new();
    for entry in entries {
        let metadata = entry.metadata();
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let is_dir = entry.file_type().is_dir();
        let entry_path = if path == "/" {
            format!("/{name}")
        } else {
            format!("{}/{}", path.trim_end_matches('/'), name)
        };
        let mode = format!(
            "{}{}",
            if is_dir { "d" } else { "-" },
            metadata.permissions()
        );
        let mtime = metadata
            .modified()
            .ok()
            .map(|time| {
                let local: DateTime<Local> = time.into();
                local.format("%m-%d %H:%M").to_string()
            })
            .unwrap_or_else(|| "—".into());
        result.push(RemoteEntry {
            name,
            path: entry_path,
            is_dir,
            size: metadata.len(),
            mode,
            mtime,
        });
    }
    result.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(result)
}

pub async fn create_dir(
    host: &Host,
    path: &str,
    known_hosts: PathBuf,
    timeout: Duration,
) -> Result<(), SftpError> {
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    sftp.create_dir(normalize_remote_path(path)?).await?;
    Ok(())
}

pub async fn remove(
    host: &Host,
    path: &str,
    is_dir: bool,
    known_hosts: PathBuf,
    timeout: Duration,
) -> Result<(), SftpError> {
    let path = normalize_remote_path(path)?;
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    if is_dir {
        sftp.remove_dir(&path).await?;
    } else {
        sftp.remove_file(&path).await?;
    }
    Ok(())
}

pub async fn rename(
    host: &Host,
    old: &str,
    new: &str,
    known_hosts: PathBuf,
    timeout: Duration,
) -> Result<(), SftpError> {
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    let old = normalize_remote_path(old)?;
    let new = normalize_remote_path(new)?;
    sftp.rename(old, new).await?;
    Ok(())
}

pub async fn upload(
    host: &Host,
    local: PathBuf,
    remote: &str,
    known_hosts: PathBuf,
    timeout: Duration,
    progress: mpsc::UnboundedSender<TransferProgress>,
    cancel: CancellationToken,
) -> Result<u64, SftpError> {
    let remote_root = normalize_remote_path(remote)?;
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    let mut total = 0;

    if local.is_dir() {
        for entry in WalkDir::new(&local).into_iter().filter_map(Result::ok) {
            if cancel.is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            let relative = entry
                .path()
                .strip_prefix(&local)
                .map_err(|error| SftpError::Sftp(error.to_string()))?;
            if relative.as_os_str().is_empty() {
                continue;
            }
            let remote_path = format!(
                "{}/{}",
                remote_root.trim_end_matches('/'),
                relative.to_string_lossy().replace('\\', "/")
            );
            if entry.file_type().is_dir() {
                ensure_remote_dir(&sftp, &remote_path).await?;
            } else if entry.file_type().is_file() {
                if let Some(parent) = Path::new(&remote_path).parent() {
                    ensure_remote_dir(&sftp, &parent.to_string_lossy()).await?;
                }
                total += upload_file(&sftp, entry.path(), &remote_path, &progress, &cancel).await?;
            }
        }
    } else {
        total += upload_file(&sftp, &local, &remote_root, &progress, &cancel).await?;
    }
    Ok(total)
}

pub async fn download(
    host: &Host,
    remote: &str,
    local: PathBuf,
    known_hosts: PathBuf,
    timeout: Duration,
    progress: mpsc::UnboundedSender<TransferProgress>,
    cancel: CancellationToken,
) -> Result<u64, SftpError> {
    let remote = normalize_remote_path(remote)?;
    let connection = ssh::connect(host, known_hosts, timeout).await?;
    let sftp = connection.open_sftp().await?;
    let mut remote_file = sftp.open(&remote).await?;
    let metadata = remote_file.metadata().await?;
    let total = metadata.len();
    if let Some(parent) = local.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut local_file = tokio::fs::File::create(&local).await?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut transferred = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(SftpError::Cancelled);
        }
        let read = remote_file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        local_file.write_all(&buffer[..read]).await?;
        transferred += read as u64;
        let _ = progress.send(TransferProgress {
            file: remote.clone(),
            transferred,
            total,
        });
    }
    local_file.flush().await?;
    Ok(transferred)
}

async fn upload_file(
    sftp: &SftpSession,
    local: &Path,
    remote: &str,
    progress: &mpsc::UnboundedSender<TransferProgress>,
    cancel: &CancellationToken,
) -> Result<u64, SftpError> {
    let total = tokio::fs::metadata(local).await?.len();
    let mut local_file = tokio::fs::File::open(local).await?;
    let mut remote_file = sftp.create(remote).await?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut transferred = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(SftpError::Cancelled);
        }
        let read = local_file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        remote_file.write_all(&buffer[..read]).await?;
        transferred += read as u64;
        let _ = progress.send(TransferProgress {
            file: local.to_string_lossy().into_owned(),
            transferred,
            total,
        });
    }
    remote_file.shutdown().await?;
    Ok(transferred)
}

async fn ensure_remote_dir(sftp: &SftpSession, path: &str) -> Result<(), SftpError> {
    let mut current = String::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        current.push('/');
        current.push_str(part);
        if !sftp.try_exists(&current).await.unwrap_or(false) {
            let _ = sftp.create_dir(&current).await;
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_rejected() {
        assert!(matches!(
            normalize_remote_path("tmp/file"),
            Err(SftpError::RelativePath)
        ));
    }

    #[test]
    fn dotdot_is_normalized_without_escaping_root() {
        assert_eq!(normalize_remote_path("/a/b/../c").unwrap(), "/a/c");
        assert_eq!(
            normalize_remote_path("/../etc/passwd").unwrap(),
            "/etc/passwd"
        );
        assert_eq!(normalize_remote_path("/").unwrap(), "/");
    }
}

pub fn normalize_remote_path(path: &str) -> Result<String, SftpError> {
    if !path.starts_with('/') {
        return Err(SftpError::RelativePath);
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}
