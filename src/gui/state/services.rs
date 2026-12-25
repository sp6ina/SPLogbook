// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Service handles and domain engines aggregated for the GUI.

use std::sync::{Arc, Mutex};

use crate::cloud::upload_worker::UploadHub;
use crate::core::awards::AwardsEngine;
use crate::core::callbook::LocalCallbook;
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::events::EventBus;
use crate::core::ingest::QsoIngestor;
use crate::core::prefix::PrefixMatcher;
use crate::core::scp::ScpEngine;
use crate::plugins::worker::PluginHost;

/// Collection of service handles and domain engines used across the application.
pub struct AppServices {
    /// Jedyne połączenie piszące (`DbHandle::legacy_writer`) — GUI blokuje je bezpośrednio
    /// do czasu migracji GUI na `DbHandle` (model przejściowy O1, ratchet `.lock()`).
    pub log_db: Arc<Mutex<LogDatabase>>,
    /// Uchwyt bazy dziennika (`v1.5.0` #3): ingest, REST API i synchronizacja LAN.
    pub db: DbHandle,
    pub prefix_matcher: Arc<PrefixMatcher>,
    pub scp_engine: Arc<Mutex<ScpEngine>>,
    pub awards_engine: Arc<Mutex<AwardsEngine>>,
    pub local_callbook: Arc<LocalCallbook>,
    /// Kolejka wysyłki do serwisów (`v1.6.0` #4, `4B`).
    pub uploads: UploadHub,
    pub event_bus: EventBus,
    /// Plugin scripts run on their own worker thread (STAGE-V141 #3).
    pub plugin_engine: PluginHost,
    pub ingestor: QsoIngestor,
}

impl AppServices {
    /// Silnik dyplomów; blokada tylko na czas odczytu.
    pub fn awards(&self) -> std::sync::MutexGuard<'_, AwardsEngine> {
        self.awards_engine
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: DbHandle,
        prefix_matcher: Arc<PrefixMatcher>,
        scp_engine: Arc<Mutex<ScpEngine>>,
        awards_engine: Arc<Mutex<AwardsEngine>>,
        local_callbook: Arc<LocalCallbook>,
        uploads: UploadHub,
        event_bus: EventBus,
        plugin_engine: PluginHost,
        ingestor: QsoIngestor,
    ) -> Self {
        Self {
            log_db: Arc::clone(db.legacy_writer()),
            db,
            prefix_matcher,
            scp_engine,
            awards_engine,
            local_callbook,
            uploads,
            event_bus,
            plugin_engine,
            ingestor,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_construction() {
        let db = DbHandle::new(Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap())));
        let prefix_matcher = Arc::new(PrefixMatcher::empty());
        let scp_engine = Arc::new(Mutex::new(ScpEngine::new()));
        let awards_engine = Arc::new(Mutex::new(AwardsEngine::new()));
        let local_callbook = Arc::new(LocalCallbook::new());
        let (uploads, _events) = UploadHub::new(
            db.clone(),
            crate::cloud::upload_worker::UploadCredentials::default(),
        );
        let event_bus = EventBus::default();
        let plugin_engine = PluginHost::new();
        let ingestor = QsoIngestor::new(
            db.clone(),
            awards_engine.clone(),
            scp_engine.clone(),
            prefix_matcher.clone(),
            event_bus.clone(),
        );

        let services = AppServices::new(
            db,
            prefix_matcher,
            scp_engine,
            awards_engine,
            local_callbook,
            uploads,
            event_bus,
            plugin_engine,
            ingestor,
        );

        assert!(services.log_db.lock().is_ok());
    }
}
