<#
.SYNOPSIS
    Skrypt budowy instalatora SPLogbook Windows System Setup (MSI / WiX Toolset 7.0.1).
    Kontrakt: ADR-11 (przypięty WiX Toolset SDK 7.0.1)

.DESCRIPTION
    Skrypt dziala w trybie fail-closed, weryfikuje czystosc srodowiska, kompiluje
    binaria release Rust (SPLogbook.exe, splogbook-updater.exe), przygotowuje
    izolowany staging allowlisty, generuje marker .splogbook-msi-marker i uruchamia
    zatwierdzony kompilator WiX Toolset 7.0.1 / MSBuild bez podpisu (unsigned test artifact).
#>

[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [string]$Version = "",
    [switch]$SkipCargoBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

Write-Host "=================================================================="
Write-Host "SPLogbook Windows System Setup MSI Build Engine (M3-E)"
Write-Host "Data: 2026-11-08"
Write-Host "WiX Toolset SDK: 7.0.1 (ADR-11)"
Write-Host "=================================================================="

$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
Set-Location $repoRoot

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repoRoot "dist"
} elseif (-not [System.IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir = Join-Path $repoRoot $OutputDir
}

# 1. Weryfikacja zatwierdzonego silnika budowania MSBuild 2022 (vswhere + fallback VS 2022)
$approvedMsbuildPath = $null
$vswherePath = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswherePath)) {
    $vswhereCmd = Get-Command vswhere.exe -ErrorAction SilentlyContinue
    if ($vswhereCmd) {
        $vswherePath = $vswhereCmd.Source
    }
}
if ($vswherePath -and (Test-Path $vswherePath)) {
    $foundPaths = & $vswherePath -latest -products * -requires Microsoft.Component.MSBuild -find "MSBuild\**\Bin\MSBuild.exe" 2>$null
    if ($foundPaths) {
        $approvedMsbuildPath = ($foundPaths | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1)
    }
}
if (-not $approvedMsbuildPath) {
    $candidateMsbuildPaths = @(
        "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files\Microsoft Visual Studio\2022\Professional\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files\Microsoft Visual Studio\2022\Community\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files\Microsoft Visual Studio\2022\BuildTools\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\Enterprise\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\Professional\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\Community\MSBuild\Current\Bin\MSBuild.exe",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\MSBuild\Current\Bin\MSBuild.exe"
    )
    foreach ($candidate in $candidateMsbuildPaths) {
        if (Test-Path $candidate) {
            $approvedMsbuildPath = $candidate
            break
        }
    }
}
if (-not $approvedMsbuildPath) {
    $msbuildCmd = Get-Command msbuild.exe -ErrorAction SilentlyContinue
    if ($msbuildCmd -and (Test-Path $msbuildCmd.Source)) {
        $approvedMsbuildPath = $msbuildCmd.Source
    }
}
if (-not $approvedMsbuildPath -or -not (Test-Path $approvedMsbuildPath)) {
    throw "BLOKER: Zatwierdzony kompilator MSBuild nie zostal odnaleziony (vswhere.exe oraz standardowe sciezki VS 2022 Enterprise/Professional/Community/BuildTools)."
}
Write-Host "[OK] MSBuild 2022 zweryfikowany: $approvedMsbuildPath"

# 2. Weryfikacja EULA WiX 7
$wixEulaFile = Join-Path $env:USERPROFILE ".wix\wix7-osmf-eula.txt"
if (-not (Test-Path $wixEulaFile)) {
    Write-Host "Inicjalizacja akceptacji EULA WiX 7..."
    $localWix = Join-Path $env:USERPROFILE ".nuget\packages\wixtoolset.sdk\7.0.1\tools\net472\x86\wix.exe"
    if (Test-Path $localWix) {
        & $localWix eula accept wix7
        if ($LASTEXITCODE -ne 0) {
            throw "BLOKER: Nie udalo sie zaakceptowac licencji EULA WiX 7 przez $localWix (kod $LASTEXITCODE)"
        }
        Write-Host "[OK] EULA WiX 7 zaakceptowana ($wixEulaFile)"
    } else {
        Write-Host "[INFO] Brak pliku $wixEulaFile przed restore; akceptacja EULA WiX 7 zostanie wykonana przez cel MSBuild AcceptEula tuz przed kompilacja."
    }
} else {
    Write-Host "[OK] EULA WiX 7 zweryfikowana ($wixEulaFile)"
}

# 3. Weryfikacja wersji w Cargo.toml
$metadataRaw = cargo metadata --no-deps --format-version 1
$metadata = $metadataRaw | ConvertFrom-Json
$pkg = $metadata.packages | Where-Object { $_.name -eq "splogbook" }
if (-not $pkg) {
    throw "BLOKER: Nie odnaleziono pakietu splogbook w cargo metadata"
}

$displayVersion = if ([string]::IsNullOrWhiteSpace($Version)) {
    [string]$pkg.version
} else {
    $Version.Trim()
}
if ($displayVersion -notmatch '^(?<major>\d+)\.(?<minor>\d+)\.(?<patch>\d+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$') {
    throw "BLOKER: Nieprawidlowy format wersji SemVer: '$displayVersion'"
}
if (-not [string]::IsNullOrWhiteSpace($Version) -and $pkg.version -ne $displayVersion) {
    throw "BLOKER: Niezgodna wersja pakietu w Cargo.toml. Przekazano '$displayVersion', wykryto: '$($pkg.version)'"
}
$majorNum = [int]$Matches['major']
$minorNum = [int]$Matches['minor']
$patchNum = [int]$Matches['patch']
if ($majorNum -gt 255 -or $minorNum -gt 255 -or $patchNum -gt 65535) {
    throw "BLOKER: Wersja '$displayVersion' przekracza limity Windows Installer ProductVersion (max 255.255.65535)"
}
$msiProductVersion = "$majorNum.$minorNum.$patchNum" # Format major.minor.build dla Windows Installer
Write-Host "[OK] Wersja SemVer: $displayVersion, Wersja MSI ProductVersion: $msiProductVersion"

# 4. Pobranie commita Git
$gitCommit = (git rev-parse HEAD).Trim()
if ($gitCommit.Length -ne 40) {
    throw "BLOKER: Niepoprawny hash commita Git: $gitCommit"
}
Write-Host "[OK] Commit wydania: $gitCommit"

# 5. Budowa binariow w profilu release (chyba ze pominieto)
$mainBin = Join-Path $repoRoot "target\release\SPLogbook.exe"
$updaterBin = Join-Path $repoRoot "target\release\splogbook-updater.exe"

if (-not $SkipCargoBuild) {
    Write-Host "Kompilacja binariow release (SPLogbook, splogbook-updater)..."
    cargo build --release --bin SPLogbook
    if ($LASTEXITCODE -ne 0) {
        throw "BLOKER: Blad kompilacji SPLogbook.exe"
    }

    cargo build --release --bin splogbook-updater
    if ($LASTEXITCODE -ne 0) {
        throw "BLOKER: Blad kompilacji splogbook-updater.exe"
    }
}

if (-not (Test-Path $mainBin)) {
    throw "BLOKER: Brak pliku binarnego $mainBin"
}
if (-not (Test-Path $updaterBin)) {
    throw "BLOKER: Brak pliku binarnego $updaterBin"
}
Write-Host "[OK] Binaria release gotowe."

# 6. Przygotowanie izolowanego katalogu stagingu allowlisty
$stagingDir = Join-Path ([System.IO.Path]::GetTempPath()) "SPLogbook_MSI_Staging_$([System.Guid]::NewGuid().ToString())"
New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null
Write-Host "Przygotowanie stagingu: $stagingDir"

try {
    # 6.1 Kopiowanie binariow
    Copy-Item -Path $mainBin -Destination (Join-Path $stagingDir "SPLogbook.exe") -Force
    Copy-Item -Path $updaterBin -Destination (Join-Path $stagingDir "splogbook-updater.exe") -Force

    # 6.2 Generowanie kanonicznego markera MSI
    $markerContent = @{
        marker_version     = "1.0"
        installation_type  = "WindowsMsi"
        management_mode    = "SystemManaged"
        package_version    = $displayVersion
        upgrade_code       = "{B7D14532-6A10-4F8A-9A4B-3DE189E502B0}"
        product_code       = "*"
        installation_scope = "PerMachine"
        installation_root  = "C:\Program Files\SPLogbook"
        build_commit       = $gitCommit
        installer_engine   = "WindowsInstallerWiX"
    } | ConvertTo-Json -Compress

    # UTF-8 bez BOM (Windows PowerShell 5.1 -Encoding UTF8 dopisuje BOM, którego serde_json nie akceptuje).
    [System.IO.File]::WriteAllText((Join-Path $stagingDir ".splogbook-msi-marker"), $markerContent, (New-Object System.Text.UTF8Encoding($false)))

    # 6.3 Kopiowanie assets
    $destAssets = Join-Path $stagingDir "assets"
    New-Item -ItemType Directory -Path $destAssets -Force | Out-Null
    foreach ($assetName in @("icon.ico", "icon.png", "icon.rgba")) {
        $srcAsset = Join-Path $repoRoot "assets\$assetName"
        if (Test-Path $srcAsset) {
            Copy-Item -Path $srcAsset -Destination (Join-Path $destAssets $assetName) -Force
        } else {
            throw "BLOKER: Brak wymaganego pliku zasobow: $srcAsset"
        }
    }

    # 6.4 Kopiowanie locales
    $destLocales = Join-Path $stagingDir "locales"
    New-Item -ItemType Directory -Path $destLocales -Force | Out-Null
    $srcLocales = Join-Path $repoRoot "locales"
    Get-ChildItem -Path $srcLocales -Filter "*.json" -File | ForEach-Object {
        Copy-Item -Path $_.FullName -Destination (Join-Path $destLocales $_.Name) -Force
    }

    $srcManual = Join-Path $srcLocales "manual"
    if (Test-Path $srcManual) {
        $destManual = Join-Path $destLocales "manual"
        New-Item -ItemType Directory -Path $destManual -Force | Out-Null
        Get-ChildItem -Path $srcManual -Filter "*.json" -File | ForEach-Object {
            Copy-Item -Path $_.FullName -Destination (Join-Path $destManual $_.Name) -Force
        }
    }

    # 6.5 Brak bundlowanych baz referencyjnych (R1C/F-09 — dane użytkownika w %APPDATA%\SPLogbook)

    # 7. Weryfikacja braku zakazanych plikow w stagingu
    $forbiddenFiles = Get-ChildItem -Path $stagingDir -Recurse -File | Where-Object {
        $_.Name -match '\.(key|pem|p12|pfx|pdb|log|env)$' -or
        $_.Name -eq "default_log.db" -or
        $_.Name -eq "station_config.json" -or
        $_.FullName -match '\\\.git\\'
    }
    if ($forbiddenFiles) {
        throw "BLOKER: W stagingu wykryto zabronione pliki: $($forbiddenFiles.FullName -join ', ')"
    }

    # D-35 (STAGE-V141 #7): instalator zawiera wylacznie binarki SPLogbooka - zadnej
    # biblioteki ani obcego programu (wyjatek Hamlib dotyczy tylko Portable ZIP).
    $foreignBinaries = Get-ChildItem -Path $stagingDir -Recurse -File | Where-Object {
        $_.Name -match '\.(dll|so|dylib|ocx|sys)$' -or
        ($_.Name -match '\.exe$' -and $_.Name -notin @('SPLogbook.exe', 'splogbook-updater.exe'))
    }
    if ($foreignBinaries) {
        throw "BLOKER: D-35 - instalator nie moze zawierac bibliotek ani obcych programow: $($foreignBinaries.FullName -join ', ')"
    }
    Write-Host "[OK] Staging zweryfikowany pomyslnie (brak zakazanych plikow)."

    # 8. Uruchomienie kompilacji WiX Toolset przez MSBuild
    $wixProj = Join-Path $repoRoot "installer\windows\msi\SPLogbook.wixproj"
    if (-not (Test-Path $wixProj)) {
        throw "BLOKER: Brak pliku projektu WiX: $wixProj"
    }

    # WiX 7: -p:AcceptEula=true nie wystarcza (wix.exe zglasza WIX7015 bez pliku akceptacji).
    # Na swiezym runnerze akceptacja jest wykonywana przez cel MSBuild AcceptEula (wix eula accept wix7).
    if (-not (Test-Path $wixEulaFile)) {
        Write-Host "Akceptacja EULA OSMF WiX 7 przez MSBuild (-t:AcceptEula -p:EulaId=wix7)..."
        $eulaArgs = @("-restore", $wixProj, "-t:AcceptEula", "-p:EulaId=wix7", "-nologo", "-v:minimal")
        # Operator & przekazuje kazdy argument osobno, wiec sciezka moze miec spacje.
        & $approvedMsbuildPath @eulaArgs | Out-Host
        if ($LASTEXITCODE -ne 0) {
            throw "BLOKER: Nie udalo sie zaakceptowac EULA WiX 7 przez cel MSBuild AcceptEula (kod $LASTEXITCODE)"
        }
        if (-not (Test-Path $wixEulaFile)) {
            throw "BLOKER: Po akceptacji brak pliku EULA WiX 7: $wixEulaFile"
        }
        Write-Host "[OK] EULA WiX 7 zaakceptowana ($wixEulaFile)"
    }

    New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
    $outputMsiName = "SPLogbook-Windows-x64-MSI-$displayVersion.msi"
    $outputMsiPath = Join-Path $OutputDir $outputMsiName

    Write-Host "Kompilacja i walidacja pakietu MSI przy uzyciu WiX SDK 7.0.1..."
    $buildLog = Join-Path $OutputDir "wix_msi_build.log"

    $msbuildArgs = @(
        "-restore",
        $wixProj,
        "-p:Configuration=Release",
        "-p:Platform=x64",
        "-p:Platforms=x64",
        "-p:InstallerPlatform=x64",
        "-p:OutputName=$("SPLogbook-Windows-x64-MSI-" + $displayVersion)",
        "-p:StagingDir=$stagingDir",
        "-p:MsiProductVersion=$msiProductVersion",
        "-p:DisplayVersion=$displayVersion",
        "-p:BuildCommit=$gitCommit",
        "-p:AcceptEula=true",
        "-p:OutputPath=$OutputDir/",
        "-v:normal",
        "-fl",
        "-flp:logfile=$buildLog;verbosity=detailed"
    )

    # Out-Host: wynik MSBuild nie moze trafic do wartosci zwracanej przez skrypt.
    & $approvedMsbuildPath @msbuildArgs | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "BLOKER: Kompilacja MSI zakonczona kodem bledu $LASTEXITCODE. Zobacz log: $buildLog"
    }

    if (-not (Test-Path $outputMsiPath)) {
        # Sprawdz czy plik trafil do bin/x64/Release
        $altMsi = Join-Path $repoRoot "installer\windows\msi\bin\x64\Release\$outputMsiName"
        if (Test-Path $altMsi) {
            Copy-Item -Path $altMsi -Destination $outputMsiPath -Force
        } else {
            throw "BLOKER: Brak wygenerowanego pliku MSI: $outputMsiPath"
        }
    }

    # 9. Weryfikacja rozmiaru i SHA-256
    $fileItem = Get-Item $outputMsiPath
    $fileHash = (Get-FileHash -Path $outputMsiPath -Algorithm SHA256).Hash
    Write-Host "=================================================================="
    Write-Host "SUKCES BUDOWY PAKIETU WINDOWS MSI"
    Write-Host "Plik: $($fileItem.FullName)"
    Write-Host "Rozmiar: $($fileItem.Length) bajtow"
    Write-Host "SHA-256: $fileHash"
    Write-Host "Podpis: UNSIGNED TEST ARTIFACT (zgodnie z polityka braku publikacji)"
    Write-Host "=================================================================="

    return @{
        MsiPath = $outputMsiPath
        Size    = $fileItem.Length
        Sha256  = $fileHash
        Version = $displayVersion
    }
}
finally {
    if (Test-Path $stagingDir) {
        Remove-Item -Path $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
