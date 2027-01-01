// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::rig_id::RigId;
use super::station::AppConfig;

pub(crate) type SecretValue = String;

pub(crate) trait CredentialStore {
    fn put(&self, path: &Path, id: &str, value: &str) -> io::Result<()>;
    fn get(&self, path: &Path, id: &str) -> io::Result<SecretValue>;
    fn remove(&self, path: &Path, id: &str) -> io::Result<()>;
}

pub(crate) struct SystemCredentialStore;

impl SystemCredentialStore {
    fn entry(path: &Path, id: &str) -> io::Result<keyring::Entry> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let absolute = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Nieprawidłowa ścieżka konfiguracji",
            )
        })?;
        let account = format!("{}\\{}:{}", absolute.display(), name.to_string_lossy(), id);
        keyring::Entry::new("SPLogbook", &account).map_err(|e| store_error(&e))
    }

    fn portable_entry(id: &str) -> io::Result<keyring::Entry> {
        let account = format!("secret:{id}");
        keyring::Entry::new("SPLogbook", &account).map_err(|e| store_error(&e))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct FakeStore {
        items: Mutex<HashMap<String, String>>,
        fail_put: bool,
    }

    impl CredentialStore for FakeStore {
        fn put(&self, _path: &Path, id: &str, value: &str) -> io::Result<()> {
            if self.fail_put {
                return Err(io::Error::other("Magazyn niedostępny"));
            }
            self.items
                .lock()
                .unwrap()
                .insert(id.to_string(), value.to_string());
            Ok(())
        }
        fn get(&self, _path: &Path, id: &str) -> io::Result<SecretValue> {
            self.items
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Brak poświadczeń"))
        }
        fn remove(&self, _path: &Path, id: &str) -> io::Result<()> {
            self.items.lock().unwrap().remove(id);
            Ok(())
        }
    }

    #[test]
    fn migrates_plaintext_and_reloads_without_leaking_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let mut legacy = AppConfig::default();
        legacy.lotw_password = "private-lotw-value".into();
        legacy.clublog_api_key = "private-clublog-value".into();
        legacy.lan_sync_secret = "private-lan-value".into();
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        // Simulate an older config format containing plaintext credentials.
        let mut data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        data["lotw_password"] = "private-lotw-value".into();
        data["clublog_api_key"] = "private-clublog-value".into();
        data["lan_sync_secret"] = "private-lan-value".into();
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();

        let store = FakeStore::default();
        let loaded = AppConfig::load_with_store(&path, &store).unwrap();
        assert_eq!(loaded.lotw_password, "private-lotw-value");
        assert_eq!(loaded.clublog_api_key, "private-clublog-value");
        assert_eq!(loaded.lan_sync_secret, "private-lan-value");
        let disk = std::fs::read_to_string(&path).unwrap();
        for secret in [
            "private-lotw-value",
            "private-clublog-value",
            "private-lan-value",
        ] {
            assert!(!disk.contains(secret));
        }
        assert_eq!(
            AppConfig::load_with_store(&path, &store)
                .unwrap()
                .lotw_password,
            "private-lotw-value"
        );
        store.items.lock().unwrap().clear();
        assert!(AppConfig::load_with_store(&path, &store).is_err());
    }

    /// `10B.1d`: klucz REST API z samych białych znaków jest po wczytaniu pusty — z jawnego
    /// pliku i z magazynu poświadczeń; prawdziwy klucz traci tylko spacje na brzegach.
    #[test]
    fn d_01_blank_rest_api_key_is_empty_after_loading() {
        for (written, expected) in [(" \t ", ""), (" rest-key ", "rest-key")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("station_config.json");
            let store = FakeStore::default();
            let mut data = serde_json::to_value(AppConfig::default()).unwrap();
            data["rest_api_key"] = written.into();
            std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
            assert_eq!(
                AppConfig::load_without_secrets(&path).unwrap().rest_api_key,
                expected
            );
            let plain = AppConfig::load_with_store(&path, &store).unwrap();
            assert_eq!(plain.rest_api_key, expected);

            let mut stored = AppConfig::default();
            stored.rest_api_key = written.into();
            stored.save_with_store(&path, &store).unwrap();
            let loaded = AppConfig::load_with_store(&path, &store).unwrap();
            assert_eq!(loaded.rest_api_key, expected);
        }
    }

    #[test]
    fn keyring_failure_and_a_broken_file_are_different_load_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.qrz_api_key = "stored-private".into();
        config.save_with_store(&path, &store).unwrap();
        store.items.lock().unwrap().clear();

        let keyring = AppConfig::load_with_store(&path, &store).unwrap_err();
        assert!(keyring.is_credentials(), "{keyring}");

        std::fs::write(&path, b"{ \"station\": ").unwrap();
        let syntax = AppConfig::load_with_store(&path, &store).unwrap_err();
        assert!(!syntax.is_credentials(), "{syntax}");
        assert!(matches!(syntax, ConfigLoadError::Invalid(_)), "{syntax:?}");

        let failing_put = FakeStore {
            fail_put: true,
            ..FakeStore::default()
        };
        std::fs::write(&path, r#"{"lotw_password":"legacy-private"}"#).unwrap();
        let migration = AppConfig::load_with_store(&path, &failing_put).unwrap_err();
        assert!(migration.is_credentials(), "{migration}");
    }

    /// `RD-3-MED-02`: nieczytelne wskazanie pęku kluczy nie zaczyna po cichu pracy bez haseł ani
    /// niczego nie kasuje. Po poprawieniu pliku hasła są z powrotem.
    #[test]
    fn v160_7c_an_unreadable_link_to_the_passwords_is_left_to_the_operator() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.qrz_api_key = "stored-private".into();
        config.save_with_store(&path, &store).unwrap();
        let good = std::fs::read_to_string(&path).unwrap();
        let mut data: serde_json::Value = serde_json::from_str(&good).unwrap();
        data["secret_store_id"] = 5.into();
        let bad = data.to_string();
        std::fs::write(&path, &bad).unwrap();
        let refused = AppConfig::load_with_store(&path, &store).unwrap_err();
        assert!(refused.is_credentials(), "{refused}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        assert_eq!(store.items.lock().unwrap().len(), 1);
        std::fs::write(&path, &good).unwrap();
        let loaded = AppConfig::load_with_store(&path, &store).unwrap();
        assert_eq!(loaded.qrz_api_key, "stored-private");
    }

    #[test]
    fn failed_migration_does_not_overwrite_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let json = r#"{"lotw_password":"legacy-private"}"#;
        std::fs::write(&path, json).unwrap();
        let store = FakeStore {
            fail_put: true,
            ..FakeStore::default()
        };
        assert!(AppConfig::load_with_store(&path, &store).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
    }

    #[test]
    fn save_replaces_and_clears_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.qrz_api_key = "first-private".into();
        config.save_with_store(&path, &store).unwrap();
        let old_id = config.secret_store_id.clone();
        config.station.callsign = "SP6INA".into();
        config.save_with_store(&path, &store).unwrap();
        assert_eq!(config.secret_store_id, old_id);
        assert_eq!(store.items.lock().unwrap().len(), 1);
        config.qrz_api_key = "second-private".into();
        config.save_with_store(&path, &store).unwrap();
        assert!(store.get(&path, &old_id).is_err());
        assert_eq!(
            AppConfig::load_with_store(&path, &store)
                .unwrap()
                .qrz_api_key,
            "second-private"
        );
        config.qrz_api_key.clear();
        config.save_with_store(&path, &store).unwrap();
        assert_eq!(config.secret_store_id, "");
        assert!(store.items.lock().unwrap().is_empty());
    }

    #[test]
    fn every_secret_is_absent_from_config_and_restored_from_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.lan_sync_secret = "secret-01".into();
        config.lotw_password = "secret-02".into();
        config.qrz_password = "secret-03".into();
        config.qrz_api_key = "secret-04".into();
        config.eqsl_password = "secret-05".into();
        config.clublog_password = "secret-06".into();
        config.clublog_api_key = "secret-07".into();
        config.cloudlog_api_key = "secret-08".into();
        config.rest_api_key = "secret-09".into();
        config.hrdlog_upload_code = "secret-10".into();
        config.hamqth_password = "secret-11".into();
        config.clublog_token = "secret-12".into();
        config.save_with_store(&path, &store).unwrap();
        let disk = std::fs::read_to_string(&path).unwrap();
        for index in 1..=12 {
            assert!(!disk.contains(&format!("secret-{index:02}")));
        }
        let loaded = AppConfig::load_with_store(&path, &store).unwrap();
        assert_eq!(
            serde_json::to_value(Secrets::from_config(&config)).unwrap(),
            serde_json::to_value(Secrets::from_config(&loaded)).unwrap()
        );
    }

    /// Wpis z pęku kluczy zapisany starszą wersją nie zna nowych pól, a ma się wczytać cały.
    #[test]
    fn v160_4b_a_store_entry_from_an_older_version_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.lotw_password = "secret-02".into();
        config.clublog_token = "secret-12".into();
        config.save_with_store(&path, &store).unwrap();
        for item in store.items.lock().unwrap().values_mut() {
            let mut json: serde_json::Value = serde_json::from_str(item).unwrap();
            json.as_object_mut()
                .unwrap()
                .remove("clublog_token")
                .unwrap();
            *item = json.to_string();
        }
        let loaded = AppConfig::load_with_store(&path, &store).unwrap();
        assert_eq!(loaded.lotw_password, "secret-02");
        assert_eq!(loaded.clublog_token, "");
    }

    #[test]
    fn protected_config_never_silently_uses_plaintext_or_missing_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        let mut config = AppConfig::default();
        config.qrz_api_key = "stored-private".into();
        config.save_with_store(&path, &store).unwrap();

        let original = std::fs::read(&path).unwrap();
        store.items.lock().unwrap().clear();
        assert!(AppConfig::load_with_store(&path, &store).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);

        let mut data: serde_json::Value = serde_json::from_slice(&original).unwrap();
        data["qrz_api_key"] = "legacy-private".into();
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(AppConfig::load_with_store(&path, &store).is_err());
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("legacy-private")
        );
    }
}

fn store_error(error: &keyring::Error) -> io::Error {
    io::Error::other(format!("Systemowy magazyn poświadczeń: {error}"))
}

impl CredentialStore for SystemCredentialStore {
    fn put(&self, path: &Path, id: &str, value: &str) -> io::Result<()> {
        Self::entry(path, id)?
            .set_password(value)
            .map_err(|e| store_error(&e))?;
        if let Ok(portable) = Self::portable_entry(id) {
            let _ = portable.set_password(value);
        }
        Ok(())
    }

    fn get(&self, path: &Path, id: &str) -> io::Result<SecretValue> {
        match Self::entry(path, id)?.get_password() {
            Ok(secret) => Ok(secret),
            Err(primary_err) => {
                if let Ok(portable) = Self::portable_entry(id)
                    && let Ok(secret) = portable.get_password()
                {
                    return Ok(secret);
                }
                Err(store_error(&primary_err))
            }
        }
    }

    fn remove(&self, path: &Path, id: &str) -> io::Result<()> {
        if let Ok(portable) = Self::portable_entry(id) {
            let _ = portable.delete_credential();
        }
        Self::entry(path, id)?
            .delete_credential()
            .map_err(|e| store_error(&e))
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Secrets {
    lan_sync_secret: String,
    lotw_password: String,
    qrz_password: String,
    qrz_api_key: String,
    eqsl_password: String,
    clublog_password: String,
    clublog_api_key: String,
    /// Od `v1.6.0` #4; wpis w pęku kluczy zapisany wcześniej go nie ma.
    #[serde(default)]
    clublog_token: String,
    cloudlog_api_key: String,
    rest_api_key: String,
    hrdlog_upload_code: String,
    hamqth_password: String,
    /// Od `v1.6.0` `5B`: hasła sieciowe radiów Kenwood według zestawu ustawień CAT
    /// (pusta nazwa: bieżące ustawienia) i radia.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    kns_passwords: BTreeMap<String, BTreeMap<RigId, String>>,
}

fn kns_passwords(config: &AppConfig) -> BTreeMap<String, BTreeMap<RigId, String>> {
    let sets = config.station_sets.cat.iter();
    let sets = sets.map(|set| (set.name.as_str(), &set.settings.kenwood_lan_logins));
    std::iter::once(("", &config.kenwood_lan_logins))
        .chain(sets)
        .filter_map(|(name, logins)| {
            let known = logins
                .iter()
                .filter(|(_, login)| !login.password.is_empty());
            let known: BTreeMap<_, _> = known
                .map(|(id, login)| (id.clone(), login.password.clone()))
                .collect();
            (!known.is_empty()).then(|| (name.to_string(), known))
        })
        .collect()
}

fn put_kns_passwords(saved: &BTreeMap<String, BTreeMap<RigId, String>>, config: &mut AppConfig) {
    let sets = config.station_sets.cat.iter_mut();
    let sets = sets.map(|set| (set.name.as_str(), &mut set.settings.kenwood_lan_logins));
    for (name, logins) in std::iter::once(("", &mut config.kenwood_lan_logins)).chain(sets) {
        for (id, login) in logins {
            if let Some(password) = saved.get(name).and_then(|known| known.get(id)) {
                login.password.clone_from(password);
            }
        }
    }
}

impl Secrets {
    fn from_config(c: &AppConfig) -> Self {
        Self {
            lan_sync_secret: c.lan_sync_secret.clone(),
            lotw_password: c.lotw_password.clone(),
            qrz_password: c.qrz_password.clone(),
            qrz_api_key: c.qrz_api_key.clone(),
            eqsl_password: c.eqsl_password.clone(),
            clublog_password: c.clublog_password.clone(),
            clublog_api_key: c.clublog_api_key.clone(),
            clublog_token: c.clublog_token.clone(),
            cloudlog_api_key: c.cloudlog_api_key.clone(),
            rest_api_key: c.rest_api_key.clone(),
            hrdlog_upload_code: c.hrdlog_upload_code.clone(),
            hamqth_password: c.hamqth_password.clone(),
            kns_passwords: kns_passwords(c),
        }
    }

    fn is_empty(&self) -> bool {
        [
            &self.lan_sync_secret,
            &self.lotw_password,
            &self.qrz_password,
            &self.qrz_api_key,
            &self.eqsl_password,
            &self.clublog_password,
            &self.clublog_api_key,
            &self.clublog_token,
            &self.cloudlog_api_key,
            &self.rest_api_key,
            &self.hrdlog_upload_code,
            &self.hamqth_password,
        ]
        .iter()
        .all(|value| value.is_empty())
            && self.kns_passwords.is_empty()
    }

    fn apply(self, c: &mut AppConfig) {
        c.lan_sync_secret = self.lan_sync_secret;
        c.lotw_password = self.lotw_password;
        c.qrz_password = self.qrz_password;
        c.qrz_api_key = self.qrz_api_key;
        c.eqsl_password = self.eqsl_password;
        c.clublog_password = self.clublog_password;
        c.clublog_api_key = self.clublog_api_key;
        c.clublog_token = self.clublog_token;
        c.cloudlog_api_key = self.cloudlog_api_key;
        c.rest_api_key = self.rest_api_key;
        c.hrdlog_upload_code = self.hrdlog_upload_code;
        c.hamqth_password = self.hamqth_password;
        put_kns_passwords(&self.kns_passwords, c);
    }
}

/// Błąd wczytania `station_config.json` (H-07): nieczytelny plik, niepoprawna treść i
/// niedostępny magazyn poświadczeń to różne sytuacje i różne komunikaty przy starcie.
#[derive(Debug)]
pub enum ConfigLoadError {
    /// Pliku nie da się odczytać z dysku (uprawnienia, blokada).
    Read(io::Error),
    /// Plik nie jest poprawną konfiguracją: składnia JSON, wersja schematu, walidacja.
    Invalid(String),
    /// Plik jest poprawny, ale magazyn poświadczeń systemu zawiódł.
    Credentials(io::Error),
}

impl ConfigLoadError {
    /// Czy przyczyną jest magazyn poświadczeń, a nie treść pliku.
    #[must_use]
    pub fn is_credentials(&self) -> bool {
        matches!(self, Self::Credentials(_))
    }
}

impl std::fmt::Display for ConfigLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(e) | Self::Credentials(e) => write!(f, "{e}"),
            Self::Invalid(detail) => write!(f, "{detail}"),
        }
    }
}

impl std::error::Error for ConfigLoadError {}

impl AppConfig {
    pub(crate) fn load_with_store(
        path: &Path,
        store: &impl CredentialStore,
    ) -> Result<Self, ConfigLoadError> {
        let data = match std::fs::read_to_string(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(ConfigLoadError::Read(e)),
        };
        let mut config = super::config_repair::load(&data, path)
            .map_err(|e| ConfigLoadError::Invalid(e.to_string()))?;
        if config.schema_version > super::station::CURRENT_CONFIG_SCHEMA_VERSION {
            return Err(ConfigLoadError::Invalid(format!(
                "Nieobsługiwana wersja schematu konfiguracji: {}",
                config.schema_version
            )));
        }
        let _ = crate::core::cat_config::migrate_legacy_cat_config(&mut config);
        config.discard_invalid_bandplan();
        config.normalize_workspace_pages();
        config.bandmap.normalize();
        config.normalize_rest_api_key();
        config
            .validate()
            .map_err(|e| ConfigLoadError::Invalid(e.to_string()))?;
        // Ustawienia są dobre, ale nie wiadomo, gdzie są hasła: operator decyduje, czy zacząć bez
        // nich, a program sam niczego nie zapisuje (`RD-3-MED-02`).
        let lost = config.repair.iter().flat_map(|repair| &repair.lost);
        if lost
            .clone()
            .any(|path| path == super::config_repair::SECRETS_LINK)
        {
            return Err(ConfigLoadError::Credentials(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unreadable {}", super::config_repair::SECRETS_LINK),
            )));
        }
        if !config.secret_store_id.is_empty() {
            // Niespójny zapis poświadczeń: reszta pliku jest poprawna, więc to problem
            // poświadczeń (start bez haseł), a nie uszkodzona konfiguracja.
            if !Secrets::from_config(&config).is_empty() {
                return Err(ConfigLoadError::Credentials(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Konfiguracja zawiera jednocześnie jawne poświadczenia i identyfikator magazynu",
                )));
            }
            let saved = store
                .get(path, &config.secret_store_id)
                .map_err(ConfigLoadError::Credentials)?;
            let secrets: Secrets = serde_json::from_str(&saved)
                .map_err(|e| ConfigLoadError::Credentials(io::Error::other(e)))?;
            secrets.apply(&mut config);
            config.normalize_rest_api_key();
        } else if !Secrets::from_config(&config).is_empty() {
            // Przeniesienie jawnych haseł do magazynu: błąd to problem magazynu poświadczeń.
            config
                .save_with_store(path, store)
                .map_err(ConfigLoadError::Credentials)?;
        }
        Ok(config)
    }

    pub(crate) fn save_with_store(
        &mut self,
        path: &Path,
        store: &impl CredentialStore,
    ) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let secrets = Secrets::from_config(self);
        let old_id = self.secret_store_id.clone();
        let unchanged = if old_id.is_empty() {
            false
        } else if let Ok(saved) = store.get(path, &old_id) {
            serde_json::from_str::<Secrets>(&saved).is_ok_and(|previous| previous == secrets)
        } else {
            false
        };
        let new_id = if unchanged {
            old_id.clone()
        } else if secrets.is_empty() {
            String::new()
        } else {
            uuid::Uuid::new_v4().to_string()
        };
        if !new_id.is_empty() && !unchanged {
            store.put(
                path,
                &new_id,
                &serde_json::to_string(&secrets).map_err(io::Error::other)?,
            )?;
        }

        self.secret_store_id.clone_from(&new_id);
        let result = (|| -> io::Result<()> {
            self.validate()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            let data = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("station_config.json");
            let tmp_file_name = format!("{}.tmp.{}", file_name, uuid::Uuid::new_v4());
            let tmp_path = path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(tmp_file_name);

            let write_res = (|| -> io::Result<()> {
                use std::io::Write;
                let mut file = std::fs::File::create(&tmp_path)?;
                file.write_all(data.as_bytes())?;
                file.flush()?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&tmp_path, path)?;
                #[cfg(unix)]
                {
                    if let Some(parent) = path.parent()
                        && let Ok(dir) = std::fs::File::open(parent)
                    {
                        let _ = dir.sync_all();
                    }
                }
                Ok(())
            })();

            if write_res.is_err() {
                let _ = std::fs::remove_file(&tmp_path);
            }
            write_res
        })();
        if let Err(e) = result {
            self.secret_store_id = old_id;
            if !new_id.is_empty()
                && !unchanged
                && let Err(cleanup) = store.remove(path, &new_id)
            {
                log::error!("Nie udało się usunąć nieużywanych poświadczeń: {cleanup}");
            }
            return Err(e);
        }
        if !old_id.is_empty()
            && old_id != new_id
            && let Err(e) = store.remove(path, &old_id)
        {
            log::warn!(
                "Konfiguracja zapisana; nie udało się usunąć starego wpisu poświadczeń: {e}"
            );
        }
        Ok(())
    }
}
