//! Manual SFTP smoke probe:
//! 1. run `cargo run -p termgate-core --example local_sshd`
//! 2. run `cargo run -p termgate-core --example sftp_probe`

use std::time::Duration;

use termgate_core::model::{AuthKind, Host};
use termgate_core::sftp;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let host = Host {
        id: 1,
        alias: "local-sftp".into(),
        host: "127.0.0.1".into(),
        port: 2222,
        username: "tester".into(),
        auth: AuthKind::Password,
        password: Some("pw".into()),
        ..Host::default()
    };
    let known_hosts = std::env::temp_dir().join("termgate-sftp-probe-known_hosts");
    let _ = std::fs::remove_file(&known_hosts);
    let timeout = Duration::from_secs(10);

    let entries = sftp::list(&host, "/", known_hosts.clone(), timeout)
        .await
        .expect("list");
    println!(
        "list / -> {:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );

    let local = std::env::temp_dir().join("termgate-sftp-probe.txt");
    std::fs::write(&local, b"probe-upload").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let progress = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    sftp::upload(
        &host,
        local.clone(),
        "/probe.txt",
        known_hosts.clone(),
        timeout,
        tx,
        CancellationToken::new(),
    )
    .await
    .expect("upload");
    let _ = progress.await;

    let download = std::env::temp_dir().join("termgate-sftp-probe-download.txt");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let progress = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    sftp::download(
        &host,
        "/probe.txt",
        download.clone(),
        known_hosts.clone(),
        timeout,
        tx,
        CancellationToken::new(),
    )
    .await
    .expect("download");
    let _ = progress.await;
    assert_eq!(std::fs::read_to_string(&download).unwrap(), "probe-upload");

    sftp::create_dir(&host, "/probe-dir", known_hosts.clone(), timeout)
        .await
        .expect("mkdir");
    sftp::rename(
        &host,
        "/probe-dir",
        "/probe-dir-renamed",
        known_hosts.clone(),
        timeout,
    )
    .await
    .expect("rename");
    sftp::remove(&host, "/probe.txt", false, known_hosts.clone(), timeout)
        .await
        .expect("remove file");
    sftp::remove(&host, "/probe-dir-renamed", true, known_hosts, timeout)
        .await
        .expect("remove dir");

    println!("SFTP probe ok");
}
