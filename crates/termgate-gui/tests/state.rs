use std::path::PathBuf;
use std::sync::Mutex;

use termgate_core::model::Host;
use termgate_core::sftp::RemoteEntry;
use termgate_core::store::Store;
use termgate_core::update::{UpdateAsset, UpdateRelease};
use termgate_gui::i18n::{Language, UNGROUPED};
use termgate_gui::mock::LogLevel;
use termgate_gui::state::{
    AppState, SFTP_CACHE_TTL, SftpConnectionState, SftpDirCache, SftpDirState, SftpPreviewState,
    SftpRequestKind, SftpRequestRoute, TransferKind, path_within, sftp_parent_path,
};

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
fn single_click_selects_panel_host_without_connecting() {
    let mut state = AppState::demo();
    let before_tabs = state.tabs.len();
    let before_active = state.active_tab;
    state.right_open = false;
    state.select_host(3);
    assert_eq!(state.tabs.len(), before_tabs);
    assert_eq!(state.active_tab, before_active);
    assert_eq!(
        state.panel_host().map(|host| host.alias.as_str()),
        Some("cache-01")
    );
    assert!(state.right_open);
    assert_eq!(state.active_host().map(|host| host.id), Some(1));
    // Unknown hosts are ignored.
    state.select_host(999);
    assert_eq!(state.selected_host, Some(3));
}

#[test]
fn selecting_host_with_open_tab_switches_active_terminal() {
    let mut state = AppState::demo();
    assert_eq!(state.active_tab, Some(1));
    state.select_host(2);
    assert_eq!(state.active_tab, Some(2));
    assert_eq!(state.panel_host().map(|host| host.id), Some(2));
    state.select_host(1);
    assert_eq!(state.active_tab, Some(1));
}

#[test]
fn opening_hosts_and_switching_tabs_sync_panel_host() {
    let mut state = AppState::demo();
    state.select_host(3);
    state.open_host(2).unwrap();
    assert_eq!(state.panel_host().map(|host| host.id), Some(2));
    state.open_host(3).unwrap();
    assert_eq!(state.panel_host().map(|host| host.id), Some(3));
    state.activate_tab(1);
    assert_eq!(state.panel_host().map(|host| host.id), Some(1));
    state.activate_tab(999);
    assert_eq!(state.selected_host, Some(1));
}

#[test]
fn closing_or_deleting_selected_host_falls_back_to_active_tab() {
    let mut state = AppState::demo();
    state.select_host(1);
    state.close_tab(1);
    assert_eq!(state.panel_host().map(|host| host.id), Some(2));
    state.select_host(3);
    state.remove_host(3);
    assert_eq!(state.panel_host().map(|host| host.id), Some(2));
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
    let err = state
        .delete_group(UNGROUPED, Language::English)
        .unwrap_err();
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
    state.settings.check_updates = false;
    state.last_update_check = 1_700_000_000;
    state.cached_update_release = Some(UpdateRelease {
        version: "0.2.0".into(),
        tag: "v0.2.0".into(),
        html_url: "https://github.com/X-JS/TermGate/releases/tag/v0.2.0".into(),
        notes: "notes".into(),
        published_at: None,
        asset: Some(UpdateAsset {
            name: "termgate_0.2.0_x64-setup.exe".into(),
            url: "https://example.test/setup.exe".into(),
            size: Some(42),
        }),
        checksums_url: Some("https://example.test/SHA256SUMS.txt".into()),
    });
    state.save().unwrap();

    let reloaded = AppState::load();
    unsafe { std::env::remove_var("TERMGATE_DATA_DIR") };
    assert_eq!(reloaded.settings.download_dir, "D:\\TermGateDownloads");
    assert_eq!(reloaded.settings.font_size, 15.0);
    assert_eq!(reloaded.settings.terminal_font_size, 19.0);
    assert!(reloaded.settings.osc52);
    assert!(!reloaded.settings.check_updates);
    assert_eq!(reloaded.settings.scrollback, 42_000);
    assert_eq!(reloaded.settings.connect_timeout, 42);
    assert_eq!(reloaded.settings.keepalive, 7);
    assert_eq!(reloaded.last_update_check, 1_700_000_000);
    assert_eq!(
        reloaded
            .cached_update_release
            .as_ref()
            .map(|release| release.version.as_str()),
        Some("0.2.0")
    );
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
    let id = state.add_transfer(
        TransferKind::Download,
        "/srv/file.txt".into(),
        2,
        "/tmp/file.txt".into(),
    );
    let transfer = state.sftp_transfers.iter().find(|t| t.id == id).unwrap();
    assert_eq!(transfer.host_id, 2);
    assert_eq!(transfer.kind, TransferKind::Download);
    assert_eq!(transfer.display_name(), "file.txt");
    assert_eq!(transfer.local_path, PathBuf::from("/tmp/file.txt"));
}

#[test]
fn transfer_records_can_be_removed_individually_and_cleared() {
    let mut state = AppState::demo();
    let first = state.add_transfer(
        TransferKind::Upload,
        "a.txt".into(),
        1,
        PathBuf::from("C:/tmp/a.txt"),
    );
    let second = state.add_transfer(
        TransferKind::Download,
        "/srv/b.txt".into(),
        1,
        PathBuf::from("C:/tmp/b.txt"),
    );
    let removed = state.remove_transfer(first).unwrap();
    assert_eq!(removed.id, first);
    assert!(state.remove_transfer(first).is_none());
    assert_eq!(state.sftp_transfers.len(), 1);
    assert_eq!(state.sftp_transfers[0].id, second);

    let cleared = state.clear_transfers();
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].id, second);
    assert!(state.sftp_transfers.is_empty());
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

#[test]
fn closing_last_tab_for_host_clears_host_has_tabs() {
    let mut state = AppState::demo();
    assert!(state.host_has_tabs(1));
    let tab_id = state
        .tabs
        .iter()
        .find(|tab| tab.host_id == 1)
        .map(|tab| tab.id)
        .unwrap();
    state.close_tab(tab_id);
    assert!(!state.host_has_tabs(1));
    assert!(state.host_has_tabs(2));
}

fn remote_entry(path: &str, is_dir: bool) -> RemoteEntry {
    RemoteEntry {
        name: path.rsplit('/').next().unwrap_or(path).to_owned(),
        path: path.to_owned(),
        is_dir,
        size: 0,
        mode: if is_dir { "d755" } else { "-644" }.into(),
        mtime: "—".into(),
    }
}

fn cache(entries: Vec<RemoteEntry>, loaded_at: f64) -> SftpDirCache {
    SftpDirCache {
        entries,
        loaded_at,
        state: SftpDirState::Ready,
    }
}

#[test]
fn sftp_cache_ttl_and_invalidation_cover_subtrees() {
    assert!(path_within("/a/b", "/a"));
    assert!(path_within("/a", "/a"));
    assert!(!path_within("/ab", "/a"));
    assert!(path_within("/a", "/"));
    assert_eq!(sftp_parent_path("/a/b"), "/a");
    assert_eq!(sftp_parent_path("/a"), "/");
    assert_eq!(sftp_parent_path("/"), "/");

    let mut state = AppState::demo();
    assert!(cache(vec![], 10.0).is_fresh(10.0 + SFTP_CACHE_TTL - 0.1));
    assert!(!cache(vec![], 10.0).is_fresh(10.0 + SFTP_CACHE_TTL));
    assert!(
        !SftpDirCache {
            entries: vec![],
            loaded_at: 10.0,
            state: SftpDirState::Loading,
        }
        .is_fresh(10.1)
    );

    state
        .sftp_cache
        .insert((1, "/a".into()), cache(vec![], 1.0));
    state
        .sftp_cache
        .insert((1, "/a/b".into()), cache(vec![], 1.0));
    state
        .sftp_cache
        .insert((1, "/a/b/c".into()), cache(vec![], 1.0));
    state
        .sftp_cache
        .insert((1, "/other".into()), cache(vec![], 1.0));
    state
        .sftp_cache
        .insert((2, "/a".into()), cache(vec![], 1.0));
    state.sftp_expanded.insert((1, "/a".into()));
    state.sftp_expanded.insert((1, "/a/b".into()));
    state.sftp_expanded.insert((1, "/other".into()));

    state.sftp_invalidate_path(1, "/a/b");
    assert!(!state.sftp_cache.contains_key(&(1, "/a".to_owned())));
    assert!(!state.sftp_cache.contains_key(&(1, "/a/b".to_owned())));
    assert!(!state.sftp_cache.contains_key(&(1, "/a/b/c".to_owned())));
    assert!(state.sftp_cache.contains_key(&(1, "/other".to_owned())));
    assert!(state.sftp_cache.contains_key(&(2, "/a".to_owned())));
    assert!(!state.sftp_expanded.contains(&(1, "/a/b".to_owned())));
    assert!(state.sftp_expanded.contains(&(1, "/a".to_owned())));
    assert!(state.sftp_expanded.contains(&(1, "/other".to_owned())));

    state.sftp_invalidate_host(1);
    assert!(state.sftp_cache.keys().all(|(host, _)| *host != 1));
    assert!(state.sftp_expanded.iter().all(|(host, _)| *host != 1));
    assert!(state.sftp_cache.contains_key(&(2, "/a".to_owned())));
}

#[test]
fn sftp_listing_routes_are_matched_and_stale_responses_dropped() {
    let mut state = AppState::demo();
    state.sftp_requests.insert(
        1,
        SftpRequestRoute {
            host_id: 1,
            path: "/a".into(),
            kind: SftpRequestKind::Current,
        },
    );
    state.sftp_requests.insert(
        2,
        SftpRequestRoute {
            host_id: 1,
            path: "/a/b".into(),
            kind: SftpRequestKind::Expand,
        },
    );
    assert!(state.take_sftp_listing_route(1, 1, "/a").is_some());
    assert!(state.take_sftp_listing_route(2, 1, "/wrong").is_none());
    assert!(!state.sftp_requests.contains_key(&2));
    assert!(state.take_sftp_listing_route(2, 1, "/a/b").is_none());
    assert!(state.take_sftp_listing_route(99, 1, "/a").is_none());
}

#[test]
fn sftp_expansion_cache_lookup_and_invalidation() {
    let mut state = AppState::demo();
    {
        let host_state = state.sftp_host_state_mut(1);
        host_state.connection = SftpConnectionState::Connected;
        host_state.path = "/a".into();
        host_state.entries = vec![remote_entry("/a/b", true)];
    }
    state.sftp_cache.insert(
        (1, "/a/b".into()),
        cache(vec![remote_entry("/a/b/file.txt", false)], 5.0),
    );
    state.sftp_expanded.insert((1, "/a/b".into()));
    assert_eq!(
        state
            .sftp_entry_by_path(1, "/a/b/file.txt")
            .map(|entry| entry.name),
        Some("file.txt".into())
    );
    state.sftp_prune_expired_expanded(1, 5.0);
    assert!(state.sftp_expanded.contains(&(1, "/a/b".to_owned())));
    state.sftp_prune_expired_expanded(1, 5.0 + SFTP_CACHE_TTL + 1.0);
    assert!(state.sftp_expanded.is_empty());

    state.sftp_expanded.insert((1, "/a".into()));
    state.sftp_expanded.insert((1, "/a/b".into()));
    state.sftp_expanded.insert((1, "/ab".into()));
    state.sftp_collapse(1, "/a");
    assert!(!state.sftp_expanded.contains(&(1, "/a".to_owned())));
    assert!(!state.sftp_expanded.contains(&(1, "/a/b".to_owned())));
    assert!(state.sftp_expanded.contains(&(1, "/ab".to_owned())));
}

#[test]
fn closing_host_tab_keeps_background_sftp_state_for_other_hosts() {
    let mut state = AppState::demo();
    {
        let host_state = state.sftp_host_state_mut(1);
        host_state.connection = SftpConnectionState::Connected;
        host_state.path = "/var/log".into();
        host_state.path_input = "/var/log".into();
        host_state.entries = vec![remote_entry("/var/log/syslog", false)];
    }
    let tab_id = state
        .tabs
        .iter()
        .find(|tab| tab.host_id == 1)
        .map(|tab| tab.id)
        .unwrap();
    state.close_tab(tab_id);
    assert!(state.sftp_is_connected(1));
    let kept = state.sftp_host_state(1).unwrap();
    assert_eq!(kept.path, "/var/log");
    assert_eq!(kept.entries.len(), 1);

    state.select_host(2);
    assert!(!state.sftp_is_connected(2));
    assert!(state.sftp_is_connected(1));
    state.select_host(1);
    assert_eq!(
        state.sftp_host_state(1).map(|host| host.path.as_str()),
        Some("/var/log")
    );
}

#[test]
fn sftp_navigation_tracks_back_and_forward_per_host() {
    let mut state = AppState::demo();
    state.sftp_host_state_mut(1).connection = SftpConnectionState::Connected;
    state.sftp_navigate_to(1, "/a".into());
    state.sftp_navigate_to(1, "/a/b".into());
    assert_eq!(state.sftp_host_state(1).unwrap().path, "/a/b");
    assert_eq!(state.sftp_go_back(1), Some("/a".to_owned()));
    assert_eq!(state.sftp_go_back(1), Some("/".to_owned()));
    assert_eq!(state.sftp_go_back(1), None);
    assert_eq!(state.sftp_go_forward(1), Some("/a".to_owned()));
    assert_eq!(state.sftp_go_forward(1), Some("/a/b".to_owned()));
    assert_eq!(state.sftp_go_forward(1), None);

    state.sftp_go_back(1);
    state.sftp_navigate_to(1, "/c".into());
    assert_eq!(state.sftp_go_forward(1), None);
    assert_eq!(state.sftp_host_state(1).unwrap().path, "/c");
    assert!(!state.sftp_is_connected(2));
}

#[test]
fn sftp_disconnect_clears_host_state_and_cache_only_for_that_host() {
    let mut state = AppState::demo();
    for host_id in [1, 2] {
        let host_state = state.sftp_host_state_mut(host_id);
        host_state.connection = SftpConnectionState::Connected;
        host_state.path = "/data".into();
        host_state.entries = vec![remote_entry("/data/a", false)];
        state
            .sftp_cache
            .insert((host_id, "/data".into()), cache(vec![], 1.0));
        state.sftp_expanded.insert((host_id, "/data".into()));
    }
    state.sftp_disconnect_host(1);
    assert!(state.sftp_host_state(1).is_none());
    assert!(state.sftp_cache.keys().all(|(host, _)| *host != 1));
    assert!(state.sftp_expanded.iter().all(|(host, _)| *host != 1));
    assert!(state.sftp_is_connected(2));
    assert!(state.sftp_cache.contains_key(&(2, "/data".to_owned())));
}

#[test]
fn sftp_preview_tracks_request_and_clears_on_host_disconnect() {
    let mut state = AppState::demo();
    let request_id = state.open_sftp_preview(1, "/a/file.txt".into(), "file.txt".into());
    let preview = state.sftp_preview.as_ref().unwrap();
    assert_eq!(preview.host_id, 1);
    assert_eq!(preview.request_id, request_id);
    assert_eq!(preview.path, "/a/file.txt");
    assert_eq!(preview.name, "file.txt");
    assert_eq!(preview.state, SftpPreviewState::Loading);

    state.sftp_disconnect_host(2);
    assert!(state.sftp_preview.is_some());
    state.sftp_disconnect_host(1);
    assert!(state.sftp_preview.is_none());

    let next_id = state.open_sftp_preview(1, "/b.txt".into(), "b.txt".into());
    assert!(next_id > request_id);
    state.close_sftp_preview();
    assert!(state.sftp_preview.is_none());
}
