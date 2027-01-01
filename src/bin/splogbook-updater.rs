// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Natywny program pomocniczy aktualizatora Windows: `splogbook-updater.exe` (M3-B).
//!
//! Zgodnie z decyzjami architektonicznymi i zasadami bezpieczeństwa projektu:
//! - Helper jest wywoływany wyłącznie z parametrem `--request <LOCAL_PATH>`;
//! - Wszelkie próby przekazania adresu URL, pobierania z sieci lub eskalacji uprawnień
//!   są bezwzględnie blokowane i odrzucane z kodem 10 (InvalidArguments);
//! - Helper współpracuje wyłącznie ze zweryfikowanym, wersjonowanym kontraktem `WindowsHelperRequest`;
//! - Wszystkie operacje (backup, apply, health, rollback, cleanup) wykonywane są przez
//!   biblioteczny silnik `WindowsHelperEngine` i kończą się typowanym kodem wyjścia.

use std::path::PathBuf;
use std::process::ExitCode;

use splogbook::cloud::updater::helper_protocol::{WindowsHelperExitCode, WindowsHelperRequest};
use splogbook::cloud::updater::windows_helper::{
    SystemCandidateLauncher, SystemProcessMonitor, WindowsHelperEngine,
};
use splogbook::cloud::updater::{VerifiedInstaller, spawn_detached_installer};

/// Tryb działania pomocnika wywnioskowany z argumentów CLI.
#[derive(Debug, PartialEq, Eq)]
enum HelperCliMode {
    /// Pełne wykonanie procedury aktualizacji na podstawie pliku żądania.
    Execute { request_path: PathBuf },
    /// Wyłącznie walidacja poprawności i integralności pliku żądania.
    ValidateRequestOnly { request_path: PathBuf },
    /// Wypisanie wersji diagnostycznej programu pomocniczego.
    DiagnosticVersion,
    /// Oczekiwanie na zakończenie procesu aplikacji, a następnie uruchomienie instalatora.
    WaitThenRun {
        pid: u32,
        program: PathBuf,
        args: Vec<String>,
        /// Plik instalatora sprawdzany tuż przed uruchomieniem.
        file: FileToVerify,
    },
}

/// Ścieżka, rozmiar i suma SHA-256 z podpisanego manifestu.
#[derive(Debug, PartialEq, Eq)]
struct FileToVerify {
    path: PathBuf,
    size: u64,
    sha256: String,
}

/// Bezpieczny, minimalistyczny parser argumentów CLI pomocnika Windows.
///
/// Odrzuca wszelkie nieznane flagi, parametry sieciowe, flagi omijania zabezpieczeń
/// oraz wielokrotnie przekazane ścieżki żądania.
fn parse_cli_args<I>(args: I) -> Result<HelperCliMode, WindowsHelperExitCode>
where
    I: Iterator<Item = String>,
{
    let mut request_path: Option<PathBuf> = None;
    let mut validate_only = false;
    let mut diagnostic_version = false;
    let mut wait_for_pid: Option<u32> = None;
    let mut run_program: Option<PathBuf> = None;
    let mut run_args: Vec<String> = Vec::new();
    let mut verify_path: Option<PathBuf> = None;
    let mut verify_size: Option<u64> = None;
    let mut verify_sha256: Option<String> = None;

    // Pomijamy nazwę programu (args[0])
    let mut iter = args.skip(1);

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--wait-for-pid" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                wait_for_pid = Some(
                    value
                        .parse::<u32>()
                        .map_err(|_| WindowsHelperExitCode::InvalidArguments)?,
                );
            }
            "--run" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                run_program = Some(PathBuf::from(value));
            }
            "--arg" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                run_args.push(value);
            }
            "--verify-file" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                verify_path = Some(PathBuf::from(value));
            }
            "--verify-size" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                let size = value.parse::<u64>();
                verify_size = Some(size.map_err(|_| WindowsHelperExitCode::InvalidArguments)?);
            }
            "--verify-sha256" => {
                let value = iter.next().ok_or(WindowsHelperExitCode::InvalidArguments)?;
                verify_sha256 = Some(value);
            }
            "--diagnostic-version" => {
                diagnostic_version = true;
            }
            "--validate-request-only" => {
                validate_only = true;
            }
            "--request" => {
                if request_path.is_some() {
                    eprintln!("Błąd: Wielokrotne przekazanie flagi --request jest zabronione");
                    return Err(WindowsHelperExitCode::InvalidArguments);
                }
                let val = match iter.next() {
                    Some(v) if !v.trim().is_empty() => v,
                    _ => {
                        eprintln!("Błąd: Flaga --request wymaga podania lokalnej ścieżki pliku");
                        return Err(WindowsHelperExitCode::InvalidArguments);
                    }
                };

                let path = PathBuf::from(val);
                request_path = Some(path);
            }
            // Bezwzględny zakaz flag pobierania, url, omijania podpisów, eskalacji uprawnień
            "--url" | "--download" | "--manifest-url" | "--skip-signature" | "--skip-hash"
            | "--force" | "--ignore-lock" | "--ignore-health" | "--no-rollback" | "--elevate"
            | "--runas" | "--unsafe" => {
                eprintln!("Błąd krytyczny: Odrzucono zabronioną flagę bezpieczeństwa: '{arg}'");
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
            other => {
                eprintln!("Błąd: Nierozpoznany argument: '{other}'");
                return Err(WindowsHelperExitCode::InvalidArguments);
            }
        }
    }

    // Tryb „poczekaj na zakończenie aplikacji i uruchom instalator”.
    if wait_for_pid.is_some() || run_program.is_some() {
        let (Some(pid), Some(program)) = (wait_for_pid, run_program) else {
            eprintln!("Błąd: --wait-for-pid i --run muszą wystąpić razem");
            return Err(WindowsHelperExitCode::InvalidArguments);
        };
        if request_path.is_some() || validate_only || diagnostic_version {
            eprintln!("Błąd: trybu --wait-for-pid nie można łączyć z aktualizacją");
            return Err(WindowsHelperExitCode::InvalidArguments);
        }
        let (Some(path), Some(size), Some(sha256)) = (verify_path, verify_size, verify_sha256)
        else {
            eprintln!("Błąd: --run wymaga pliku instalatora, jego rozmiaru i sumy SHA-256");
            return Err(WindowsHelperExitCode::InvalidArguments);
        };
        return Ok(HelperCliMode::WaitThenRun {
            pid,
            program,
            args: run_args,
            file: FileToVerify { path, size, sha256 },
        });
    }

    if diagnostic_version {
        return Ok(HelperCliMode::DiagnosticVersion);
    }

    let req_path = match request_path {
        Some(p) => p,
        None => {
            eprintln!("Błąd: Wymagane jest wskazanie pliku żądania przez flagę --request <PATH>");
            return Err(WindowsHelperExitCode::InvalidArguments);
        }
    };

    if validate_only {
        Ok(HelperCliMode::ValidateRequestOnly {
            request_path: req_path,
        })
    } else {
        Ok(HelperCliMode::Execute {
            request_path: req_path,
        })
    }
}

fn main() -> ExitCode {
    let mode =
        match parse_cli_args(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned())) {
            Ok(m) => m,
            Err(code) => return ExitCode::from(code.as_i32() as u8),
        };

    match mode {
        HelperCliMode::DiagnosticVersion => {
            let id = splogbook::core::build_info::BuildIdentity::current();
            println!(
                "splogbook-updater {} (commit: {}, channel: {}, profile: {})",
                id.package_version,
                id.git_commit_short,
                id.channel.as_str(),
                id.profile.as_str()
            );
            ExitCode::SUCCESS
        }
        HelperCliMode::ValidateRequestOnly { request_path } => {
            match WindowsHelperRequest::load_from_path(&request_path) {
                Ok(req) => {
                    println!(
                        "Żądanie pomocnika jest poprawne: attempt_id={}",
                        req.attempt_id
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Błąd walidacji żądania pomocnika: {err}");
                    ExitCode::from(WindowsHelperExitCode::InvalidArguments.as_i32() as u8)
                }
            }
        }
        HelperCliMode::Execute { request_path } => {
            let request = match WindowsHelperRequest::load_from_path(&request_path) {
                Ok(req) => req,
                Err(err) => {
                    eprintln!(
                        "Nie udało się załadować żądania pomocnika z {}: {err}",
                        request_path.display()
                    );
                    return ExitCode::from(WindowsHelperExitCode::InvalidArguments.as_i32() as u8);
                }
            };

            let monitor = SystemProcessMonitor;
            let launcher = SystemCandidateLauncher;
            let mut engine = WindowsHelperEngine::new(&request, &monitor, &launcher);

            let (exit_code, _result) = engine.execute();
            ExitCode::from(exit_code.as_i32() as u8)
        }
        HelperCliMode::WaitThenRun {
            pid,
            program,
            args,
            file,
        } => {
            if !splogbook::cloud::updater::process::wait_for_exit(
                pid,
                std::time::Duration::from_secs(120),
            ) {
                eprintln!(
                    "Proces {pid} nie zakończył się w 120 s; instalator nie został uruchomiony"
                );
                return ExitCode::from(
                    WindowsHelperExitCode::ManualInterventionRequired.as_i32() as u8
                );
            }
            // Czekanie trwa do 120 s: instalator jest sprawdzany jeszcze raz, a otwarty plik
            // dostaje proces instalatora.
            let installer = VerifiedInstaller {
                path: &file.path,
                size: file.size,
                sha256: &file.sha256,
            };
            let opened = match installer.open() {
                Ok(opened) => opened,
                Err(err) => {
                    eprintln!("Instalator nie został uruchomiony: {err}");
                    return ExitCode::from(WindowsHelperExitCode::PlanDigestMismatch.as_i32() as u8);
                }
            };
            let mut cmd = std::process::Command::new(&program);
            cmd.args(&args);
            match spawn_detached_installer(cmd, Some(opened)) {
                Ok(child) => {
                    println!("Uruchomiono instalator po zakończeniu procesu {pid}: PID {child}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Błąd uruchomienia instalatora: {err}");
                    ExitCode::from(WindowsHelperExitCode::ManualInterventionRequired.as_i32() as u8)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parser_accepts_valid_request_arg() {
        let args = vec![
            "splogbook-updater.exe".to_string(),
            "--request".to_string(),
            "C:\\test\\request.json".to_string(),
        ];
        let mode = parse_cli_args(args.into_iter()).unwrap();
        assert_eq!(
            mode,
            HelperCliMode::Execute {
                request_path: PathBuf::from("C:\\test\\request.json")
            }
        );
    }

    #[test]
    fn cli_parser_accepts_validate_request_only() {
        let args = vec![
            "splogbook-updater.exe".to_string(),
            "--validate-request-only".to_string(),
            "--request".to_string(),
            "C:\\test\\request.json".to_string(),
        ];
        let mode = parse_cli_args(args.into_iter()).unwrap();
        assert_eq!(
            mode,
            HelperCliMode::ValidateRequestOnly {
                request_path: PathBuf::from("C:\\test\\request.json")
            }
        );
    }

    #[test]
    fn cli_parser_accepts_diagnostic_version() {
        let args = vec![
            "splogbook-updater.exe".to_string(),
            "--diagnostic-version".to_string(),
        ];
        let mode = parse_cli_args(args.into_iter()).unwrap();
        assert_eq!(mode, HelperCliMode::DiagnosticVersion);
    }

    #[test]
    fn cli_parser_rejects_forbidden_flags() {
        let forbidden = [
            "--url",
            "--download",
            "--manifest-url",
            "--skip-signature",
            "--skip-hash",
            "--force",
            "--ignore-lock",
            "--ignore-health",
            "--no-rollback",
            "--elevate",
            "--runas",
            "--unsafe",
        ];

        for flag in forbidden {
            let args = vec![
                "splogbook-updater.exe".to_string(),
                flag.to_string(),
                "--request".to_string(),
                "C:\\test\\request.json".to_string(),
            ];
            let res = parse_cli_args(args.into_iter());
            assert_eq!(
                res,
                Err(WindowsHelperExitCode::InvalidArguments),
                "Flaga '{flag}' powinna zostać odrzucona"
            );
        }
    }

    #[test]
    fn cli_parser_rejects_missing_request_file() {
        let args = vec!["splogbook-updater.exe".to_string(), "--request".to_string()];
        assert_eq!(
            parse_cli_args(args.into_iter()),
            Err(WindowsHelperExitCode::InvalidArguments)
        );

        let args_empty = vec!["splogbook-updater.exe".to_string()];
        assert_eq!(
            parse_cli_args(args_empty.into_iter()),
            Err(WindowsHelperExitCode::InvalidArguments)
        );
    }

    #[test]
    fn cli_parser_accepts_wait_then_run_with_arguments() {
        let args = vec![
            "splogbook-updater.exe".to_string(),
            "--wait-for-pid".to_string(),
            "4242".to_string(),
            "--run".to_string(),
            "C:\\temp\\setup.exe".to_string(),
            "--arg".to_string(),
            "/SILENT".to_string(),
            "--arg".to_string(),
            "/NORESTART".to_string(),
        ];
        // Bez sumy instalatora pomocnik niczego nie uruchamia.
        assert_eq!(
            parse_cli_args(args.clone().into_iter()),
            Err(WindowsHelperExitCode::InvalidArguments)
        );
        let verified = [
            "--verify-file",
            "s.exe",
            "--verify-size",
            "7",
            "--verify-sha256",
            "ab",
        ];
        let args = args.into_iter().chain(verified.map(String::from));
        assert_eq!(
            parse_cli_args(args),
            Ok(HelperCliMode::WaitThenRun {
                pid: 4242,
                program: PathBuf::from("C:\\temp\\setup.exe"),
                args: vec!["/SILENT".to_string(), "/NORESTART".to_string()],
                file: FileToVerify {
                    path: PathBuf::from("s.exe"),
                    size: 7,
                    sha256: "ab".to_string(),
                },
            })
        );
    }

    #[test]
    fn cli_parser_rejects_incomplete_wait_then_run() {
        let only_pid = vec![
            "splogbook-updater.exe".to_string(),
            "--wait-for-pid".to_string(),
            "4242".to_string(),
        ];
        assert_eq!(
            parse_cli_args(only_pid.into_iter()),
            Err(WindowsHelperExitCode::InvalidArguments)
        );

        let mixed = vec![
            "splogbook-updater.exe".to_string(),
            "--wait-for-pid".to_string(),
            "4242".to_string(),
            "--run".to_string(),
            "setup.exe".to_string(),
            "--request".to_string(),
            "request.json".to_string(),
        ];
        assert_eq!(
            parse_cli_args(mixed.into_iter()),
            Err(WindowsHelperExitCode::InvalidArguments)
        );
    }
}
