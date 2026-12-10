//! Kontrakt dowodu poprawności działania (Health Proof) dla aktualizatora SPLogbook (M3-A).
//!
//! Zgodnie z `ADR-07`, `ADR-08` oraz wymaganiami weryfikacji zdrowia po aktualizacji:
//! - Dowód zdrowia (`HealthProof`) jest powiązany z:
//!   * attempt ID (`UpdateAttemptId`);
//!   * docelową wersją (`target_version`);
//!   * skrótem commita (`target_commit`);
//!   * platformą docelową (`platform`);
//!   * typem instalacji (`installation_type`);
//!   * znacznikiem czasu utworzenia (`created_at`);
//!   * wersją formatu dowodu (`proof_version`).
//! - Pliki dowodu bez poprawnego, zgodnego `attempt_id` są bezwzględnie odrzucane.
//! - Przestarzałe dowody (stale proofs przekraczające okno czasowe) są odrzucane.
//! - Dowód nie zawiera żadnych sekretów, kluczy prywatnych ani poświadczeń.
//! - Dowód nie pozwala na pominięcie kroków automatu stanów (wymaga stanu `AwaitingHealth` przed przejściem do `Committed`).

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::cloud::updater::UpdaterError;
use crate::cloud::updater::attempt_id::UpdateAttemptId;
use crate::cloud::updater::installation::InstallationType;
use crate::cloud::updater::state::{UpdateStateId, UpdateStateMachine};

/// Aktualna wersja schematu dowodu zdrowia.
pub const CURRENT_HEALTH_PROOF_VERSION: u32 = 1;

/// Domyślny czas ważności dowodu zdrowia w sekundach (15 sekund okna diagnostycznego).
pub const DEFAULT_HEALTH_PROOF_MAX_AGE_SECS: u64 = 15;

/// Kanoniczna nazwa pliku dowodu zdrowia kandydata w katalogu roboczym aktualizacji.
pub const HEALTH_PROOF_FILENAME: &str = ".health_ok";

/// Struktura kryptograficznie zweryfikowanego dowodu pomyślnego uruchomienia kandydata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthProof {
    /// Wersja schematu dowodu zdrowia.
    pub proof_version: u32,
    /// Unikalny identyfikator próby aktualizacji (CSPRNG UUID v4).
    pub attempt_id: UpdateAttemptId,
    /// Wersja aplikacji kandydata zgłaszającego dowód.
    pub target_version: String,
    /// Skrót commita Git kandydata zgłaszającego dowód.
    pub target_commit: String,
    /// Identyfikator platformy systemowej (np. "windows-x86_64", "linux-x86_64").
    pub platform: String,
    /// Rodzaj instalacji kandydata.
    pub installation_type: InstallationType,
    /// Znacznik czasu UTC wygenerowania dowodu zdrowia.
    pub created_at: Timestamp,
    /// Najwyższa wersja schematu bazy dziennika obsługiwana przez kandydata
    /// (`LATEST_SCHEMA_VERSION` jego kompilacji; D-10, `v1.5.0` #1).
    ///
    /// Pole opcjonalne przy **niezmienionej** wersji formatu dowodu `1`: weryfikatory z
    /// `v1.4.1` (helper `splogbook-updater.exe` z katalogu instalacji, weryfikacja Linux
    /// portable w procesie starej wersji, awaryjny PowerShell) czytają dowód bez
    /// `deny_unknown_fields` i porównują `proof_version == 1`, więc ignorują to pole —
    /// aktualizacja `1.4.1 → 1.5.0` pozostaje możliwa. Brak pola (`None`) oznacza kandydata
    /// sprzed `1.5.0`, który nie deklaruje schematu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_schema_version: Option<i64>,
}

impl HealthProof {
    /// Tworzy nowy dowód zdrowia powiązany z bieżącą próbą aktualizacji.
    pub fn new(
        attempt_id: UpdateAttemptId,
        target_version: impl Into<String>,
        target_commit: impl Into<String>,
        platform: impl Into<String>,
        installation_type: InstallationType,
    ) -> Self {
        Self {
            proof_version: CURRENT_HEALTH_PROOF_VERSION,
            attempt_id,
            target_version: target_version.into(),
            target_commit: target_commit.into(),
            platform: platform.into(),
            installation_type,
            created_at: Timestamp::now(),
            supported_schema_version: Some(crate::core::database::LATEST_SCHEMA_VERSION),
        }
    }

    /// Tworzy nowy dowód zdrowia powiązany z tożsamością kompilacji `BuildIdentity`.
    pub fn from_build_identity(
        attempt_id: UpdateAttemptId,
        identity: &crate::core::build_info::BuildIdentity,
        installation_type: InstallationType,
    ) -> Self {
        Self::new(
            attempt_id,
            identity.package_version,
            identity.git_commit_hash,
            identity.target_platform(),
            installation_type,
        )
    }

    /// Dowód zdrowia dla `--check-health-startup` (B-03).
    ///
    /// Wersja i commit pochodzą wyłącznie z tożsamości skompilowanej w uruchomionej binarce.
    /// Wartości `--expected-version` i `--expected-commit` służą tylko do porównania: przy
    /// rozbieżności dowód nie powstaje, więc binarka, której updater nie podmienił, nie może
    /// potwierdzić nieudanej aktualizacji.
    pub fn for_startup_check(
        attempt_id: UpdateAttemptId,
        identity: &crate::core::build_info::BuildIdentity,
        expected_version: Option<&str>,
        expected_commit: Option<&str>,
        installation_type: InstallationType,
    ) -> Result<Self, UpdaterError> {
        if let Some(expected) = expected_version
            && expected != identity.package_version
        {
            return Err(UpdaterError::SafetyGate(format!(
                "Uruchomiona binarka ma wersję '{}', oczekiwano '{expected}'",
                identity.package_version
            )));
        }
        if let Some(expected) = expected_commit
            && expected != identity.git_commit_hash
        {
            return Err(UpdaterError::SafetyGate(format!(
                "Uruchomiona binarka pochodzi z commita '{}', oczekiwano '{expected}'",
                identity.git_commit_hash
            )));
        }
        Ok(Self::from_build_identity(
            attempt_id,
            identity,
            installation_type,
        ))
    }

    /// Dokonuje pełnej walidacji dowodu zdrowia względem parametrów aktywnej transakcji.
    ///
    /// Weryfikuje:
    /// 1. Wersję formatu dowodu;
    /// 2. Zgodność unikalnego `attempt_id`;
    /// 3. Zgodność wersji docelowej (`target_version`);
    /// 4. Zgodność commita Git (`target_commit`);
    /// 5. Wiek dowodu (ochrona przed atakiem powtórzeniowym / stale proof).
    pub fn validate(
        &self,
        current_attempt: &UpdateAttemptId,
        expected_version: &str,
        expected_commit: &str,
        max_age_seconds: u64,
    ) -> Result<(), UpdaterError> {
        // 1. Weryfikacja wersji rekordu dowodu
        if self.proof_version != CURRENT_HEALTH_PROOF_VERSION {
            return Err(UpdaterError::SafetyGate(format!(
                "Nieobsługiwana wersja rekordu dowodu zdrowia: {} (oczekiwano {})",
                self.proof_version, CURRENT_HEALTH_PROOF_VERSION
            )));
        }

        // 2. Bezwzględna ochrona przed obcą próbą aktualizacji
        if self.attempt_id != *current_attempt {
            return Err(UpdaterError::SafetyGate(format!(
                "Dowód zdrowia należy do innej próby aktualizacji: {} (bieżąca próba: {})",
                self.attempt_id, current_attempt
            )));
        }

        // 3. Weryfikacja zgodności wersji kandydata
        if self.target_version != expected_version {
            return Err(UpdaterError::SafetyGate(format!(
                "Niezgodność wersji w dowodzie zdrowia: zgłoszono '{}', oczekiwano '{}'",
                self.target_version, expected_version
            )));
        }

        // 4. Weryfikacja zgodności commita Git kandydata
        if self.target_commit != expected_commit {
            return Err(UpdaterError::SafetyGate(format!(
                "Niezgodność commita w dowodzie zdrowia: zgłoszono '{}', oczekiwano '{}'",
                self.target_commit, expected_commit
            )));
        }

        // 5. Weryfikacja świeżości dowodu (ochrona przed stale / replay proof)
        let now = Timestamp::now();
        let max_age = SignedDuration::from_secs(max_age_seconds as i64);
        let age = now.duration_since(self.created_at);

        if age > max_age {
            return Err(UpdaterError::SafetyGate(format!(
                "Dowód zdrowia wygasł (wiek: {}s, maksymalny dozwolony: {}s)",
                age.as_secs(),
                max_age_seconds
            )));
        }

        // Zabezpieczenie przed cofniętym zegarem systemowym (> 5 sekund w przyszłość)
        if age < SignedDuration::from_secs(-5) {
            return Err(UpdaterError::SafetyGate(format!(
                "Dowód zdrowia posiada nieprawidłowy znacznik czasu z przyszłości: {}",
                self.created_at
            )));
        }

        // 6. Schemat bazy (D-10): kandydat musi obsługiwać schemat, do którego bieżąca wersja
        //    (weryfikator) zmigrowała już bazę; inaczej po zatwierdzeniu odrzuciłby dziennik.
        self.validate_schema_support(crate::core::database::LATEST_SCHEMA_VERSION)?;

        Ok(())
    }

    /// Sprawdza, że kandydat obsługuje schemat bazy `db_schema` (D-10).
    ///
    /// Kandydat bez deklaracji schematu (sprzed `1.5.0`) albo z niższym schematem jest
    /// odrzucany: jego uruchomienie po zatwierdzeniu skończyłoby się odrzuceniem nowszej bazy,
    /// więc aktualizacja wraca do poprzednich plików, zanim cokolwiek dotknie dziennika.
    pub fn validate_schema_support(&self, db_schema: i64) -> Result<(), UpdaterError> {
        match self.supported_schema_version {
            Some(supported) if supported >= db_schema => Ok(()),
            Some(supported) => Err(UpdaterError::SafetyGate(format!(
                "Kandydat obsługuje schemat bazy do {supported}, a baza ma schemat {db_schema}"
            ))),
            None => Err(UpdaterError::SafetyGate(format!(
                "Kandydat nie deklaruje obsługiwanego schematu bazy (wymagany co najmniej {db_schema})"
            ))),
        }
    }

    /// Bezpieczny, atomowy zapis dowodu zdrowia do pliku w podanym katalogu bazowym.
    pub fn save_to_dir(&self, dir: &Path) -> Result<PathBuf, UpdaterError> {
        let serialized = serde_json::to_string_pretty(self).map_err(|e| {
            UpdaterError::Persistence(format!("Błąd serializacji dowodu zdrowia: {e}"))
        })?;

        let target_path = dir.join(HEALTH_PROOF_FILENAME);
        let temp_path = dir.join(format!(
            ".health_ok.{}.tmp",
            self.attempt_id.as_file_component()
        ));

        let mut file = File::create(&temp_path).map_err(|e| {
            UpdaterError::Io(format!(
                "Nie udało się utworzyć pliku tymczasowego dowodu zdrowia '{}': {e}",
                temp_path.display()
            ))
        })?;

        file.write_all(serialized.as_bytes()).map_err(|e| {
            UpdaterError::Io(format!("Nie udało się zapisać danych dowodu zdrowia: {e}"))
        })?;

        file.flush()
            .map_err(|e| UpdaterError::Io(format!("Błąd flush dowodu zdrowia: {e}")))?;

        #[cfg(not(target_os = "windows"))]
        file.sync_all()
            .map_err(|e| UpdaterError::Io(format!("Błąd sync_all dowodu zdrowia: {e}")))?;

        drop(file);

        std::fs::rename(&temp_path, &target_path).map_err(|e| {
            let _ = std::fs::remove_file(&temp_path);
            UpdaterError::Io(format!(
                "Błąd atomowej zamiany pliku dowodu zdrowia na '{}': {e}",
                target_path.display()
            ))
        })?;

        Ok(target_path)
    }

    /// Odczytuje i parsuje dowód zdrowia z pliku w podanym katalogu.
    pub fn load_from_dir(dir: &Path) -> Result<Self, UpdaterError> {
        let path = dir.join(HEALTH_PROOF_FILENAME);
        if !path.exists() {
            return Err(UpdaterError::Io(format!(
                "Plik dowodu zdrowia '{}' nie istnieje",
                path.display()
            )));
        }

        let content = std::fs::read_to_string(&path).map_err(|e| {
            UpdaterError::Io(format!("Nie udało się odczytać pliku dowodu zdrowia: {e}"))
        })?;

        let proof: Self = serde_json::from_str(&content).map_err(|e| {
            UpdaterError::SafetyGate(format!("Uszkodzony format pliku dowodu zdrowia: {e}"))
        })?;

        Ok(proof)
    }

    /// Weryfikuje dowód zdrowia i dokonuje bezpiecznego przejścia automatu stanów do `Committed`.
    ///
    /// Jeśli automat nie znajduje się w stanie `AwaitingHealth`, próba przejścia jest odrzucana,
    /// uniemożliwiając pominięcie wcześniejszych etapów zabezpieczeń.
    pub fn verify_and_advance_to_committed(
        &self,
        sm: &mut UpdateStateMachine,
        current_attempt: &UpdateAttemptId,
        expected_version: &str,
        expected_commit: &str,
        max_age_seconds: u64,
    ) -> Result<(), UpdaterError> {
        if sm.current_state() != UpdateStateId::AwaitingHealth {
            return Err(UpdaterError::InvalidTransition(format!(
                "Nie można zastosować dowodu zdrowia w stanie '{}'. Wymagany stan to '{}'.",
                sm.current_state(),
                UpdateStateId::AwaitingHealth
            )));
        }

        self.validate(
            current_attempt,
            expected_version,
            expected_commit,
            max_age_seconds,
        )?;
        sm.transition_to(UpdateStateId::Committed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn health_proof_matches_current_attempt() {
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        assert!(
            proof
                .validate(&attempt, "1.2.1", "abcdef123456", 15)
                .is_ok()
        );
    }

    #[test]
    fn health_proof_rejects_foreign_attempt() {
        let attempt1 = UpdateAttemptId::generate();
        let attempt2 = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt1,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        let err = proof
            .validate(&attempt2, "1.2.1", "abcdef123456", 15)
            .expect_err("musi odrzucić obcy attempt_id");
        assert!(matches!(err, UpdaterError::SafetyGate(_)));
    }

    #[test]
    fn health_proof_rejects_wrong_version() {
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.0", // Starsza lub błędna wersja
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        let err = proof
            .validate(&attempt, "1.2.1", "abcdef123456", 15)
            .expect_err("musi odrzucić błędną wersję");
        assert!(matches!(err, UpdaterError::SafetyGate(_)));
    }

    #[test]
    fn health_proof_rejects_wrong_commit() {
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.1",
            "deadbeef9999", // Nieoczekiwany commit
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        let err = proof
            .validate(&attempt, "1.2.1", "abcdef123456", 15)
            .expect_err("musi odrzucić błędny commit");
        assert!(matches!(err, UpdaterError::SafetyGate(_)));
    }

    #[test]
    fn stale_health_proof_is_rejected() {
        let attempt = UpdateAttemptId::generate();
        let mut proof = HealthProof::new(
            attempt,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        // Ustawienie znacznika czasu na 60 sekund wstecz przy limicie 15s
        proof.created_at = Timestamp::now() - SignedDuration::from_secs(60);

        let err = proof
            .validate(&attempt, "1.2.1", "abcdef123456", 15)
            .expect_err("przestarzały dowód zdrowia musi zostać odrzucony");
        assert!(matches!(err, UpdaterError::SafetyGate(_)));
    }

    #[test]
    fn startup_check_proof_uses_only_the_compiled_identity() {
        let identity = crate::core::build_info::BuildIdentity::current();
        let attempt = UpdateAttemptId::generate();

        let proof = HealthProof::for_startup_check(
            attempt,
            identity,
            None,
            None,
            InstallationType::WindowsPortableZip,
        )
        .expect("no expectations");
        assert_eq!(proof.target_version, identity.package_version);
        assert_eq!(proof.target_commit, identity.git_commit_hash);
        assert!(
            proof
                .validate(&attempt, "9.9.9", identity.git_commit_hash, 15)
                .is_err(),
            "a proof from this binary cannot confirm version 9.9.9"
        );

        let matching = HealthProof::for_startup_check(
            attempt,
            identity,
            Some(identity.package_version),
            Some(identity.git_commit_hash),
            InstallationType::LinuxPortableTarGz,
        )
        .expect("matching expectations");
        assert!(
            matching
                .validate(
                    &attempt,
                    identity.package_version,
                    identity.git_commit_hash,
                    15
                )
                .is_ok()
        );
    }

    #[test]
    fn startup_check_refuses_expected_identity_that_differs_from_the_binary() {
        let identity = crate::core::build_info::BuildIdentity::current();
        let attempt = UpdateAttemptId::generate();
        for (version, commit) in [
            (Some("9.9.9"), None),
            (None, Some("0000000")),
            (Some("9.9.9"), Some("0000000")),
        ] {
            let err = HealthProof::for_startup_check(
                attempt,
                identity,
                version,
                commit,
                InstallationType::WindowsPortableZip,
            )
            .expect_err("spoofed expectations must be refused");
            assert!(matches!(err, UpdaterError::SafetyGate(_)));
        }
    }

    #[test]
    fn health_proof_contains_no_secret() {
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        let json = serde_json::to_string(&proof).expect("serialize");
        let forbidden = [
            "secret",
            "token",
            "password",
            "key",
            "bearer",
            "credential",
            "auth",
        ];
        for word in forbidden {
            assert!(
                !json.to_ascii_lowercase().contains(word),
                "Dowód zdrowia zawiera zabronione słowo '{word}'"
            );
        }
    }

    #[test]
    fn health_proof_cannot_skip_awaiting_health() {
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        // Nowy automat startuje w Idle
        let mut sm = UpdateStateMachine::new();
        let err = proof
            .verify_and_advance_to_committed(&mut sm, &attempt, "1.2.1", "abcdef123456", 15)
            .expect_err("nie wolno pominąć stanów i przejść bezpośrednio z Idle");
        assert!(matches!(err, UpdaterError::InvalidTransition(_)));
        assert_eq!(sm.current_state(), UpdateStateId::Idle);

        // Przejście do Downloading
        sm.transition_to(UpdateStateId::CheckingRelease)
            .expect("step");
        sm.transition_to(UpdateStateId::FetchingManifest)
            .expect("step");
        sm.transition_to(UpdateStateId::VerifyingManifest)
            .expect("step");
        sm.transition_to(UpdateStateId::SelectingAsset)
            .expect("step");
        sm.transition_to(UpdateStateId::Downloading).expect("step");

        let err2 = proof
            .verify_and_advance_to_committed(&mut sm, &attempt, "1.2.1", "abcdef123456", 15)
            .expect_err("nie wolno pominąć stanów i przejść bezpośrednio z Downloading");
        assert!(matches!(err2, UpdaterError::InvalidTransition(_)));
    }

    #[test]
    fn valid_health_proof_allows_commit_transition() {
        let dir = tempdir().expect("tempdir");
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.2.1",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );

        // Zapis i odczyt crash-safe
        proof.save_to_dir(dir.path()).expect("save proof");
        let loaded_proof = HealthProof::load_from_dir(dir.path()).expect("load proof");
        assert_eq!(proof, loaded_proof);

        // Przygotowanie automatu w poprawnym stanie AwaitingHealth
        let mut sm = UpdateStateMachine::new();
        sm.transition_to(UpdateStateId::CheckingRelease)
            .expect("step");
        sm.transition_to(UpdateStateId::FetchingManifest)
            .expect("step");
        sm.transition_to(UpdateStateId::VerifyingManifest)
            .expect("step");
        sm.transition_to(UpdateStateId::SelectingAsset)
            .expect("step");
        sm.transition_to(UpdateStateId::Downloading).expect("step");
        sm.transition_to(UpdateStateId::VerifyingDownload)
            .expect("step");
        sm.transition_to(UpdateStateId::InspectingPackage)
            .expect("step");
        sm.transition_to(UpdateStateId::Staging).expect("step");
        sm.transition_to(UpdateStateId::BuildingUpdatePlan)
            .expect("step");
        sm.transition_to(UpdateStateId::AwaitingApply)
            .expect("step");
        sm.transition_to(UpdateStateId::Applying).expect("step");
        sm.transition_to(UpdateStateId::LaunchingCandidate)
            .expect("step");
        sm.transition_to(UpdateStateId::AwaitingHealth)
            .expect("step");

        loaded_proof
            .verify_and_advance_to_committed(&mut sm, &attempt, "1.2.1", "abcdef123456", 15)
            .expect("poprawny dowód zdrowia musi zatwierdzić Committed");

        assert_eq!(sm.current_state(), UpdateStateId::Committed);
        assert!(sm.current_state().is_terminal_success());
    }

    /// Replika `HealthProof` i jego walidacji z wydanego `v1.4.1`
    /// (`git show v1.4.1:src/cloud/updater/health.rs`, l. 36-53 i 135-160): bez
    /// `deny_unknown_fields`, wymaga `proof_version == 1`. Tak czytają dowód kandydata `1.5.0`
    /// helper Windows z katalogu instalacji (`updater.rs` `v1.4.1` l. 5981-5984: najpierw
    /// `base_dir`, potem staging) i weryfikacja Linux portable w procesie `1.4.1`
    /// (`verify_linux_portable_health`, l. 5586-5620).
    #[derive(Debug, Deserialize)]
    struct V141HealthProof {
        proof_version: u32,
        attempt_id: UpdateAttemptId,
        target_version: String,
        target_commit: String,
        #[allow(dead_code)]
        platform: String,
        #[allow(dead_code)]
        installation_type: InstallationType,
        #[allow(dead_code)]
        created_at: Timestamp,
    }

    fn v141_accepts(
        proof: &V141HealthProof,
        attempt: &UpdateAttemptId,
        version: &str,
        commit: &str,
    ) -> bool {
        proof.proof_version == 1
            && proof.attempt_id == *attempt
            && proof.target_version == version
            && proof.target_commit == commit
    }

    /// O4: aktualizacja `1.4.1 → 1.5.0` — dowód `1.5.0` przechodzi weryfikację `1.4.1`.
    #[test]
    fn v150_d10_proof_with_schema_is_accepted_by_the_v141_verifier() {
        assert_eq!(
            CURRENT_HEALTH_PROOF_VERSION, 1,
            "raising the proof format breaks self-update from v1.4.1 (it requires == 1)"
        );
        let attempt = UpdateAttemptId::generate();
        let proof = HealthProof::new(
            attempt,
            "1.5.0",
            "abcdef123456",
            "linux-x86_64",
            InstallationType::LinuxPortableTarGz,
        );
        assert_eq!(
            proof.supported_schema_version,
            Some(crate::core::database::LATEST_SCHEMA_VERSION)
        );
        let json = serde_json::to_string_pretty(&proof).unwrap();
        assert!(json.contains("\"supported_schema_version\""), "{json}");
        let old: V141HealthProof = serde_json::from_str(&json).expect("v1.4.1 parses the proof");
        assert!(v141_accepts(&old, &attempt, "1.5.0", "abcdef123456"));
        assert!(
            proof
                .validate(&attempt, "1.5.0", "abcdef123456", 15)
                .is_ok()
        );
    }

    /// Dowód kandydata sprzed `1.5.0` (bez pola) — czytelny, ale odrzucany przez nowy
    /// weryfikator: taki kandydat nie otworzyłby zmigrowanej bazy.
    #[test]
    fn v150_d10_proof_without_schema_is_rejected_by_the_new_verifier() {
        let attempt = UpdateAttemptId::generate();
        let mut proof = HealthProof::new(
            attempt,
            "1.4.1",
            "abcdef123456",
            "linux-x86_64",
            InstallationType::LinuxPortableTarGz,
        );
        proof.supported_schema_version = None;
        let json = serde_json::to_string(&proof).unwrap();
        assert!(!json.contains("supported_schema_version"));
        let parsed: HealthProof = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.supported_schema_version, None);
        let err = parsed
            .validate(&attempt, "1.4.1", "abcdef123456", 15)
            .expect_err("no declared schema");
        assert!(
            matches!(&err, UpdaterError::SafetyGate(m) if m.contains("schematu")),
            "{err:?}"
        );
    }

    #[test]
    fn v150_d10_schema_support_boundary() {
        let attempt = UpdateAttemptId::generate();
        let mut proof = HealthProof::new(
            attempt,
            "1.5.0",
            "abcdef123456",
            "windows-x86_64",
            InstallationType::WindowsPortableZip,
        );
        proof.supported_schema_version = Some(11);
        assert!(proof.validate_schema_support(11).is_ok());
        assert!(proof.validate_schema_support(10).is_ok());
        assert!(matches!(
            proof.validate_schema_support(12),
            Err(UpdaterError::SafetyGate(_))
        ));
    }
}
