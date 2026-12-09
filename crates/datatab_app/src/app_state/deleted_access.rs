use super::AppState;
use datatab_core::{AccessKind, ConnectionProfile};
use datatab_storage::error::StorageError;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum RemovedAccess {
    Proxy(Uuid),
    Ssh(Uuid),
}

impl RemovedAccess {
    fn affects(self, profile: &ConnectionProfile) -> bool {
        match self {
            Self::Proxy(id) => {
                profile.proxy_profile_id == Some(id)
                    || matches!(profile.access_kind, Some(AccessKind::Proxy { proxy_profile_id }) if proxy_profile_id == id)
            }
            Self::Ssh(id) => {
                profile.config.ssh_tunnel_profile_id() == Some(id)
                    || matches!(profile.access_kind, Some(AccessKind::Ssh { ssh_tunnel_profile_id }) if ssh_tunnel_profile_id == id)
            }
        }
    }
}

impl AppState {
    /// Names of the connections that deleting the proxy would switch to a
    /// direct connection, in profile-list order.
    ///
    /// Uses the same predicate as the delete itself, so the count in the
    /// confirmation dialog matches what the delete changes.
    pub fn connections_using_proxy(&self, proxy_id: Uuid) -> Vec<String> {
        self.connections_affected_by(RemovedAccess::Proxy(proxy_id))
    }

    /// Names of the connections that deleting the SSH tunnel would switch to a
    /// direct connection, in profile-list order.
    ///
    /// Uses the same predicate as the delete itself, so the count in the
    /// confirmation dialog matches what the delete changes.
    pub fn connections_using_ssh_tunnel(&self, tunnel_id: Uuid) -> Vec<String> {
        self.connections_affected_by(RemovedAccess::Ssh(tunnel_id))
    }

    fn connections_affected_by(&self, removed: RemovedAccess) -> Vec<String> {
        self.facade
            .profiles
            .profiles
            .iter()
            .filter(|profile| removed.affects(profile))
            .map(|profile| profile.name.clone())
            .collect()
    }

    pub(super) fn delete_access_profile(
        &mut self,
        removed: RemovedAccess,
    ) -> Result<(), StorageError> {
        let affected: Vec<Uuid> = self
            .facade
            .profiles
            .profiles
            .iter()
            .filter(|profile| removed.affects(profile))
            .map(|profile| profile.id)
            .collect();
        let connection = self.storage_runtime.datatab_db();
        let sqlite_error = |source| StorageError::Sqlite {
            path: "datatab.db".into(),
            source,
        };
        let transaction = connection.unchecked_transaction().map_err(sqlite_error)?;
        let repository = self.storage_runtime.connection_profiles();
        for id in &affected {
            let id = id.to_string();
            let mut stored = repository.get(&id)?.ok_or_else(|| {
                StorageError::Data(format!("Connection profile {id} is not saved"))
            })?;
            stored.access_kind = Some("direct".into());
            stored.access_provider = None;
            stored.proxy_profile_id = None;
            stored.ssh_tunnel_profile_id = None;
            repository.upsert(&stored)?;
            if let Some(mut config) = repository.driver_configs().get_for_profile(&id)? {
                config.ssh_tunnel_host = None;
                config.ssh_tunnel_port = None;
                config.ssh_tunnel_user = None;
                config.ssh_tunnel_auth_method = "private_key".into();
                config.ssh_tunnel_key_path = None;
                config.ssh_tunnel_passphrase_secret_ref = None;
                config.ssh_tunnel_password_secret_ref = None;
                config.ssh_config_host = None;
                repository.driver_configs().upsert(&config)?;
            }
        }
        match removed {
            RemovedAccess::Proxy(id) => self
                .storage_runtime
                .proxy_profiles()
                .delete(&id.to_string())?,
            RemovedAccess::Ssh(id) => self.storage_runtime.ssh_tunnels().delete(&id.to_string())?,
        }
        transaction.commit().map_err(sqlite_error)?;
        for profile in &mut self.facade.profiles.profiles {
            if removed.affects(profile) {
                profile.access_kind = Some(AccessKind::Direct);
                profile.proxy_profile_id = None;
                profile.config.assign_ssh_tunnel(None, None);
            }
        }
        Ok(())
    }
}
