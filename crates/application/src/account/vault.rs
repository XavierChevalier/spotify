use std::sync::Arc;

use sillon_domain::UserProfile;

use crate::{
    library::{RECENT_SEARCHES_KEY, RESUME_KEY},
    ports::{PortError, PortResult, Secret, SecretStore, StateStore},
};

const REFRESH_TOKEN: &str = "account.refresh-token";
const IN_APP_CREDENTIALS: &str = "account.in-app-credentials";
/// Every name a [`SecretStore`] has to accept, for the tests of its implementations.
pub const SECRET_NAMES: [&str; 2] = [REFRESH_TOKEN, IN_APP_CREDENTIALS];
const CLIENT_ID: &str = "account.client-id";
/// Whose library the local copy is. Outlives a revoked authorization.
const OWNER: &str = "account.owner";

/// What a session leaves behind, enough to open it again without network.
pub(super) struct StoredSession {
    pub client_id: String,
    pub refresh: Secret,
    pub owner: UserProfile,
}

/// Everything the account keeps from one run to the next.
#[derive(Clone)]
pub(super) struct Vault {
    pub secrets: Arc<dyn SecretStore>,
    pub state: Arc<dyn StateStore>,
}

impl Vault {
    pub fn session(&self) -> PortResult<Option<StoredSession>> {
        let Some(refresh) = self.secrets.load(REFRESH_TOKEN)? else { return Ok(None) };
        let (Some(client_id), Some(owner)) = (self.state.load(CLIENT_ID)?, self.owner()?) else {
            return Ok(None);
        };
        Ok(Some(StoredSession { client_id, refresh, owner }))
    }

    pub fn client_id(&self) -> Option<String> {
        self.state.load(CLIENT_ID).ok().flatten()
    }

    pub fn owner(&self) -> PortResult<Option<UserProfile>> {
        let text = self.state.load(OWNER)?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    /// The refresh token goes last: an interrupted write leaves no session rather than a session
    /// under the wrong name.
    pub fn save_session(&self, session: &StoredSession) -> PortResult<()> {
        self.secrets.delete(REFRESH_TOKEN)?;
        let owner = serde_json::to_string(&session.owner);
        let owner = owner.map_err(|error| PortError::Storage(error.to_string()))?;
        self.state.save(OWNER, &owner)?;
        self.state.save(CLIENT_ID, &session.client_id)?;
        self.save_refresh(&session.refresh)
    }

    pub fn save_refresh(&self, refresh: &Secret) -> PortResult<()> {
        self.secrets.save(REFRESH_TOKEN, refresh)
    }

    pub fn delete_refresh(&self) -> PortResult<()> {
        self.secrets.delete(REFRESH_TOKEN)
    }

    pub fn in_app_credentials(&self) -> PortResult<Option<Secret>> {
        self.secrets.load(IN_APP_CREDENTIALS)
    }

    pub fn save_in_app_credentials(&self, credentials: &Secret) -> PortResult<()> {
        self.secrets.save(IN_APP_CREDENTIALS, credentials)
    }

    pub fn delete_in_app_credentials(&self) -> PortResult<()> {
        self.secrets.delete(IN_APP_CREDENTIALS)
    }

    /// Erases what belongs to the user. The client id stays: it identifies the application they
    /// registered, not them. Tries everything, then reports the first failure.
    pub fn erase(&self) -> PortResult<()> {
        [
            self.delete_refresh(),
            self.delete_in_app_credentials(),
            self.state.delete(OWNER),
            self.state.delete(RECENT_SEARCHES_KEY),
            self.state.delete(RESUME_KEY),
        ]
        .into_iter()
        .collect()
    }
}
