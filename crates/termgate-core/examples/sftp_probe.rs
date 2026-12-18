//! Manual SFTP smoke probe:
//! 1. run `cargo run -p termgate-core --example local_sshd`
//! 2. run `cargo run -p termgate-core --example sftp_probe`

use std::time::Duration;

use termgate_core::model::{AuthKind, Host};
use termgate_core::sftp;
use termgate_core::ssh;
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

    let connection = ssh::connect(&host, &[], known_hosts, timeout)
        .await
        .expect("connect");
    let sftp = connection.open_sftp().await.expect("sftp session");

    let entries = sftp::list(&sftp, "/").await.expect("list");
    println!(
        "list / -> {:?}",
        entries.iter().map(|e| &e.name).collect::<Vec<_>>()
    );

    let local = std::env::temp_dir().join("termgate-sftp-probe.txt");
    std::fs::write(&local, b"probe-upload").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let progress = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    sftp::upload(
        &sftp,
        local.clone(),
        "/probe.txt",
        tx,
        CancellationToken::new(),
    )
    .await
    .expect("upload");
    let _ = progress.await;

    let download = std::env::temp_dir().join("termgate-sftp-probe-download.txt");
    let _ = std::fs::remove_file(&download);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let progress = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    sftp::download(
        &sftp,
        "/probe.txt",
        download.clone(),
        tx,
        CancellationToken::new(),
    )
    .await
    .expect("download");
    let _ = progress.await;
    assert_eq!(std::fs::read_to_string(&download).unwrap(), "probe-upload");

    sftp::create_dir(&sftp, "/probe-dir").await.expect("mkdir");
    sftp::rename(&sftp, "/probe-dir", "/probe-dir-renamed")
        .await
        .expect("rename");
    sftp::remove(&sftp, "/probe.txt", false)
        .await
        .expect("remove file");
    sftp::remove(&sftp, "/probe-dir-renamed", true)
        .await
        .expect("remove dir");

    connection.disconnect().await;
    println!("SFTP probe ok");
}
