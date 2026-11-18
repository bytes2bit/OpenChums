//! `connector.*` (SPEC §11.5, §11.6, §12.2, ADR-0020, ADR-0030). Every change goes through the connector
//! runtime behind a port, as the calling client: a client installs only `pinned` or `untrusted` packages,
//! runs an untrusted one only with its explicit `allowUntrusted`, and updates a running one only with its
//! decision for the exact package hash.
use crate::{Caller, MethodTable};
use openchums_core::*;
use openchums_protocol::*;
use std::sync::Arc;

/// The connector runtime as the Client API sees it. `actor` is always the calling client.
pub trait ConnectorControl: Send + Sync {
    fn list(&self) -> BoxFuture<'_, PortResult<Vec<ConnectorView>>>;
    fn install(
        &self,
        p: ConnectorInstallParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn configure(
        &self,
        p: ConnectorConfigureParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn enable(
        &self,
        p: ConnectorEnableParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn disable(
        &self,
        id: ConnectorInstallId,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn remove(
        &self,
        id: ConnectorInstallId,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn update(
        &self,
        p: ConnectorUpdateParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
    fn classify(
        &self,
        p: ConnectorClassifyParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>>;
}

/// Register `connector.*`.
pub fn connector_methods(c: Arc<dyn ConnectorControl>) -> MethodTable {
    let mut t = MethodTable::new();
    let x = c.clone();
    t.add::<ConnectorListMethod, _, _>(move |_, _| {
        let x = x.clone();
        async move {
            Ok(ConnectorList {
                connectors: x.list().await?,
            })
        }
    });
    let x = c.clone();
    t.add::<ConnectorInstallMethod, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.install(p, caller.actor()).await }
    });
    let x = c.clone();
    t.add::<ConnectorConfigure, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.configure(p, caller.actor()).await }
    });
    let x = c.clone();
    t.add::<ConnectorEnable, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.enable(p, caller.actor()).await }
    });
    let x = c.clone();
    t.add::<ConnectorDisable, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.disable(p.connector_id, caller.actor()).await }
    });
    let x = c.clone();
    t.add::<ConnectorRemove, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.remove(p.connector_id, caller.actor()).await }
    });
    let x = c.clone();
    t.add::<ConnectorUpdate, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.update(p, caller.actor()).await }
    });
    let x = c;
    t.add::<ConnectorClassify, _, _>(move |caller: Caller, p| {
        let x = x.clone();
        async move { x.classify(p, caller.actor()).await }
    });
    t
}
