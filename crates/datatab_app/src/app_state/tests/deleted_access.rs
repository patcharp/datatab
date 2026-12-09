use super::*;

struct NoSecretStore;

impl SecretStore for NoSecretStore {
    fn is_available(&self) -> bool {
        false
    }
    fn get(&self, _: &str) -> Result<Option<SecretString>, DbError> {
        panic!("secret access")
    }
    fn set(&self, _: &str, _: &SecretString) -> Result<(), DbError> {
        panic!("secret access")
    }
    fn delete(&self, _: &str) -> Result<(), DbError> {
        panic!("secret access")
    }
}

fn test_state() -> AppState {
    let mut state = test_state_with_profiles(HashMap::new(), Vec::new());
    state.facade.secrets = datatab_core::SecretManager::new(Box::new(NoSecretStore));
    state
}

fn assert_delete_audit(state: &AppState, id: Uuid, outcome: &str) {
    let events = state
        .audit_service
        .query_extended(&Default::default())
        .expect("audit query");
    assert!(events.iter().any(
        |event| event.action.as_deref() == Some(CONFIG_DELETE.as_str())
            && event.object_id.as_deref() == Some(id.to_string().as_str())
            && event.outcome.as_deref() == Some(outcome)
    ));
}

#[test]
fn deleted_access_proxy_does_not_return() {
    let mut state = test_state();
    let proxy = datatab_core::ProxyProfile::new("fixture", datatab_core::ProxyKind::Socks5);
    let id = proxy.id;
    state.add_proxy(proxy);
    state.remove_proxy(0).expect("remove proxy");
    assert_delete_audit(&state, id, "success");
    let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
    assert!(!loaded.proxy_profiles.iter().any(|proxy| proxy.id == id));
}

#[test]
fn deleted_access_ssh_tunnel_does_not_return() {
    let mut state = test_state();
    let tunnel = SshTunnelProfile::new(
        "fixture",
        datatab_core::SshTunnelConfig {
            host: "127.0.0.1".into(),
            port: 22,
            user: "fixture".into(),
            auth_method: datatab_core::SshAuthMethod::Password,
            ssh_config_host: None,
        },
    );
    let id = tunnel.id;
    state.add_ssh_tunnel(tunnel);
    state.remove_ssh_tunnel(0).expect("remove tunnel");
    assert_delete_audit(&state, id, "success");
    let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
    assert!(!loaded.ssh_tunnels.iter().any(|tunnel| tunnel.id == id));
}

#[test]
fn deleted_access_references_become_direct_and_other_profiles_stay_unchanged() {
    for ssh in [false, true] {
        let mut state = test_state();
        let proxy = datatab_core::ProxyProfile::new("proxy", datatab_core::ProxyKind::Socks5);
        let tunnel = SshTunnelProfile::new(
            "tunnel",
            datatab_core::SshTunnelConfig {
                host: "127.0.0.1".into(),
                port: 22,
                user: "fixture".into(),
                auth_method: datatab_core::SshAuthMethod::Password,
                ssh_config_host: None,
            },
        );
        state.add_proxy(proxy.clone());
        state.add_ssh_tunnel(tunnel.clone());
        let mut referenced = ConnectionProfile::new("referenced", DbConfig::default_postgres());
        if ssh {
            referenced.access_kind = Some(AccessKind::Ssh {
                ssh_tunnel_profile_id: tunnel.id,
            });
            referenced
                .config
                .assign_ssh_tunnel(Some(tunnel.config.clone()), Some(tunnel.id));
        } else {
            referenced.access_kind = Some(AccessKind::Proxy {
                proxy_profile_id: proxy.id,
            });
            referenced.proxy_profile_id = Some(proxy.id);
        }
        let mut unrelated = ConnectionProfile::new("unrelated", DbConfig::default_postgres());
        unrelated
            .config
            .assign_ssh_tunnel(Some(tunnel.config.clone()), None);
        let expected_unrelated = serde_json::to_string(&unrelated.config).expect("serialize");
        state.facade.profiles.profiles = vec![referenced.clone(), unrelated.clone()];
        crate::config_loader::save_profiles(
            &state.storage_runtime,
            &state.facade.profiles.profiles,
            &Default::default(),
        )
        .expect("save fixtures");
        if ssh {
            state.remove_ssh_tunnel(0).expect("remove tunnel");
        } else {
            state.remove_proxy(0).expect("remove proxy");
        }
        let current = &state.facade.profiles.profiles;
        assert!(matches!(current[0].access_kind, Some(AccessKind::Direct)));
        assert!(current[0].config.ssh_tunnel().is_none());
        assert!(current[0].config.ssh_tunnel_profile_id().is_none());
        assert!(current[0].proxy_profile_id.is_none());
        assert_eq!(
            serde_json::to_string(&current[1].config).expect("serialize"),
            expected_unrelated
        );
        crate::config_loader::save_profiles(&state.storage_runtime, current, &Default::default())
            .expect("save profiles after deletion");
        let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
        let saved = loaded
            .profiles
            .iter()
            .find(|p| p.id == referenced.id)
            .expect("profile");
        assert!(matches!(saved.access_kind, Some(AccessKind::Direct)));
        assert!(saved.config.ssh_tunnel().is_none());
        let saved_unrelated = loaded
            .profiles
            .iter()
            .find(|p| p.id == unrelated.id)
            .expect("unrelated");
        assert_eq!(
            serde_json::to_string(&saved_unrelated.config).expect("serialize"),
            expected_unrelated
        );
    }
}

#[test]
fn deleted_access_failure_rolls_back_profiles_and_row() {
    for fail_delete in [false, true] {
        let mut state = test_state();
        let proxy = datatab_core::ProxyProfile::new("proxy", datatab_core::ProxyKind::Socks5);
        state.add_proxy(proxy.clone());
        let mut profile = ConnectionProfile::new("referenced", DbConfig::default_postgres());
        profile.proxy_profile_id = Some(proxy.id);
        profile.access_kind = Some(AccessKind::Proxy {
            proxy_profile_id: proxy.id,
        });
        state.facade.profiles.profiles.push(profile.clone());
        crate::config_loader::save_profiles(
            &state.storage_runtime,
            &[profile],
            &Default::default(),
        )
        .expect("save fixture");
        let trigger = if fail_delete {
            "CREATE TRIGGER fail_access_delete BEFORE DELETE ON cfg_proxy_profiles BEGIN SELECT RAISE(ABORT, 'fixture'); END;"
        } else {
            "CREATE TRIGGER fail_access_save BEFORE UPDATE ON cfg_connection_profiles BEGIN SELECT RAISE(ABORT, 'fixture'); END;"
        };
        state
            .storage_runtime
            .datatab_db()
            .execute_batch(trigger)
            .expect("create failure trigger");
        assert!(state.remove_proxy(0).is_none());
        assert_delete_audit(&state, proxy.id, "failure");
        assert_eq!(
            state.facade.profiles.profiles[0].proxy_profile_id,
            Some(proxy.id)
        );
        let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
        assert!(loaded.proxy_profiles.iter().any(|p| p.id == proxy.id));
        assert_eq!(loaded.profiles[0].proxy_profile_id, Some(proxy.id));
    }
}

#[test]
fn deleted_access_tunnel_delete_failure_rolls_back() {
    let mut state = test_state();
    let tunnel = SshTunnelProfile::new(
        "tunnel",
        datatab_core::SshTunnelConfig {
            host: "127.0.0.1".into(),
            port: 22,
            user: "fixture".into(),
            auth_method: datatab_core::SshAuthMethod::Password,
            ssh_config_host: None,
        },
    );
    state.add_ssh_tunnel(tunnel.clone());
    let mut profile = ConnectionProfile::new("referenced", DbConfig::default_postgres());
    profile.access_kind = Some(AccessKind::Ssh {
        ssh_tunnel_profile_id: tunnel.id,
    });
    profile
        .config
        .assign_ssh_tunnel(Some(tunnel.config.clone()), None);
    crate::config_loader::save_profiles(
        &state.storage_runtime,
        std::slice::from_ref(&profile),
        &Default::default(),
    )
    .expect("save fixture");
    state.facade.profiles.profiles.push(profile);
    state.storage_runtime.datatab_db().execute_batch("CREATE TRIGGER fail_tunnel_delete BEFORE DELETE ON cfg_ssh_tunnel_profiles BEGIN SELECT RAISE(ABORT, 'fixture'); END;").expect("create failure trigger");
    assert!(state.remove_ssh_tunnel(0).is_none());
    assert_delete_audit(&state, tunnel.id, "failure");
    let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
    assert!(loaded.ssh_tunnels.iter().any(|t| t.id == tunnel.id));
    assert!(
        matches!(loaded.profiles[0].access_kind, Some(AccessKind::Ssh { ssh_tunnel_profile_id }) if ssh_tunnel_profile_id == tunnel.id)
    );
    assert!(loaded.profiles[0].config.ssh_tunnel().is_some());
}

#[test]
fn deleted_access_clears_all_driver_config_and_external_access_references() {
    let mut state = test_state();
    let tunnel = SshTunnelProfile::new(
        "tunnel",
        datatab_core::SshTunnelConfig {
            host: "127.0.0.1".into(),
            port: 22,
            user: "fixture".into(),
            auth_method: datatab_core::SshAuthMethod::Password,
            ssh_config_host: None,
        },
    );
    state.add_ssh_tunnel(tunnel.clone());
    let configs = [
        DbConfig::default_postgres(),
        DbConfig::default_mysql(),
        DbConfig::default_mongodb(),
        DbConfig::default_redis(),
        DbConfig::default_sqlserver(),
        DbConfig::default_redshift(),
        DbConfig::default_cassandra(),
    ];
    let mut profiles: Vec<_> = configs
        .into_iter()
        .map(|mut config| {
            config.assign_ssh_tunnel(Some(tunnel.config.clone()), Some(tunnel.id));
            ConnectionProfile::new("driver reference", config)
        })
        .collect();
    let mut external = ConnectionProfile::new(
        "external",
        DbConfig::External {
            kind: DbKind::Postgres,
            values: Default::default(),
        },
    );
    external.access_kind = Some(AccessKind::Ssh {
        ssh_tunnel_profile_id: tunnel.id,
    });
    profiles.push(external);
    crate::config_loader::save_profiles(&state.storage_runtime, &profiles, &Default::default())
        .expect("save fixtures");
    state.facade.profiles.profiles = profiles;
    state.remove_ssh_tunnel(0).expect("remove tunnel");
    for profile in &state.facade.profiles.profiles {
        assert!(matches!(profile.access_kind, Some(AccessKind::Direct)));
        assert!(profile.config.ssh_tunnel().is_none());
        assert!(profile.config.ssh_tunnel_profile_id().is_none());
    }
    let loaded = crate::config_loader::load_config(&state.storage_runtime).expect("reload");
    assert_eq!(loaded.profiles.len(), 8);
    assert!(
        loaded
            .profiles
            .iter()
            .all(|p| matches!(p.access_kind, Some(AccessKind::Direct))
                && p.config.ssh_tunnel().is_none())
    );
}

#[test]
fn deleted_access_proxy_access_kind_and_list_order() {
    let mut state = test_state();
    let proxies: Vec<_> = ["first", "removed", "last"]
        .into_iter()
        .map(|name| datatab_core::ProxyProfile::new(name, datatab_core::ProxyKind::Socks5))
        .collect();
    for proxy in &proxies {
        state.add_proxy(proxy.clone());
    }
    let mut profile = ConnectionProfile::new(
        "external",
        DbConfig::External {
            kind: DbKind::Postgres,
            values: Default::default(),
        },
    );
    profile.access_kind = Some(AccessKind::Proxy {
        proxy_profile_id: proxies[1].id,
    });
    crate::config_loader::save_profiles(
        &state.storage_runtime,
        std::slice::from_ref(&profile),
        &Default::default(),
    )
    .expect("save fixture");
    state.facade.profiles.profiles.push(profile);
    state.remove_proxy(1).expect("remove proxy");
    assert_eq!(
        state
            .proxies()
            .iter()
            .map(|proxy| proxy.id)
            .collect::<Vec<_>>(),
        [proxies[0].id, proxies[2].id]
    );
    assert!(matches!(
        state.facade.profiles.profiles[0].access_kind,
        Some(AccessKind::Direct)
    ));
}

#[test]
fn connections_using_proxy_counts_access_kind_only_links() {
    let mut state = test_state();
    let proxy = datatab_core::ProxyProfile::new("proxy", datatab_core::ProxyKind::Socks5);
    let proxy_id = proxy.id;
    state.add_proxy(proxy);

    let mut linked = ConnectionProfile::new("access-kind only", DbConfig::default_postgres());
    linked.access_kind = Some(AccessKind::Proxy {
        proxy_profile_id: proxy_id,
    });
    let unrelated = ConnectionProfile::new("unrelated", DbConfig::default_postgres());
    state.facade.profiles.profiles = vec![linked, unrelated];

    assert_eq!(
        state.connections_using_proxy(proxy_id),
        vec!["access-kind only".to_string()]
    );
}

#[test]
fn connections_using_ssh_tunnel_counts_access_kind_only_links() {
    let mut state = test_state();
    let tunnel = SshTunnelProfile::new(
        "tunnel",
        datatab_core::SshTunnelConfig {
            host: "127.0.0.1".into(),
            port: 22,
            user: "fixture".into(),
            auth_method: datatab_core::SshAuthMethod::Password,
            ssh_config_host: None,
        },
    );
    let tunnel_id = tunnel.id;
    state.add_ssh_tunnel(tunnel);

    let mut linked = ConnectionProfile::new("access-kind only", DbConfig::default_postgres());
    linked.access_kind = Some(AccessKind::Ssh {
        ssh_tunnel_profile_id: tunnel_id,
    });
    let unrelated = ConnectionProfile::new("unrelated", DbConfig::default_postgres());
    state.facade.profiles.profiles = vec![linked, unrelated];

    assert_eq!(
        state.connections_using_ssh_tunnel(tunnel_id),
        vec!["access-kind only".to_string()]
    );
}
