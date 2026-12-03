use crate::calendar::Timestamp;
use ha_app_kit_runtime::installation::heartbeat_is_current;
pub use ha_app_kit_runtime::installation::{BackupReport, BackupStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Instant;
use tokio::sync::RwLock;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PresenceReport {
    pub version: String,
    pub backup: BackupReport,
    #[serde(default)]
    pub owner_id: Option<String>,
}
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct InstallationReport {
    pub version: String,
    pub integration_connected: bool,
    pub backup: BackupReport,
}
struct Presence {
    received_at: Instant,
    backup: BackupReport,
    owner_id: Option<String>,
}
#[derive(Default)]
pub struct Installation {
    presence: RwLock<Option<Presence>>,
}
impl Installation {
    pub async fn report(&self) -> InstallationReport {
        let presence = self.presence.read().await;
        let current = presence
            .as_ref()
            .filter(|p| heartbeat_is_current(p.received_at));
        InstallationReport {
            version: env!("CARGO_PKG_VERSION").into(),
            integration_connected: current.is_some(),
            backup: current.map(|p| p.backup.clone()).unwrap_or_default(),
        }
    }
    pub async fn is_owner(&self, id: &str) -> bool {
        self.presence.read().await.as_ref().is_some_and(|presence| {
            heartbeat_is_current(presence.received_at) && presence.owner_id.as_deref() == Some(id)
        })
    }
    pub async fn record(&self, report: PresenceReport) -> Result<(), crate::error::Error> {
        if report
            .owner_id
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 197 || id.chars().any(char::is_control))
            || report.version.len() > 40
            || semver::Version::parse(&report.version).is_err()
            || report
                .backup
                .last_backup
                .is_some_and(|at| at < 0 || at > Timestamp::now().unix_seconds() + 60)
        {
            return Err(crate::error::Error::Invalid("invalid integration report"));
        }
        *self.presence.write().await = Some(Presence {
            received_at: Instant::now(),
            backup: report.backup,
            owner_id: report.owner_id,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::installation::{BackupReport, Installation, Presence, PresenceReport};
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn instruction_owner_expires_with_the_integration_presence_lease() {
        let installation = Installation::default();
        assert!(!installation.is_owner("example-owner").await);
        installation
            .record(PresenceReport {
                version: env!("CARGO_PKG_VERSION").into(),
                backup: BackupReport::default(),
                owner_id: Some("example-owner".into()),
            })
            .await
            .unwrap();
        assert!(installation.is_owner("example-owner").await);
        assert!(!installation.is_owner("example-admin").await);
        *installation.presence.write().await = Some(Presence {
            received_at: Instant::now() - Duration::from_secs(180),
            backup: BackupReport::default(),
            owner_id: Some("example-owner".into()),
        });
        assert!(!installation.is_owner("example-owner").await);
        assert!(!installation.report().await.integration_connected);
        let legacy: PresenceReport = serde_json::from_str(
            r#"{"version":"0.3.0","backup":{"status":"unavailable","last_backup":null}}"#,
        )
        .unwrap();
        installation.record(legacy).await.unwrap();
        assert!(!installation.is_owner("example-owner").await);
    }
}
