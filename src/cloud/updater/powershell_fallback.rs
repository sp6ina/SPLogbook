//! Utwardzony fallback kompatybilności PowerShell dla aktualizatora SPLogbook na Windows (M3-B).
//!
//! Zgodnie ze specyfikacją M3-B oraz decyzjami architektonicznymi:
//! - PowerShell jest WYŁĄCZNIE kontrolowanym fallbackiem kompatybilności.
//! - PowerShell nie jest niezależnym updaterem i nie wykonuje operacji sieciowych.
//! - PowerShell otrzymuje wyłącznie przygotowany lokalnie, zweryfikowany kontrakt `WindowsHelperRequest`.
//! - PowerShell bezwzględnie NIE UŻYWA:
//!   * dzikich kart (`*`, `Copy-Item "$staging\*"`, `Copy-Item "$rollback\*"`);
//!   * dynamicznego wykonywania kodu (`Invoke-Expression`, `iex`);
//!   * eskalacji uprawnień (`runas`, `sudo`, `UAC`);
//!   * pobierania z sieci (`Invoke-WebRequest`, `curl`, `wget`, `Net.WebClient`);
//!   * niesprawdzonych stringów argumentów (wymuszone tablice argumentów).
//! - Wszystkie operacje na ścieżkach wymuszają `-LiteralPath`.
//! - Skrypt wymusza `Set-StrictMode -Version Latest` oraz `$ErrorActionPreference = 'Stop'`.
//! - Kopia `.rollback` po udanej aktualizacji jest ZACHOWYWANA (polityka retencji `ADR-03`).

use std::path::Path;

use crate::cloud::updater::helper_protocol::WindowsHelperRequest;

/// Wspólne ciało skryptu fallbacku wykonującego `WindowsHelperRequest` (zmienna `$req`).
///
/// B-02: kandydat do kontroli zdrowia to zaktualizowany `<root>\SPLogbook.exe` (ścieżka z
/// tożsamości planu), a nie kopia w `.staging`. Po zapisaniu wyniku skrypt zwalnia blokadę
/// aktualizacji swojej próby i — gdy żądanie tego chce — uruchamia program ponownie.
const REQUEST_RUNNER_BODY: &str = r#"
$root = $req.installation_root
$currentExe = $req.current_executable
$candExe = Join-Path $root $req.update_plan_identity.candidate_executable
$staging = Join-Path $root '.staging'
$rollback = Join-Path $root '.rollback'
$lockPath = Join-Path $root '.update.lock'
$relaunch = $false
if ($req.PSObject.Properties.Name -contains 'relaunch_after_update') {
    $relaunch = [bool]$req.relaunch_after_update
}
$parentPid = $req.expected_parent_pid
$parentTimeout = [int]$req.parent_process_timeout_seconds
$healthTimeout = [int]$req.candidate_health_timeout_seconds
$healthProofPath = $req.health_proof_path
$attemptId = $req.attempt_id
$targetVer = $req.expected_target_version
$targetCommit = $req.expected_target_commit
$replaceFiles = @($req.update_plan_identity.ordered_replace_entries)
$createFiles = @($req.update_plan_identity.ordered_create_entries)
$resultPath = $req.result_record_path

$planDigest = $req.plan_digest
$journalPath = Join-Path $root '.update_journal.json'
$totalOps = $replaceFiles.Count + $createFiles.Count

# Nieudany zapis wyniku nie przerywa cofania ani zdjęcia blokady.
function Write-HelperResult($exitCode, $category, $finalState, $rollbackRes, $healthRes, $completedOps, $err, $manual = $false) {
    try {
        $errMsg = if ($err) { $err } else { "" }
        $resObj = [PSCustomObject]@{
            result_version = 1
            attempt_id = $attemptId
            plan_digest = $planDigest
            final_update_state = $finalState
            helper_engine = 'PowerShellFallback'
            result_category = $category
            status = $category
            exit_code = [int]$exitCode
            rollback_result = $rollbackRes
            health_result = $healthRes
            completed_operation_count = [int]$completedOps
            total_operation_count = [int]$totalOps
            backup_retained = $true
            manual_recovery_required = [bool]$manual
            sanitized_diagnostic_summary = $errMsg
            completion_time = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        }
        $resJson = ConvertTo-Json -InputObject $resObj
        Set-Content -LiteralPath $resultPath -Value $resJson -Encoding UTF8
    } catch {
    }
}

# Zapis pod inną nazwą i podmiana: przerwany zapis nie zostawia połowy pliku.
function Write-WholeFile($path, $text) {
    $temp = "$path.$PID.tmp"
    $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes($text)
    $stream = [System.IO.File]::Create($temp)
    try {
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Flush($true)
    } finally {
        $stream.Dispose()
    }
    Move-Item -LiteralPath $temp -Destination $path -Force
}

# Ten sam dziennik zmian, co w HelperOperationJournal: po przerwaniu następny start programu wie,
# że pliki mogą być pomieszane (RD-4-MED-02).
$journal = New-Object System.Collections.ArrayList
function Add-JournalEntry($type, $rel, $oldSum, $newSum) {
    [void]$journal.Add([PSCustomObject]@{
        index = [int]$journal.Count
        op_type = $type
        relative_path = $rel
        backup_performed = [bool]($null -ne $oldSum)
        backup_sha256 = $oldSum
        apply_started = $true
        new_sha256 = $newSum
        apply_performed = $false
        rollback_performed = $false
        timestamp = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    })
}
function Save-Journal {
    $record = [PSCustomObject]@{
        attempt_id = $attemptId
        plan_digest = $planDigest
        entries = @($journal.ToArray())
    }
    Write-WholeFile $journalPath (ConvertTo-Json -InputObject $record -Depth 5)
}

# Wpisuje do blokady ten skrypt zamiast zamkniętego programu, jak claim_lock_for_attempt.
function Lock-UpdateAttempt {
    try {
        $lockRecord = ConvertFrom-Json -InputObject (Get-Content -LiteralPath $lockPath -Raw -Encoding UTF8)
        if ($lockRecord.attempt_id -eq $attemptId) {
            $lockRecord.pid = [int]$PID
            $lockRecord.sanitized_executable_identity = 'powershell.exe'
            if ($lockRecord.creation_time -is [datetime]) {
                $lockRecord.creation_time = $lockRecord.creation_time.ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
            }
            Write-WholeFile $lockPath (ConvertTo-Json -InputObject $lockRecord)
        }
    } catch {
    }
}

function Unlock-UpdateAttempt {
    if (Test-Path -LiteralPath $lockPath) {
        try {
            $lockRecord = ConvertFrom-Json -InputObject (Get-Content -LiteralPath $lockPath -Raw -Encoding UTF8)
            if ($lockRecord.attempt_id -eq $attemptId) {
                Remove-Item -LiteralPath $lockPath -Force
            }
        } catch {
        }
    }
}

# Suma SHA-256 z .NET: nie zależy od modułów PowerShella zainstalowanych na komputerze.
function Get-FileSum($path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $stream = [System.IO.File]::OpenRead($path)
    try {
        return [System.BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '').ToLowerInvariant()
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}

# Plik liczy się jako skopiowany dopiero wtedy, gdy zgadza się jego suma.
function Copy-VerifiedFile($from, $to, $sum) {
    Copy-Item -LiteralPath $from -Destination $to -Force
    if ((Get-FileSum $to) -ne $sum) { throw "SHA-256 mismatch: $to" }
}

# Ścieżka z planu musi zostać w katalogu programu i nie może prowadzić przez dowiązanie.
function Test-PlanPath($rel) {
    if (-not ($rel -is [string]) -or $rel -match '[\\:?"<>|]' -or $rel.Contains('*')) { return $false }
    $at = $root
    foreach ($part in $rel.Split('/')) {
        if ($part -eq '' -or $part -match '[. ]$') { return $false }
        $at = Join-Path $at $part
        if (Test-Path -LiteralPath $at) {
            $item = Get-Item -LiteralPath $at -Force
            if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) { return $false }
        }
    }
    return $true
}

# Sumy nowych plików ze stagingu i starych plików z kopii.
$newSums = @{}
$oldSums = @{}

# 10B.1j (R3-MED-06): przywrócenie z kopii plik po pliku. Błąd jednego pliku nie przerywa
# pozostałych ani raportu; zwraca liczbę plików, których nie udało się przywrócić.
function Restore-FromRollback {
    $failed = 0
    $restored = @{}
    foreach ($rel in $createFiles) {
        $t = Join-Path $root $rel
        try {
            if (Test-Path -LiteralPath $t) { Remove-Item -LiteralPath $t -Force }
            $restored[$rel] = $true
        } catch {
            $failed++
        }
    }
    foreach ($rel in $replaceFiles) {
        $bk = Join-Path $rollback $rel
        try {
            if (Test-Path -LiteralPath $bk) {
                Copy-VerifiedFile $bk (Join-Path $root $rel) $oldSums[$rel]
                $restored[$rel] = $true
            } else {
                $failed++
            }
        } catch {
            $failed++
        }
    }
    foreach ($entry in $journal) { $entry.rollback_performed = $restored.ContainsKey($entry.relative_path) }
    try {
        Save-Journal
    } catch {
    }
    return [int]$failed
}

function Test-HealthProof {
    if (-not (Test-Path -LiteralPath $healthProofPath)) {
        return $false
    }
    try {
        $proofContent = Get-Content -LiteralPath $healthProofPath -Raw -Encoding UTF8
        $proofJson = ConvertFrom-Json -InputObject $proofContent
        $proofFields = $proofJson.PSObject.Properties.Name
        if (-not ($proofFields -contains 'proof_version') -or $proofJson.proof_version -ne 1) {
            return $false
        }
        # D-10 (10B.1a, A-MED-06): kandydat musi obsługiwać schemat bazy, do którego bieżąca
        # wersja już ją zmigrowała — jak natywne weryfikatory (health.rs, validate_schema_support).
        if (-not ($proofFields -contains 'supported_schema_version') -or $null -eq $proofJson.supported_schema_version) {
            return $false
        }
        if ([int64]$proofJson.supported_schema_version -lt [int64]$requiredSchema) {
            return $false
        }
        # Dowód musi być świeży, jak w health.rs: najwyżej 15 s i nie z przyszłości.
        $created = $proofJson.created_at
        if (-not ($created -is [datetime])) {
            $text = ([string]$created) -replace '(\.\d{1,7})\d*', '$1'
            $created = [datetime]::Parse($text, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::RoundtripKind)
        }
        $age = ((Get-Date).ToUniversalTime() - $created.ToUniversalTime()).TotalSeconds
        if ($age -gt 15 -or $age -lt -5) {
            return $false
        }
        return ($proofJson.attempt_id -eq $attemptId -and $proofJson.target_version -eq $targetVer -and $proofJson.target_commit -eq $targetCommit)
    } catch {
        return $false
    }
}

# Kody wyjścia są te same co w WindowsHelperExitCode.
$abortCode = 10
try {
    if ($req.request_version -ne 1) {
        $abortCode = 11
        throw "Unsupported request version: $($req.request_version)"
    }

    $abortCode = 16
    $parentDeadline = (Get-Date).AddSeconds($parentTimeout)
    while (Get-Process -Id $parentPid -ErrorAction SilentlyContinue) {
        if ((Get-Date) -gt $parentDeadline) {
            throw 'Parent process did not exit within designated timeout'
        }
        Start-Sleep -Milliseconds 250
    }
    Start-Sleep -Milliseconds 300
    Lock-UpdateAttempt

    # Ścieżki i pliki stagingu są sprawdzane po zakończeniu programu, tuż przed podmianą.
    foreach ($rel in ($replaceFiles + $createFiles)) {
        $abortCode = 15
        if (-not (Test-PlanPath $rel)) { throw "Unsafe path in the plan: $rel" }
        $abortCode = 14
        $src = Join-Path $staging $rel
        $sum = Get-FileSum $src
        $expected = $req.staging_file_expectations.PSObject.Properties[$rel]
        if ($null -ne $expected) {
            $size = (Get-Item -LiteralPath $src -Force).Length
            if ($sum -ne $expected.Value.sha256 -or $size -ne [int64]$expected.Value.size) {
                throw "Staged file changed: $rel"
            }
        }
        $newSums[$rel] = $sum
    }
    foreach ($rel in $createFiles) {
        if (Test-Path -LiteralPath (Join-Path $root $rel)) { throw "File appeared after the plan was made: $rel" }
    }
} catch {
    Write-HelperResult $abortCode 'AbortedPreApply' 'FailedPreApply' $null $null 0 $_.Exception.Message
    Unlock-UpdateAttempt
    exit $abortCode
}

try {
    if (Test-Path -LiteralPath $rollback) { Remove-Item -Recurse -Force -LiteralPath $rollback }
    New-Item -ItemType Directory -Force -Path $rollback | Out-Null
    foreach ($rel in $replaceFiles) {
        $orig = Join-Path $root $rel
        $dest = Join-Path $rollback $rel
        $destDir = Split-Path $dest -Parent
        if (-not (Test-Path -LiteralPath $destDir)) { New-Item -ItemType Directory -Force -Path $destDir | Out-Null }
        $oldSums[$rel] = Get-FileSum $orig
        Copy-VerifiedFile $orig $dest $oldSums[$rel]
    }
    # Dziennik jest na dysku, zanim zmieni się pierwszy plik programu; bez niego nic się nie zmienia.
    foreach ($rel in $replaceFiles) { Add-JournalEntry 'Replace' $rel $oldSums[$rel] $newSums[$rel] }
    foreach ($rel in $createFiles) { Add-JournalEntry 'Create' $rel $null $newSums[$rel] }
    Save-Journal
} catch {
    # Kopia zapasowa niepełna: instalacja nie została jeszcze zmieniona.
    Write-HelperResult 18 'AbortedPreApply' 'FailedPreApply' $null $null 0 "Backup failed: $($_.Exception.Message)"
    Unlock-UpdateAttempt
    exit 18
}

# 10B.1h (F-MED-17): błąd w połowie podmiany przywraca pliki z kopii i zwalnia blokadę.
try {
    foreach ($rel in $replaceFiles) {
        $src = Join-Path $staging $rel
        $dst = Join-Path $root $rel
        Copy-VerifiedFile $src $dst $newSums[$rel]
    }

    foreach ($rel in $createFiles) {
        $src = Join-Path $staging $rel
        $dst = Join-Path $root $rel
        $dstDir = Split-Path $dst -Parent
        if (-not (Test-Path -LiteralPath $dstDir)) { New-Item -ItemType Directory -Force -Path $dstDir | Out-Null }
        Copy-VerifiedFile $src $dst $newSums[$rel]
    }
} catch {
    $applyError = $_.Exception.Message
    $restoreFailures = Restore-FromRollback
    if ($restoreFailures -gt 0) {
        # Instalacja nie wróciła do stanu sprzed podmiany: bez ponownego uruchomienia.
        Write-HelperResult 21 'FailedRollbackFailed' 'FailedPostApply' 'Failed' $null 0 "Apply failed: $applyError; rollback failed for $restoreFailures file(s)" $true
        Unlock-UpdateAttempt
        exit 21
    }
    Write-HelperResult 19 'FailedRollbackSucceeded' 'FailedPostApply' 'Success' $null 0 "Apply failed: $applyError"
    Unlock-UpdateAttempt
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 19
}

$candArgs = @(
    '--check-health-startup',
    '--update-attempt-id', "`"$attemptId`"",
    '--health-proof-path', "`"$healthProofPath`"",
    '--expected-version', "`"$targetVer`"",
    '--expected-commit', "`"$targetCommit`""
)
try {
    if (Test-Path -LiteralPath $healthProofPath) { Remove-Item -Force -LiteralPath $healthProofPath }
    $proc = Start-Process -FilePath $candExe -ArgumentList $candArgs -WorkingDirectory $root -PassThru
} catch {
    $launchError = $_.Exception.Message
    $restoreFailures = Restore-FromRollback
    if ($restoreFailures -gt 0) {
        Write-HelperResult 21 'FailedRollbackFailed' 'FailedPostApply' 'Failed' $null $totalOps "Launch failed: $launchError; rollback failed for $restoreFailures file(s)" $true
        Unlock-UpdateAttempt
        exit 21
    }
    Write-HelperResult 22 'FailedRollbackSucceeded' 'FailedPostApply' 'Success' $null $totalOps "Launch failed: $launchError"
    Unlock-UpdateAttempt
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 22
}

$hDeadline = (Get-Date).AddSeconds($healthTimeout)
$healthVerified = $false
try {
    while ((Get-Date) -lt $hDeadline) {
        if (Test-HealthProof) {
            $healthVerified = $true
            break
        }
        if ($proc.HasExited) {
            $healthVerified = Test-HealthProof
            break
        }
        Start-Sleep -Milliseconds 250
    }
} catch {
    $healthVerified = $false
}

if ($healthVerified) {
    # Nowe pliki są sprawdzone, więc dziennik nie ma już czego zgłaszać.
    Remove-Item -Force -LiteralPath $journalPath -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force -LiteralPath $staging -ErrorAction SilentlyContinue
    Remove-Item -Force -LiteralPath $healthProofPath -ErrorAction SilentlyContinue
    Write-HelperResult 0 'Success' 'Committed' 'None' 'Passed' $totalOps ''
    Unlock-UpdateAttempt
    # Ponowne uruchomienie zaktualizowanego programu (ta sama ścieżka co current_executable).
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 0
} else {
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    # Windows nie pozwala zastąpić pliku programu, dopóki proces się nie skończy.
    try {
        $proc.WaitForExit(10000) | Out-Null
    } catch {
    }
    # 10B.1j (R3-MED-06): błąd przywracania nie przerywa skryptu przed raportem i zdjęciem
    # blokady (`$ErrorActionPreference = 'Stop'`).
    $restoreFailures = Restore-FromRollback
    if ($restoreFailures -gt 0) {
        Write-HelperResult 21 'FailedRollbackFailed' 'FailedPostApply' 'Failed' 'TimedOut' $totalOps "Health verification failed - rollback failed for $restoreFailures file(s)" $true
        Unlock-UpdateAttempt
        exit 21
    }
    Write-HelperResult 23 'FailedRollbackSucceeded' 'FailedPostApply' 'Success' 'TimedOut' $totalOps 'Health verification failed - rollback succeeded'
    Unlock-UpdateAttempt
    # Po rollbacku uruchamiamy przywrocona wersje, nigdy odrzuconego kandydata.
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 23
}
"#;

/// Nagłówek każdego skryptu fallbacku: tryb ścisły i zatrzymanie na pierwszym błędzie.
const SCRIPT_PRELUDE: &str = "Set-StrictMode -Version Latest\n\
                              $ErrorActionPreference = 'Stop'\n\
                              $ConfirmPreference = 'None'\n\n";

/// Wymagany schemat bazy w `Test-HealthProof` (`10B.1a`, `A-MED-06`): schemat, który zna
/// generująca skrypt (bieżąca) wersja — `LATEST_SCHEMA_VERSION`, jak w natywnych weryfikatorach.
fn required_schema_line() -> String {
    format!(
        "$requiredSchema = {}\n",
        crate::core::database::LATEST_SCHEMA_VERSION
    )
}

/// Generuje utwardzony skrypt PowerShell wykonujący operację na podstawie pliku `WindowsHelperRequest`.
pub fn generate_powershell_from_request_file(request_path: &Path) -> String {
    let req_str = ps_single_quoted(&request_path.to_string_lossy());

    format!(
        "{SCRIPT_PRELUDE}\
         $reqPath = {req_str}\n\
         if (-not (Test-Path -LiteralPath $reqPath)) {{\n\
             Write-Error \"Plik zlecenia nie istnieje: $reqPath\"\n\
             exit 10\n\
         }}\n\
         \n\
         $raw = Get-Content -LiteralPath $reqPath -Raw -Encoding UTF8\n\
         $req = ConvertFrom-Json -InputObject $raw\n\
         {schema}\
         {REQUEST_RUNNER_BODY}",
        schema = required_schema_line()
    )
}

/// Tekst jako literał PowerShella w pojedynczych cudzysłowach. PowerShell traktuje jak
/// apostrof także `‘` `’` `‚` `‛`; każdy z nich jest podwajany (`10B.1h`, `F-MED-17`).
pub(crate) fn ps_single_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Generuje utwardzony skrypt z wbudowanego obiektu `WindowsHelperRequest`.
///
/// `10B.1h` (`F-MED-17`): JSON zlecenia jest zwykłym literałem w pojedynczych cudzysłowach.
/// W here-stringu `@'...'@` apostrofów się nie podwaja, więc ścieżka z `'` zmieniała się w `''`.
pub fn generate_powershell_from_request(req: &WindowsHelperRequest) -> String {
    let req_json = serde_json::to_string_pretty(req).unwrap_or_default();
    let literal = ps_single_quoted(&req_json);

    format!(
        "{SCRIPT_PRELUDE}\
         $raw = {literal}\n\
         $req = ConvertFrom-Json -InputObject $raw\n\
         {schema}\
         {REQUEST_RUNNER_BODY}",
        schema = required_schema_line()
    )
}

/// Zawartość pliku `.ps1`. Windows PowerShell 5.1 czyta skrypt bez BOM w stronie kodowej
/// systemu, więc bez niego ścieżka z polskimi literami zmieniałaby się w inną.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn script_file(req: &WindowsHelperRequest) -> String {
    format!("\u{feff}{}", generate_powershell_from_request(req))
}

/// Skrypt z planu taki, jaki powstaje w programie: plan → [`WindowsHelperRequest`] → skrypt.
#[cfg(test)]
pub(crate) mod test_script {
    use super::*;
    use crate::cloud::updater::UpdatePlan;
    use crate::cloud::updater::helper_protocol::{
        CURRENT_HELPER_REQUEST_VERSION, UpdatePlanIdentity,
    };
    use crate::cloud::updater::{ManagementMode, UpdateAttemptId};
    use std::path::PathBuf;

    pub(crate) const ROOT: &str = "/splogbook";

    pub(crate) struct PlanScript {
        /// Polecenia bez wbudowanego zlecenia.
        pub code: String,
        /// Zlecenie odczytane z powrotem ze skryptu.
        pub request: WindowsHelperRequest,
    }

    /// Pliki względem [`ROOT`]: podmieniane, nowe i zachowywane.
    pub(crate) fn plan_script(replace: &[&str], create: &[&str], preserve: &[&str]) -> PlanScript {
        let root = Path::new(ROOT);
        let entry = |rel: &&str| (PathBuf::from(rel), root.join(rel));
        let plan = UpdatePlan {
            replace_files: replace.iter().map(entry).collect(),
            create_files: create.iter().map(entry).collect(),
            preserve_files: preserve
                .iter()
                .map(|rel| (root.join(rel), "Preserved".into()))
                .collect(),
            rejected_files: Vec::new(),
        };
        let attempt_id = UpdateAttemptId::generate();
        let commit = "0".repeat(40);
        let identity = UpdatePlanIdentity::from_plan(
            attempt_id,
            root,
            &plan,
            "SPLogbook.exe",
            "1.6.0",
            &commit,
            "windows-x86_64",
        )
        .unwrap();
        let request = WindowsHelperRequest {
            request_version: CURRENT_HELPER_REQUEST_VERSION,
            attempt_id,
            transaction_record_path: root.join(".update_transaction.json"),
            installation_root: root.to_path_buf(),
            current_executable: root.join("SPLogbook.exe"),
            candidate_executable: root.join(".staging").join("SPLogbook.exe"),
            expected_parent_pid: 1234,
            expected_current_binary_identity: None,
            installed_version: None,
            expected_target_version: "1.6.0".into(),
            expected_target_commit: commit,
            update_management_mode: ManagementMode::SelfManaged,
            plan_digest: identity.compute_digest(),
            update_plan_identity: identity,
            health_proof_path: root.join(".health_ok"),
            parent_process_timeout_seconds: 5,
            candidate_health_timeout_seconds: 5,
            result_record_path: root.join(".update_helper_result.json"),
            diagnostic_log_path: root.join(".update_helper.log"),
            staging_file_expectations: std::collections::BTreeMap::new(),
            enforce_strict_staging_entries: false,
            relaunch_after_update: false,
        };
        let script = generate_powershell_from_request(&request);
        let (before, rest) = script.split_once("$raw = '").unwrap();
        let (json, after) = rest.split_once("'\n$req = ").unwrap();
        let embedded: WindowsHelperRequest =
            serde_json::from_str(&json.replace("''", "'")).unwrap();
        assert_eq!(embedded.plan_digest, request.plan_digest);
        PlanScript {
            code: format!("{before}{after}"),
            request: embedded,
        }
    }

    impl PlanScript {
        pub(crate) fn replaced(&self) -> &[String] {
            &self.request.update_plan_identity.ordered_replace_entries
        }

        pub(crate) fn created(&self) -> &[String] {
            &self.request.update_plan_identity.ordered_create_entries
        }

        /// Żadne polecenie nie dotyka pliku zachowywanego: nie ma go na listach, które skrypt
        /// czyta, a listy zachowywanych skrypt nie czyta wcale.
        pub(crate) fn assert_untouched(&self, name: &str) {
            assert!(!self.code.contains(name), "{name}");
            assert!(!self.code.contains("preserve"));
            let mut touched = self.replaced().iter().chain(self.created());
            assert!(!touched.any(|entry| entry.contains(name)), "{name}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_script::plan_script;
    use super::*;

    #[test]
    fn powershell_script_generation_has_strict_mode_and_no_wildcards() {
        let plan = plan_script(
            &["SPLogbook.exe"],
            &["resources/icon.png"],
            &["databases/default_log.db"],
        );
        let script = &plan.code;

        assert!(script.contains("Set-StrictMode -Version Latest"));
        assert!(script.contains("$ErrorActionPreference = 'Stop'"));
        assert!(!script.contains("Copy-Item -Path \"$staging\\*\""));
        assert!(!script.contains("Copy-Item -Path \"$rollback\\*\""));
        assert!(!script.contains("$staging\\*"));
        assert!(!script.contains("$rollback\\*"));
        assert!(!script.contains("Invoke-Expression"));
        assert!(!script.contains("iex"));
        assert!(!script.contains("runas"));
        plan.assert_untouched("default_log.db");
        assert_eq!(plan.replaced(), ["SPLogbook.exe"]);
        assert!(
            script.contains("$replaceFiles = @($req.update_plan_identity.ordered_replace_entries)")
        );
    }

    #[test]
    fn powershell_request_runner_has_strict_mode_and_structured_args() {
        let runner = generate_powershell_from_request_file(Path::new("C:\\temp\\request.json"));

        assert!(runner.contains("Set-StrictMode -Version Latest"));
        assert!(runner.contains("$ErrorActionPreference = 'Stop'"));
        assert!(!runner.contains("Invoke-Expression"));
        assert!(!runner.contains("iex"));
        assert!(!runner.contains("runas"));
        assert!(runner.contains("ConvertFrom-Json"));
        assert!(runner.contains("-LiteralPath"));
    }

    #[test]
    fn helper_parity_plan_safety_policy() {
        let plan = plan_script(
            &["SPLogbook.exe"],
            &["config/station.json"],
            &["databases/default_log.db", "station_config.json"],
        );
        let script = &plan.code;

        // Ochrona baz danych i konfiguracji użytkownika
        plan.assert_untouched("default_log.db");
        plan.assert_untouched("station_config.json");
        // Zakaz dynamicznego wykonywania i eskalacji
        assert!(!script.contains("Invoke-Expression"));
        assert!(!script.contains("iex"));
        assert!(!script.contains("runas"));
    }

    #[test]
    fn helper_parity_rollback_retention() {
        let script = plan_script(&["SPLogbook.exe"], &[], &[]).code;

        // Skrypt nie może usuwać katalogu .rollback po sukcesie
        let success_block = script
            .split("if ($healthVerified) {")
            .nth(1)
            .and_then(|s| s.split("} else {").next())
            .expect("the success block");
        assert!(success_block.contains("exit 0"), "{success_block}");
        assert!(
            !success_block.contains("Remove-Item -Recurse -Force -LiteralPath $rollback"),
            "Katalog .rollback musi być zachowany po sukcesie na potrzeby retencji"
        );
    }

    /// `10B.1a` (`A-MED-06`): oba generatory fallbacku przekazują wymagany schemat bazy, a
    /// `Test-HealthProof` odrzuca (fail-closed) dowód bez `proof_version = 1` i bez
    /// `supported_schema_version` albo z niższym schematem — przed porównaniem tożsamości.
    #[test]
    fn a_med_06_fallback_health_proof_requires_the_schema_and_proof_version() {
        let required = format!(
            "$requiredSchema = {}\n",
            crate::core::database::LATEST_SCHEMA_VERSION
        );
        let runner = generate_powershell_from_request_file(Path::new("C:\\temp\\req.json"));
        assert_eq!(runner.matches(&required).count(), 1, "{runner}");
        let defined = runner.find(&required).unwrap();
        let function = runner.find("function Test-HealthProof").unwrap();
        assert!(
            defined < function,
            "the schema is defined before it is used"
        );
        let body = &runner[function..];
        let body = &body[..body.find("\n}\n").unwrap()];
        for needle in [
            "$proofFields -contains 'proof_version'",
            "$proofJson.proof_version -ne 1",
            "$proofFields -contains 'supported_schema_version'",
            "$null -eq $proofJson.supported_schema_version",
            "[int64]$proofJson.supported_schema_version -lt [int64]$requiredSchema",
        ] {
            assert!(body.contains(needle), "`{needle}` missing in:\n{body}");
        }
        let schema_gate = body.find("supported_schema_version").unwrap();
        let identity = body.find("$proofJson.attempt_id -eq $attemptId").unwrap();
        assert!(schema_gate < identity, "fail-closed schema gate first");
    }

    #[test]
    fn helper_parity_exit_codes_alignment() {
        let runner = generate_powershell_from_request_file(Path::new("C:\\temp\\req.json"));

        // Każdy kod skryptu jest kodem `WindowsHelperExitCode` (`D-08-MED-06`).
        let codes = |prefix: &str| -> std::collections::BTreeSet<i32> {
            let after = runner.split(prefix).skip(1);
            let digits = after.map(|text| {
                let end = text
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(text.len());
                text[..end].parse().ok()
            });
            digits.flatten().collect()
        };
        let all = codes("exit ");
        assert_eq!(all, [0, 10, 18, 19, 21, 22, 23].into());
        let aborts = codes("$abortCode = ");
        assert_eq!(aborts, [10, 11, 14, 15, 16].into());
        for code in all.iter().chain(&aborts) {
            let known =
                crate::cloud::updater::helper_protocol::WindowsHelperExitCode::from_i32(*code);
            assert!(known.is_some(), "{code}");
        }
        let results = codes("Write-HelperResult ");
        assert!(results.is_subset(&all), "{results:?}");
    }

    /// `10B.1h` (`F-MED-17`): literał PowerShella podwaja każdy znak, który PowerShell bierze za
    /// apostrof — ścieżka z apostrofem trafia do zlecenia bez zmian.
    #[test]
    fn f_med_17_single_quoted_literal_keeps_apostrophes() {
        assert_eq!(ps_single_quoted("C:\\O'Brien"), "'C:\\O''Brien'");
        assert_eq!(
            ps_single_quoted("a\u{2018}b\u{2019}c\u{201A}d\u{201B}e"),
            "'a\u{2018}\u{2018}b\u{2019}\u{2019}c\u{201A}\u{201A}d\u{201B}\u{201B}e'"
        );
        // Odwrócenie podwojenia (jak robi PowerShell) daje tekst wejściowy.
        let text = "{\"root\":\"C:\\\\Users\\\\O'Brien\\\\SPLogbook\"}";
        let literal = ps_single_quoted(text);
        let inner = &literal[1..literal.len() - 1];
        assert_eq!(inner.replace("''", "'"), text);
        assert!(!literal.contains("@'"));
    }

    /// `10B.1h` (`F-MED-17`): błąd kopiowania w połowie podmiany przywraca pliki i zwalnia
    /// blokadę zamiast zostawić instalację w połowie.
    #[test]
    fn f_med_17_copy_failures_roll_back_and_unlock() {
        let script = REQUEST_RUNNER_BODY;
        let apply = script.find("# 10B.1h (F-MED-17)").unwrap();
        let tail = &script[apply..];
        let catch = tail.find("} catch {").unwrap();
        let handler = &tail[catch..tail.find("exit 19").unwrap()];
        for step in [
            "Restore-FromRollback",
            "Write-HelperResult 19",
            "Unlock-UpdateAttempt",
        ] {
            assert!(handler.contains(step), "{step}");
        }
        assert!(script.contains("exit 18"), "backup failure");
    }

    /// Fragment skryptu od `start` do pierwszego `end` po nim.
    fn section<'a>(script: &'a str, start: &str, end: &str) -> &'a str {
        let from = script.find(start).unwrap_or_else(|| panic!("{start}"));
        let tail = &script[from..];
        &tail[..tail
            .find(end)
            .unwrap_or_else(|| panic!("{end} after {start}"))]
    }

    /// `10B.1j` (`R3-MED-06`): przywracanie nie tłumi błędów, liczy pliki, których nie udało się
    /// przywrócić, i wtedy raportuje `FailedRollbackFailed` (kod 21, ręczna interwencja), a
    /// raport i zdjęcie blokady wykonują się zawsze — po błędzie podmiany i po błędzie zdrowia.
    #[test]
    fn r3_med_06_rollback_failures_are_reported_and_always_unlock() {
        let script = REQUEST_RUNNER_BODY;
        let restore = section(script, "function Restore-FromRollback", "\n}\n");
        assert!(!restore.contains("SilentlyContinue"), "{restore}");
        // Dwa razy pliki i raz zapis dziennika zmian.
        assert_eq!(restore.matches("try {").count(), 3, "{restore}");
        assert_eq!(restore.matches("$failed++").count(), 3, "{restore}");
        assert!(restore.contains("return [int]$failed"));
        let mut rollbacks = 0;
        for (start, end) in [
            ("$applyError = $_.Exception.Message", "exit 19"),
            ("$launchError = $_.Exception.Message", "exit 22"),
            ("Stop-Process -Id $proc.Id", "exit 23"),
        ] {
            let branch = section(script, start, end);
            assert!(
                !branch.contains("Copy-Item"),
                "copies only in Restore-FromRollback"
            );
            let failed = section(branch, "if ($restoreFailures -gt 0)", "exit 21");
            for step in [
                "Write-HelperResult 21 'FailedRollbackFailed' 'FailedPostApply' 'Failed'",
                "$true",
                "Unlock-UpdateAttempt",
            ] {
                assert!(failed.contains(step), "{start}: {step}");
            }
            assert!(
                !failed.contains("Start-Process"),
                "{start}: no relaunch of a broken install"
            );
            rollbacks += 1;
        }
        assert_eq!(rollbacks, 3);
        assert!(script.contains("manual_recovery_required = [bool]$manual"));
        assert_eq!(
            crate::cloud::updater::helper_protocol::WindowsHelperExitCode::from_i32(21),
            Some(crate::cloud::updater::helper_protocol::WindowsHelperExitCode::ApplyFailedRollbackFailed)
        );
    }
    /// `v1.6.0` 7B (`D-08-MED-06`, `G-08-MED-07`): każdy krok, który może się nie udać, leży w
    /// `try`, a jego `catch` zapisuje wynik i zdejmuje blokadę.
    #[test]
    fn v160_7b_every_fallback_step_ends_with_a_result_and_no_lock() {
        let script = REQUEST_RUNNER_BODY;
        let start = script.find("$abortCode = 10").expect("the first step");
        // Na poziomie głównym (bez wcięcia) zostają tylko bloki i proste przypisania.
        let mut depth = 0i32;
        for line in script[start..].lines() {
            let bare = line.trim();
            if depth == 0 && !bare.is_empty() && !bare.starts_with('#') {
                let simple = bare.starts_with("try {")
                    || bare == "if ($healthVerified) {"
                    || bare == "$candArgs = @("
                    || bare.starts_with("$abortCode =")
                    || bare.starts_with("$hDeadline =")
                    || bare.starts_with("$healthVerified =");
                assert!(simple, "a step outside try: {bare}");
            }
            let count = |chars: [char; 2]| bare.matches(chars).count() as i32;
            depth += count(['{', '(']) - count(['}', ')']);
        }
        assert_eq!(depth, 0, "balanced blocks");
        for (start, end) in [
            ("$abortCode = 10", "exit $abortCode"),
            (
                "New-Item -ItemType Directory -Force -Path $rollback",
                "exit 18",
            ),
            ("# 10B.1h (F-MED-17)", "exit 19"),
            ("$candArgs = @(", "exit 22"),
            ("$hDeadline =", "exit 23"),
        ] {
            let step = section(script, start, end);
            for needed in ["} catch {", "Write-HelperResult ", "Unlock-UpdateAttempt"] {
                assert!(step.contains(needed), "{start}: {needed}");
            }
        }
    }

    /// `G-08-MED-07`: ścieżki i sumy są sprawdzane przed podmianą, a każda kopia — po niej.
    #[test]
    fn v160_7b_fallback_checks_paths_and_sums() {
        let script = REQUEST_RUNNER_BODY;
        let checks = section(script, "$abortCode = 16", "exit $abortCode");
        let parent = checks.find("Get-Process -Id $parentPid").expect("wait");
        let path = checks.find("Test-PlanPath $rel").expect("path check");
        let sum = checks.find("$expected.Value.sha256").expect("sum check");
        assert!(parent < path && path < sum, "checked after the wait");
        // Zwykłe kopiowanie jest tylko w funkcji, która sprawdza sumę kopii.
        let copy = section(script, "function Copy-VerifiedFile", "\n}\n");
        assert!(copy.contains("(Get-FileSum $to) -ne $sum"));
        assert_eq!(script.matches("Copy-Item ").count(), 1);
        assert_eq!(copy.matches("Copy-Item ").count(), 1);
        let proof = section(script, "function Test-HealthProof", "\n}\n");
        assert!(proof.contains("$age -gt 15 -or $age -lt -5"));
        assert_eq!(
            crate::cloud::updater::health::DEFAULT_HEALTH_PROOF_MAX_AGE_SECS,
            15
        );
    }

    /// Plik skryptu zaczyna się od BOM, a zlecenie jest jego częścią.
    #[test]
    fn v160_7b_fallback_script_file_has_a_bom_and_its_own_request() {
        let plan = plan_script(&["SPLogbook.exe"], &[], &[]);
        let mut request = plan.request;
        request.installation_root = "C:\\Łączności".into();
        let file = script_file(&request);
        assert!(file.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(file.contains("Łączności"));
        assert!(!file.contains("$reqPath"), "no separate request file");
    }

    /// `RD-4-MED-02`: skrypt zapisuje ten sam dziennik, co pomocnik, zanim zmieni pierwszy plik,
    /// i wpisuje się do blokady.
    #[test]
    fn v160_7c_fallback_keeps_the_journal_of_changes() {
        use crate::cloud::updater::{HelperOperationJournal, OPERATION_JOURNAL_FILENAME};
        let script = REQUEST_RUNNER_BODY;
        let at = |text: &str| script.find(text).unwrap_or_else(|| panic!("no {text}"));
        let apply = at("# 10B.1h (F-MED-17)");
        let saved = at("    Save-Journal\n} catch {\n    # Kopia");
        assert!(at("    Lock-UpdateAttempt\n") < saved && saved < apply);
        assert!(script.contains(&format!("'{OPERATION_JOURNAL_FILENAME}'")));
        let restore = section(script, "function Restore-FromRollback", "\n}\n");
        assert!(restore.contains("rollback_performed") && restore.contains("Save-Journal"));
        let success = section(script, "if ($healthVerified) {", "exit 0");
        assert!(success.contains("Remove-Item -Force -LiteralPath $journalPath"));

        // Pola ze skryptu czyta ten sam typ, co dziennik pomocnika.
        let entry = section(script, "function Add-JournalEntry", "\n}\n");
        let fields: Vec<&str> = entry
            .lines()
            .filter_map(|line| line.trim().split_once(" = ").map(|(name, _)| name))
            .collect();
        let value = |name: &str| match name {
            "index" => "0".to_string(),
            "op_type" => "\"Create\"".to_string(),
            "relative_path" => "\"a/b.dll\"".to_string(),
            "backup_sha256" => "null".to_string(),
            "new_sha256" => format!("\"{}\"", "a".repeat(64)),
            "timestamp" => "\"2026-12-31T10:00:00Z\"".to_string(),
            "apply_started" => "true".to_string(),
            _ => "false".to_string(),
        };
        let body: Vec<String> = fields
            .iter()
            .map(|name| format!("\"{name}\": {}", value(name)))
            .collect();
        let attempt = crate::cloud::updater::UpdateAttemptId::generate();
        let json = serde_json::json!({ "attempt_id": attempt, "plan_digest": "d" }).to_string();
        let json = json.replacen('{', &format!("{{\"entries\": [{{{}}}],", body.join(",")), 1);
        let journal: HelperOperationJournal = serde_json::from_str(&json).expect(&json);
        assert!(journal.entries[0].is_touched());
    }
}
