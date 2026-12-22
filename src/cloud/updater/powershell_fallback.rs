//! Utwardzony fallback kompatybilności PowerShell dla aktualizatora SPLogbook na Windows (M3-B).
//!
//! Zgodnie ze specyfikacją M3-B oraz decyzjami architektonicznymi:
//! - PowerShell jest WYŁĄCZNIE kontrolowanym fallbackiem kompatybilności.
//! - PowerShell nie jest niezależnym updaterem i nie wykonuje operacji sieciowych.
//! - PowerShell otrzymuje wyłącznie przygotowany lokalnie, zweryfikowany kontrakt `WindowsHelperRequest`
//!   lub parametry z zatwierdzonego `UpdatePlan`.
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

use crate::cloud::updater::UpdatePlan;
use crate::cloud::updater::helper_protocol::WindowsHelperRequest;

/// Generuje bezpieczny, utwardzony skrypt PowerShell wykonujący podmianę plików
/// na podstawie zatwierdzonego `UpdatePlan` (kontrolowany fallback kompatybilności).
pub fn generate_powershell_update_script(exe: &Path, pid: u32, plan: &UpdatePlan) -> String {
    let exe_str = exe.to_string_lossy().replace('\'', "''");

    let replace_items: Vec<String> = plan
        .replace_files
        .iter()
        .map(|(r, _)| format!("'{}'", r.to_string_lossy().replace('\'', "''")))
        .collect();
    let replace_items_ps = replace_items.join(", ");

    let create_items: Vec<String> = plan
        .create_files
        .iter()
        .map(|(r, _)| format!("'{}'", r.to_string_lossy().replace('\'', "''")))
        .collect();
    let create_items_ps = create_items.join(", ");

    format!(
        "Set-StrictMode -Version Latest\n\
         $ErrorActionPreference = 'Stop'\n\
         $ConfirmPreference = 'None'\n\
         \n\
         $exe = '{exe_str}'\n\
         $pidToWait = {pid}\n\
         \n\
         $baseDir = Split-Path -Path $exe -Parent\n\
         $staging = Join-Path $baseDir '.staging'\n\
         $rollback = Join-Path $baseDir '.rollback'\n\
         $healthOk = Join-Path $baseDir '.health_ok'\n\
         \n\
         $replaceFiles = @({replace_items_ps})\n\
         $createFiles = @({create_items_ps})\n\
         \n\
         if (Test-Path -LiteralPath $rollback) {{ Remove-Item -Recurse -Force -LiteralPath $rollback }}\n\
         New-Item -ItemType Directory -Force -Path $rollback | Out-Null\n\
         \n\
         $deadline = (Get-Date).AddSeconds(90)\n\
         while (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue) {{\n\
             if ((Get-Date) -gt $deadline) {{ exit 2 }}\n\
             Start-Sleep -Milliseconds 250\n\
         }}\n\
         Start-Sleep -Milliseconds 500\n\
         \n\
         # 1. Kopia zapasowa wylacznie dla plikow podmienianych z UpdatePlan\n\
         foreach ($rel in $replaceFiles) {{\n\
             $orig = Join-Path $baseDir $rel\n\
             if (Test-Path -LiteralPath $orig) {{\n\
                 $dest = Join-Path $rollback $rel\n\
                 $destDir = Split-Path $dest -Parent\n\
                 if (-not (Test-Path -LiteralPath $destDir)) {{ New-Item -ItemType Directory -Force -Path $destDir | Out-Null }}\n\
                 Copy-Item -LiteralPath $orig -Destination $dest -Force\n\
             }}\n\
         }}\n\
         \n\
         # 2. Bezpieczna podmiana plikow programu\n\
         foreach ($rel in $replaceFiles) {{\n\
             $src = Join-Path $staging $rel\n\
             $dst = Join-Path $baseDir $rel\n\
             Copy-Item -LiteralPath $src -Destination $dst -Force\n\
         }}\n\
         \n\
         # 3. Utworzenie nowych dopuszczonych plikow (ziarna/zasoby)\n\
         foreach ($rel in $createFiles) {{\n\
             $src = Join-Path $staging $rel\n\
             $dst = Join-Path $baseDir $rel\n\
             $dstDir = Split-Path $dst -Parent\n\
             if (-not (Test-Path -LiteralPath $dstDir)) {{ New-Item -ItemType Directory -Force -Path $dstDir | Out-Null }}\n\
             Copy-Item -LiteralPath $src -Destination $dst -Force\n\
         }}\n\
         \n\
         if (Test-Path -LiteralPath $healthOk) {{ Remove-Item -Force -LiteralPath $healthOk }}\n\
         \n\
         $argList = @('--check-health-startup')\n\
         $newProc = Start-Process -FilePath $exe -ArgumentList $argList -PassThru\n\
         \n\
         $healthDeadline = (Get-Date).AddSeconds(15)\n\
         $success = $false\n\
         while ((Get-Date) -lt $healthDeadline) {{\n\
             if (Test-Path -LiteralPath $healthOk) {{\n\
                 $success = $true\n\
                 break\n\
             }}\n\
             if ($newProc.HasExited) {{\n\
                 break\n\
             }}\n\
             Start-Sleep -Milliseconds 250\n\
         }}\n\
         \n\
         if ($success) {{\n\
             Remove-Item -Recurse -Force -LiteralPath $staging -ErrorAction SilentlyContinue\n\
             Remove-Item -Force -LiteralPath $healthOk -ErrorAction SilentlyContinue\n\
             # Kopia .rollback jest ZACHOWYWANA zgodnie z konserwatywną polityką retencji (ADR-03)\n\
             exit 0\n\
         }} else {{\n\
             Stop-Process -Id $newProc.Id -Force -ErrorAction SilentlyContinue\n\
             # Rollback: usuniecie nowo utworzonych plikow\n\
             foreach ($rel in $createFiles) {{\n\
                 $target = Join-Path $baseDir $rel\n\
                 if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue }}\n\
             }}\n\
             # Rollback: przywrocenie wylacznie plikow podmienionych z rollbacku\n\
             foreach ($rel in $replaceFiles) {{\n\
                 $bkp = Join-Path $rollback $rel\n\
                 if (Test-Path -LiteralPath $bkp) {{\n\
                     Copy-Item -LiteralPath $bkp -Destination (Join-Path $baseDir $rel) -Force\n\
                 }}\n\
             }}\n\
             Start-Process -FilePath $exe\n\
             exit 9\n\
         }}\n"
    )
}

/// Wspólne ciało skryptu fallbacku wykonującego `WindowsHelperRequest` (zmienna `$req`).
///
/// B-02: kandydat do kontroli zdrowia to zaktualizowany `<root>\SPLogbook.exe` (ścieżka z
/// tożsamości planu), a nie kopia w `.staging`. Po zapisaniu wyniku skrypt zwalnia blokadę
/// aktualizacji swojej próby i — gdy żądanie tego chce — uruchamia program ponownie.
const REQUEST_RUNNER_BODY: &str = r#"
if ($req.request_version -ne 1) {
    Write-Error "Unsupported request version: $($req.request_version)"
    exit 1
}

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
$totalOps = $replaceFiles.Count + $createFiles.Count

function Write-HelperResult($exitCode, $category, $finalState, $rollbackRes, $healthRes, $completedOps, $err, $manual = $false) {
    if ($resultPath) {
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

# 10B.1j (R3-MED-06): przywrócenie z kopii plik po pliku. Błąd jednego pliku nie przerywa
# pozostałych ani raportu; zwraca liczbę plików, których nie udało się przywrócić.
function Restore-FromRollback {
    $failed = 0
    foreach ($rel in $createFiles) {
        $t = Join-Path $root $rel
        try {
            if (Test-Path -LiteralPath $t) { Remove-Item -LiteralPath $t -Force }
        } catch {
            $failed++
        }
    }
    foreach ($rel in $replaceFiles) {
        $bk = Join-Path $rollback $rel
        try {
            if (Test-Path -LiteralPath $bk) {
                Copy-Item -LiteralPath $bk -Destination (Join-Path $root $rel) -Force
            } else {
                $failed++
            }
        } catch {
            $failed++
        }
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
        return ($proofJson.attempt_id -eq $attemptId -and $proofJson.target_version -eq $targetVer -and $proofJson.target_commit -eq $targetCommit)
    } catch {
        return $false
    }
}

$parentDeadline = (Get-Date).AddSeconds($parentTimeout)
while (Get-Process -Id $parentPid -ErrorAction SilentlyContinue) {
    if ((Get-Date) -gt $parentDeadline) {
        Write-HelperResult 2 'AbortedPreApply' 'FailedPreApply' $null $null 0 'Parent process did not exit within designated timeout'
        Unlock-UpdateAttempt
        exit 2
    }
    Start-Sleep -Milliseconds 250
}
Start-Sleep -Milliseconds 300

if (Test-Path -LiteralPath $rollback) { Remove-Item -Recurse -Force -LiteralPath $rollback }
New-Item -ItemType Directory -Force -Path $rollback | Out-Null

try {
    foreach ($rel in $replaceFiles) {
        $orig = Join-Path $root $rel
        if (Test-Path -LiteralPath $orig) {
            $dest = Join-Path $rollback $rel
            $destDir = Split-Path $dest -Parent
            if (-not (Test-Path -LiteralPath $destDir)) { New-Item -ItemType Directory -Force -Path $destDir | Out-Null }
            Copy-Item -LiteralPath $orig -Destination $dest -Force
        }
    }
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
        Copy-Item -LiteralPath $src -Destination $dst -Force
    }

    foreach ($rel in $createFiles) {
        $src = Join-Path $staging $rel
        $dst = Join-Path $root $rel
        $dstDir = Split-Path $dst -Parent
        if (-not (Test-Path -LiteralPath $dstDir)) { New-Item -ItemType Directory -Force -Path $dstDir | Out-Null }
        Copy-Item -LiteralPath $src -Destination $dst -Force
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

if (Test-Path -LiteralPath $healthProofPath) { Remove-Item -Force -LiteralPath $healthProofPath }

$candArgs = @(
    '--check-health-startup',
    '--update-attempt-id', "`"$attemptId`"",
    '--health-proof-path', "`"$healthProofPath`"",
    '--expected-version', "`"$targetVer`"",
    '--expected-commit', "`"$targetCommit`""
)
$proc = Start-Process -FilePath $candExe -ArgumentList $candArgs -WorkingDirectory $root -PassThru

$hDeadline = (Get-Date).AddSeconds($healthTimeout)
$healthVerified = $false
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

if ($healthVerified) {
    Remove-Item -Recurse -Force -LiteralPath $staging -ErrorAction SilentlyContinue
    Remove-Item -Force -LiteralPath $healthProofPath -ErrorAction SilentlyContinue
    Write-HelperResult 0 'Success' 'Committed' 'None' 'Passed' $totalOps ''
    Unlock-UpdateAttempt
    # Ponowne uruchomienie zaktualizowanego programu (ta sama ścieżka co current_executable).
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 0
} else {
    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    # 10B.1j (R3-MED-06): błąd przywracania nie przerywa skryptu przed raportem i zdjęciem
    # blokady (`$ErrorActionPreference = 'Stop'`).
    $restoreFailures = Restore-FromRollback
    if ($restoreFailures -gt 0) {
        Write-HelperResult 21 'FailedRollbackFailed' 'FailedPostApply' 'Failed' 'TimedOut' $totalOps "Health verification failed - rollback failed for $restoreFailures file(s)" $true
        Unlock-UpdateAttempt
        exit 21
    }
    Write-HelperResult 9 'FailedRollbackSucceeded' 'FailedPostApply' 'Success' 'TimedOut' $totalOps 'Health verification failed - rollback succeeded'
    Unlock-UpdateAttempt
    # Po rollbacku uruchamiamy przywrocona wersje, nigdy odrzuconego kandydata.
    if ($relaunch) { Start-Process -FilePath $currentExe -WorkingDirectory $root -ErrorAction SilentlyContinue }
    exit 9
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
             exit 1\n\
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn powershell_script_generation_has_strict_mode_and_no_wildcards() {
        let plan = UpdatePlan {
            replace_files: vec![(
                PathBuf::from("SPLogbook.exe"),
                PathBuf::from("C:\\SPLogbook\\SPLogbook.exe"),
            )],
            create_files: vec![(
                PathBuf::from("resources/icon.png"),
                PathBuf::from("C:\\SPLogbook\\resources\\icon.png"),
            )],
            preserve_files: vec![(
                PathBuf::from("C:\\SPLogbook\\databases\\default_log.db"),
                "Preserved DB".into(),
            )],
            rejected_files: Vec::new(),
        };

        let script = generate_powershell_update_script(
            Path::new("C:\\SPLogbook\\SPLogbook.exe"),
            1234,
            &plan,
        );

        assert!(script.contains("Set-StrictMode -Version Latest"));
        assert!(script.contains("$ErrorActionPreference = 'Stop'"));
        assert!(!script.contains("Copy-Item -Path \"$staging\\*\""));
        assert!(!script.contains("Copy-Item -Path \"$rollback\\*\""));
        assert!(!script.contains("$staging\\*"));
        assert!(!script.contains("$rollback\\*"));
        assert!(!script.contains("Invoke-Expression"));
        assert!(!script.contains("iex"));
        assert!(!script.contains("runas"));
        assert!(!script.contains("default_log.db"));
        assert!(script.contains("$replaceFiles = @('SPLogbook.exe')"));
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
        let plan = UpdatePlan {
            replace_files: vec![(
                PathBuf::from("SPLogbook.exe"),
                PathBuf::from("C:\\SPLogbook\\SPLogbook.exe"),
            )],
            create_files: vec![(
                PathBuf::from("config/station.json"),
                PathBuf::from("C:\\SPLogbook\\config\\station.json"),
            )],
            preserve_files: vec![
                (
                    PathBuf::from("C:\\SPLogbook\\databases\\default_log.db"),
                    "Preserved SQLite DB".into(),
                ),
                (
                    PathBuf::from("C:\\SPLogbook\\station_config.json"),
                    "Preserved User Config".into(),
                ),
            ],
            rejected_files: Vec::new(),
        };

        let script = generate_powershell_update_script(
            Path::new("C:\\SPLogbook\\SPLogbook.exe"),
            4321,
            &plan,
        );

        // Ochrona baz danych i konfiguracji użytkownika
        assert!(!script.contains("default_log.db"));
        assert!(!script.contains("station_config.json"));
        // Zakaz dynamicznego wykonywania i eskalacji
        assert!(!script.contains("Invoke-Expression"));
        assert!(!script.contains("iex"));
        assert!(!script.contains("runas"));
    }

    #[test]
    fn helper_parity_rollback_retention() {
        let plan = UpdatePlan {
            replace_files: vec![(
                PathBuf::from("SPLogbook.exe"),
                PathBuf::from("C:\\SPLogbook\\SPLogbook.exe"),
            )],
            create_files: Vec::new(),
            preserve_files: Vec::new(),
            rejected_files: Vec::new(),
        };

        let script = generate_powershell_update_script(
            Path::new("C:\\SPLogbook\\SPLogbook.exe"),
            4321,
            &plan,
        );

        // Skrypt nie może usuwać katalogu .rollback po sukcesie
        let success_block = script
            .split("if ($success) {")
            .nth(1)
            .and_then(|s| s.split("} else {").next())
            .unwrap_or("");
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

        // Exit codes muszą odpowiadać WindowsHelperExitCode
        assert!(runner.contains("exit 0")); // Success
        assert!(runner.contains("exit 1")); // InvalidArguments
        assert!(runner.contains("exit 2")); // ParentProcessDidNotExit
        assert!(runner.contains("exit 9")); // HealthVerificationFailedRollbackSucceeded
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
        assert_eq!(restore.matches("try {").count(), 2, "{restore}");
        assert_eq!(restore.matches("$failed++").count(), 3, "{restore}");
        assert!(restore.contains("return [int]$failed"));
        let mut rollbacks = 0;
        for (start, end) in [
            ("$applyError = $_.Exception.Message", "exit 19"),
            ("Stop-Process -Id $proc.Id", "exit 9"),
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
        assert_eq!(rollbacks, 2);
        assert!(script.contains("manual_recovery_required = [bool]$manual"));
        assert_eq!(
            crate::cloud::updater::helper_protocol::WindowsHelperExitCode::from_i32(21),
            Some(crate::cloud::updater::helper_protocol::WindowsHelperExitCode::ApplyFailedRollbackFailed)
        );
    }
}
