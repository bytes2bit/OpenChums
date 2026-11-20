//! Optional best-effort delivery for newly committed alerts through a connector.
use crate::logging::Logger;
use openchums_client_api::ChangeFeed;
use openchums_core::{ChumRepository, Notifier, PortResult};
use openchums_protocol::{Alert, ChumId};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
use tokio::{sync::broadcast::error::RecvError, task::JoinHandle};

pub struct Notifications(JoinHandle<()>);

impl Notifications {
    pub fn start(
        feed: Arc<ChangeFeed>,
        chums: Arc<dyn ChumRepository>,
        notifier: Arc<dyn Notifier>,
        log: Arc<Logger>,
    ) -> PortResult<Self> {
        // Startup calls this before task admission and before the Client API starts listening.
        let mut wake = feed.signal();
        let mut positions = BTreeMap::new();
        for chum in chums.list()? {
            positions.insert(chum.id.clone(), feed.latest(&chum.id)?);
        }
        Ok(Self(tokio::spawn(async move {
            loop {
                let ids = match wake.recv().await {
                    Ok(id) => vec![id],
                    Err(RecvError::Lagged(_)) => match chums.list() {
                        Ok(all) => all.into_iter().map(|chum| chum.id).collect(),
                        Err(_) => {
                            log.warn("notifications.catchup_failed", json!({}));
                            continue;
                        }
                    },
                    Err(RecvError::Closed) => return,
                };
                for id in ids {
                    if deliver(
                        &feed,
                        notifier.as_ref(),
                        &log,
                        &id,
                        positions.entry(id.clone()).or_default(),
                    )
                    .await
                    .is_err()
                    {
                        log.warn("notifications.read_failed", json!({"chum": id}));
                    }
                }
            }
        })))
    }

    pub async fn stop(mut self) {
        self.0.abort();
        // The join is solely to drain cancellation before the connector is shut down.
        let _ = (&mut self.0).await;
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn deliver(
    feed: &ChangeFeed,
    notifier: &dyn Notifier,
    log: &Logger,
    id: &ChumId,
    position: &mut u64,
) -> PortResult<()> {
    loop {
        // The stream read observes the committed transaction, even if its wake was sent earlier.
        let events = feed.since(id, *position, 64)?;
        if events.is_empty() {
            return Ok(());
        }
        for event in events {
            *position = event.seq.get();
            if event.kind.as_str() == "alert.created"
                && let Some(alert) = event.data.get("alert")
                && let Ok(alert) = serde_json::from_value::<Alert>(alert.clone())
            {
                let id = alert.id.clone();
                if notifier.notify(alert).await.is_err() {
                    log.warn("notifications.delivery_failed", json!({"alert": id}));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::LogLevel, publishing};
    use openchums_core::BoxFuture;
    use openchums_protocol::{AlertKind, AlertState, Clock, ErrorCode, ErrorEnvelope, IdGenExt, Text};
    use openchums_testkit::{ScenarioOptions, start_scenario};
    use std::time::Duration;
    use tokio::sync::mpsc;

    struct Recording(mpsc::UnboundedSender<Alert>);

    impl Notifier for Recording {
        fn notify(&self, alert: Alert) -> BoxFuture<'_, PortResult<()>> {
            Box::pin(async move {
                let kind = alert.kind;
                self.0.send(alert).unwrap();
                if kind == AlertKind::Finding {
                    return Err(ErrorEnvelope::new(ErrorCode::Unavailable, "Delivery refused.").unwrap());
                }
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn s_123_delivers_committed_alerts_and_keeps_failed_deliveries_in_openchums() {
        let sc = start_scenario(ScenarioOptions::default()).unwrap();
        let chum = sc.add_chum().unwrap();
        let feed = ChangeFeed::new(sc.repos.stream.clone(), sc.clock.clone());
        let repos = publishing(sc.repos.clone(), feed.clone());
        let (tx, mut received) = mpsc::unbounded_channel();
        let log = Arc::new(Logger::new(
            LogLevel::Warn,
            sc.clock.clone(),
            Box::new(std::io::sink()),
        ));
        let notifications =
            Notifications::start(feed, repos.chums.clone(), Arc::new(Recording(tx)), log).unwrap();
        let make = |kind, action_id| Alert {
            id: sc.ids.next().unwrap(),
            chum_id: chum.id.clone(),
            kind,
            action_id,
            task_id: None,
            state: AlertState::Unread,
            title: Text::new("Synthetic alert").unwrap(),
            body: Text::new("Only the paired client can review the details.").unwrap(),
            created_at: sc.clock.now(),
        };
        let rolled_back = make(AlertKind::Finding, None);
        let outcome: PortResult<()> = sc.db.transaction(|| {
            repos.alerts.insert(&rolled_back)?;
            Err(ErrorEnvelope::new(ErrorCode::Internal, "Test rollback.").unwrap())
        });
        assert!(outcome.is_err());
        let finding = make(AlertKind::Finding, None);
        let approval = make(AlertKind::ApprovalRequest, Some(sc.ids.next().unwrap()));
        sc.db
            .transaction(|| {
                repos.alerts.insert(&finding)?;
                repos.alerts.insert(&approval)
            })
            .unwrap();
        for expected in [&finding, &approval] {
            let alert = tokio::time::timeout(Duration::from_secs(5), received.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&alert.id, &expected.id);
            assert_eq!(
                sc.repos.alerts.get(&alert.id).unwrap().unwrap().state,
                AlertState::Unread
            );
        }
        assert!(sc.repos.alerts.get(&rolled_back.id).unwrap().is_none());
        assert!(received.try_recv().is_err());
        notifications.stop().await;
    }
}
