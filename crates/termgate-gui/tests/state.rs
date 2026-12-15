use std::sync::Mutex;

use termgate_core::model::Host;
use termgate_core::store::Store;
use termgate_gui::i18n::{Language, UNGROUPED};
use termgate_gui::mock::LogLevel;
use termgate_gui::state::AppState;

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn opening_an_existing_host_reuses_its_tab() {
    let mut state = AppState::demo();
    let before = state.tabs.len();
    state.open_host(1).unwrap();
    assert_eq!(state.tabs.len(), before);
    assert_eq!(
        state.active_host().map(|host| host.alias.as_str()),
        Some("web-01")
    );
}

#[test]
fn opening_a_new_host_adds_and_activates_a_tab() {
    let mut state = AppState::demo();
    let before = state.tabs.len();
    state.open_host(3).unwrap();
    assert_eq!(state.tabs.len(), before + 1);
    assert_eq!(
        state.active_host().map(|host| host.alias.as_str()),
        Some("cache-01")
    );
}

#[test]
fn renaming_a_group_updates_its_hosts() {
    let mut state = AppState::demo();
    state
        .rename_group("Production", "Online", Language::English)
        .unwrap();
    assert!(state.groups.iter().any(|group| group == "Online"));
    assert!(!state.groups.iter().any(|group| group == "Production"));
    assert!(
        state
            .hosts
            .iter()
            .filter(|host| host.group == "Online")
            .count()
            >= 2
    );
}

#[test]
fn editing_a_group_can_change_its_order() {
    let mut state = AppState::demo();
    let first = state.groups[0].clone();
    let last_position = state.groups.len();
    state
        .edit_group(&first, &first, last_position, Language::English)
        .unwrap();
    assert_eq!(state.groups.last(), Some(&first));
}

#[test]
fn deleting_a_group_with_hosts_is_rejected() {
    let mut state = AppState::demo();
    let err = state
        .delete_group("Production", Language::English)
        .unwrap_err();
    assert!(err.contains("cannot be deleted"));
    assert!(state.groups.iter().any(|group| group == "Production"));
    assert!(state.hosts.iter().any(|host| host.group == "Production"));
}

#[test]
fn deleting_an_empty_group_succeeds() {
    let mut state = AppState::demo();
    state.ensure_group("Empty");
    state.delete_group("Empty", Language::English).unwrap();
    assert!(!state.groups.iter().any(|group| group == "Empty"));
}

#[test]
fn deleting_ungrouped_with_hosts_is_rejected() {
    let mut state = AppState::demo();
    state.ensure_group(UNGROUPED);
    state.hosts[0].group = UNGROUPED.into();
    let err = state.delete_group(UNGROUPED, Language::English).unwrap_err();
    assert!(err.contains("cannot be deleted"));
    assert!(state.groups.iter().any(|group| group == UNGROUPED));
}

#[test]
fn removing_a_host_removes_its_tabs_and_tunnels() {
    let mut state = AppState::demo();
    let (tabs, tunnels) = state.remove_host(1);
    assert!(tabs.contains(&1));
    assert!(tunnels.contains(&3));
    assert!(state.hosts.iter().all(|host| host.id != 1));
    assert!(state.tabs.iter().all(|tab| tab.host_id != 1));
    assert!(state.tunnels.iter().all(|tunnel| tunnel.host_id != 1));
}

#[test]
fn closing_the_active_tab_selects_a_neighbor() {
    let mut state = AppState::demo();
    let active = state.active_tab.expect("demo has an active tab");
    state.close_tab(active);
    assert!(state.active_tab.is_some());
    assert_ne!(state.active_tab, Some(active));
}

#[test]
fn fresh_install_starts_with_empty_state() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("termgate-fresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // SAFETY: serialized by ENV_LOCK for tests that read TERMGATE_DATA_DIR.
    unsafe { std::env::set_var("TERMGATE_DATA_DIR", &dir) };
    let state = AppState::load();
    unsafe { std::env::remove_var("TERMGATE_DATA_DIR") };

    assert!(state.persist);
    assert!(state.hosts.is_empty());
    assert!(state.tabs.is_empty());
    assert!(state.tunnels.is_empty());
    assert!(state.terminals.is_empty());
    assert!(state.groups.iter().all(|group| group == UNGROUPED));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_database_is_restored_from_backup() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = std::env::temp_dir().join(format!("termgate-restore-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("termgate.db");
    {
        let mut store = Store::open(&db).unwrap();
        let host = Host {
            id: 7,
            alias: "restored".into(),
            host: "10.0.0.7".into(),
            username: "deploy".into(),
            ..Host::default()
        };
        store
            .replace_all(&[host], &[], &["未分组".to_string()])
            .unwrap();
        store.backup_to(dir.join("termgate.db.bak")).unwrap();
    }
    std::fs::remove_file(&db).unwrap();

    // SAFETY: only this test in the binary reads TERMGATE_DATA_DIR.
    unsafe { std::env::set_var("TERMGATE_DATA_DIR", &dir) };
    let mut state = AppState::load();
    assert!(state.recovered_from_backup);
    assert_eq!(state.hosts.len(), 1);
    assert_eq!(state.hosts[0].alias, "restored");
    assert!(db.exists());

    state.settings.download_dir = "D:\\TermGateDownloads".into();
    state.settings.font_size = 15.0;
    state.settings.terminal_font_size = 19.0;
    state.settings.osc52 = true;
    state.settings.scrollback = 42_000;
    state.settings.connect_timeout = 42;
    state.settings.keepalive = 7;
    state.save().unwrap();

    let reloaded = AppState::load();
    unsafe { std::env::remove_var("TERMGATE_DATA_DIR") };
    assert_eq!(reloaded.settings.download_dir, "D:\\TermGateDownloads");
    assert_eq!(reloaded.settings.font_size, 15.0);
    assert_eq!(reloaded.settings.terminal_font_size, 19.0);
    assert!(reloaded.settings.osc52);
    assert_eq!(reloaded.settings.scrollback, 42_000);
    assert_eq!(reloaded.settings.connect_timeout, 42);
    assert_eq!(reloaded.settings.keepalive, 7);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_host_records_host_id_and_alias_snapshot() {
    let mut state = AppState::demo();
    state.log_host(1, LogLevel::Info, "connected");
    state.hosts[0].alias = "renamed".into();
    let entry = state.logs.last().unwrap();
    assert_eq!(entry.host_id, Some(1));
    assert_eq!(entry.host_alias.as_deref(), Some("web-01"));
}

#[test]
fn clearing_one_host_logs_keeps_other_hosts_and_global_logs() {
    let mut state = AppState::demo();
    state.log(LogLevel::Info, "global");
    state.log_host(1, LogLevel::Info, "one");
    state.log_host(2, LogLevel::Info, "two");
    state.clear_host_logs(1);
    assert_eq!(state.logs.len(), 2);
    assert!(state.logs.iter().any(|e| e.host_id == Some(2)));
    assert!(state.logs.iter().any(|e| e.host_id.is_none()));
}

#[test]
fn log_host_for_unknown_host_keeps_id_and_empty_alias() {
    let mut state = AppState::demo();
    state.log_host(999, LogLevel::Warn, "gone");
    let entry = state.logs.last().unwrap();
    assert_eq!(entry.host_id, Some(999));
    assert_eq!(entry.host_alias.as_deref(), Some(""));
}

#[test]
fn sftp_transfer_records_host_id() {
    let mut state = AppState::demo();
    let id = state.add_transfer("file.txt".into(), 2);
    let transfer = state.sftp_transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(transfer.host_id, 2);
}

#[test]
fn clearing_logs_for_active_session_keeps_other_hosts() {
    let mut state = AppState::demo();
    let active = state.active_host().unwrap().id;
    state.log(LogLevel::Info, "global");
    state.log_host(active, LogLevel::Info, "active");
    state.log_host(3, LogLevel::Info, "other");
    state.clear_active_logs();
    assert!(state.logs.iter().all(|e| e.host_id != Some(active)));
    assert!(state.logs.iter().any(|e| e.host_id == Some(3)));
    assert!(state.logs.iter().any(|e| e.host_id.is_none()));
}

#[test]
fn clearing_logs_without_active_session_keeps_all_logs() {
    let mut state = AppState::demo();
    state.tabs.clear();
    state.active_tab = None;
    state.log(LogLevel::Info, "global");
    state.log_host(1, LogLevel::Info, "one");
    state.clear_active_logs();
    assert_eq!(state.logs.len(), 2);
    assert!(state.logs.iter().any(|e| e.host_id.is_none()));
    assert!(state.logs.iter().any(|e| e.host_id == Some(1)));
}

#[test]
fn removing_host_retains_running_tunnel_log_context() {
    use termgate_core::model::TunnelStatus;

    let mut state = AppState::demo();
    state.tunnels[2].status = TunnelStatus::Forwarding;
    state.hosts[0].alias = "web-renamed".into();
    state.remove_host(1);
    let info = state.retired_tunnel(3).expect("retired tunnel metadata");
    assert_eq!(info.host_id, 1);
    assert_eq!(info.host_alias, "web-renamed");
    assert_eq!(info.tunnel.name, "Web");
    assert!(state.retired_tunnel(1).is_none());
    assert_eq!(
        state.tunnel_log_host(3),
        Some((1, "web-renamed".to_owned()))
    );
}

#[test]
fn logging_with_alias_snapshot_keeps_deleted_host_tag() {
    let mut state = AppState::demo();
    state.remove_host(1);
    state.log_host_with_alias(1, "web-01", LogLevel::Info, "tunnel stopped");
    let entry = state.logs.last().unwrap();
    assert_eq!(entry.host_id, Some(1));
    assert_eq!(entry.host_alias.as_deref(), Some("web-01"));
}

#[test]
fn running_tunnel_count_only_counts_forwarding_for_host() {
    use termgate_core::model::TunnelStatus;
    let mut state = AppState::demo();
    state.tunnels[2].status = TunnelStatus::Forwarding;
    state.tunnels[0].status = TunnelStatus::Forwarding;
    state.tunnels[1].status = TunnelStatus::Disconnected;
    assert_eq!(state.running_tunnel_count(1), 1);
    assert_eq!(state.running_tunnel_count(2), 1);
    assert_eq!(state.running_tunnel_count(3), 0);
}

#[test]
fn logs_open_is_hidden_by_default() {
    let state = AppState::demo();
    assert!(!state.logs_open);
}

#[test]
fn logs_for_host_only_returns_that_host_entries() {
    let mut state = AppState::demo();
    state.log(LogLevel::Info, "global");
    state.log_host(1, LogLevel::Info, "one");
    state.log_host(2, LogLevel::Warn, "two");
    let entries = state.logs_for_host(1);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].message, "one");
    assert!(state.logs_for_host(3).is_empty());
}
