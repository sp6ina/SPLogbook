// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Wyszukiwanie danych korespondenta w kolejności źródeł z konfiguracji: lokalna baza i cache
//! (`core::callbook`), callook.info, HamQTH i QRZ.COM. Orkiestracja klientów sieciowych należy
//! do warstwy `cloud` (D-29, `v1.5.0` #2).

use crate::cloud::hamqth::HamQthXmlClient;
use crate::cloud::qrz::QrzClient;
use crate::core::callbook::{CallbookData, CallbookSource, LocalCallbook, lookup_callook_info};
use std::sync::Arc;

/// Scala dane callbook: pola brakujące w bazie uzupełnia z nowego wyniku
/// (źródła o wyższym priorytecie są nadrzędne — nowe dane nie nadpisują już znalezionych).
fn merge_callbook(base: Option<CallbookData>, incoming: CallbookData) -> CallbookData {
    match base {
        None => incoming,
        Some(mut b) => {
            if b.name.is_none() {
                b.name = incoming.name;
            }
            if b.qth.is_none() {
                b.qth = incoming.qth;
            }
            if b.gridsquare.is_none() {
                b.gridsquare = incoming.gridsquare;
            }
            if b.state.is_none() {
                b.state = incoming.state;
            }
            if b.dxcc.is_none() {
                b.dxcc = incoming.dxcc;
            }
            if b.country.is_none() {
                b.country = incoming.country;
            }
            if b.qsl_manager.is_none() {
                b.qsl_manager = incoming.qsl_manager;
            }
            if b.email.is_none() {
                b.email = incoming.email;
            }
            if b.image_url.is_none() {
                b.image_url = incoming.image_url;
            }
            b
        }
    }
}

/// Czy dane callbook są wystarczająco kompletne, by przerwać dalsze zapytania.
fn is_complete(data: &CallbookData) -> bool {
    data.name.is_some() && data.qth.is_some() && data.gridsquare.is_some()
}

/// Zintegrowana asynchroniczna procedura pobierania danych korespondenta.
///
/// Źródła są odpytywane w kolejności `priority`; wyniki są scalane (źródło
/// o wyższym priorytecie wygrywa), a odpowiedzi online zapisywane do cache offline.
pub async fn fetch_callsign_data(
    callsign: String,
    local_callbook: Arc<LocalCallbook>,
    hamqth_user: String,
    hamqth_pass: String,
    qrz_user: String,
    qrz_pass: String,
    priority: &[CallbookSource],
) -> Option<CallbookData> {
    let clean = callsign.trim().to_uppercase();
    if clean.is_empty() {
        return None;
    }

    // Stacja z USA (W, K, N, AA..AL) — najszybsze darmowe źródło to callook.info
    let is_usa = clean.starts_with('W')
        || clean.starts_with('K')
        || clean.starts_with('N')
        || (clean.starts_with('A')
            && clean.len() >= 2
            && clean
                .chars()
                .nth(1)
                .is_some_and(|c| ('A'..='L').contains(&c)));

    let mut result: Option<CallbookData> = None;

    for src in priority {
        let found: Option<CallbookData> = match src {
            CallbookSource::Local => {
                let cb = local_callbook.clone();
                let c = clean.clone();
                tokio::task::spawn_blocking(move || cb.lookup(&c))
                    .await
                    .ok()
                    .flatten()
            }
            CallbookSource::Cache => {
                let cb = local_callbook.clone();
                let c = clean.clone();
                tokio::task::spawn_blocking(move || cb.cache_lookup(&c))
                    .await
                    .ok()
                    .flatten()
            }
            CallbookSource::Callook => {
                if is_usa {
                    lookup_callook_info(&clean).await.ok()
                } else {
                    None
                }
            }
            CallbookSource::HamQth => {
                if !hamqth_user.is_empty() && !hamqth_pass.is_empty() {
                    let mut client = HamQthXmlClient::new(hamqth_user.clone(), hamqth_pass.clone());
                    client.lookup_callsign(&clean).await.ok()
                } else {
                    None
                }
            }
            CallbookSource::Qrz => {
                if !qrz_user.is_empty() && !qrz_pass.is_empty() {
                    let mut client = QrzClient::new(qrz_user.clone(), qrz_pass.clone());
                    client.lookup(&clean).await.ok()
                } else {
                    None
                }
            }
        };

        if let Some(data) = found {
            let from_online = matches!(
                src,
                CallbookSource::Callook | CallbookSource::HamQth | CallbookSource::Qrz
            );
            if from_online {
                let cb = local_callbook.clone();
                let data_for_cache = data.clone();
                let _ = tokio::task::spawn_blocking(move || cb.cache_store(&data_for_cache)).await;
            }
            let merged = merge_callbook(result.take(), data);
            let complete = is_complete(&merged);
            result = Some(merged);
            if complete {
                break;
            }
        }
    }

    if let Some(data) = result {
        return Some(data);
    }

    None
}
