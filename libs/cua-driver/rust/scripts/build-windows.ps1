# build-windows.ps1 -- prerequisite check + release build for cua-driver on Windows.
#
# Usage (from anywhere):
#   powershell -NoProfile -ExecutionPolicy Bypass -File libs\cua-driver\rust\scripts\build-windows.ps1
#
# What it does:
#   1. Verifies the rustup toolchain the repo pins (rust-toolchain.toml), the
#      MSVC build tools, and the Spectre-mitigated runtime libraries the
#      "msvc_spectre_libs" crate's build script probes for -- each with an
#      actionable fix-it message when missing.
#   2. Builds: cargo build --release -p cua-driver --locked
#   3. Prints the output exe path and its --version.
#
# Exit codes: 0 success, 1 prerequisite missing (message printed), 2 build failed.
#
# NOTE: keep this file pure ASCII. Windows PowerShell 5.1 reads .ps1 files
# without a BOM as the system ANSI codepage, and UTF-8 em-dashes/box characters
# decode into bytes it tokenizes as smart quotes, corrupting the parse.

$ErrorActionPreference = "Stop"

$rustRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
# scripts\ -> rust\ ; the workspace root is the folder holding Cargo.toml.
if (-not (Test-Path (Join-Path $rustRoot "Cargo.toml"))) {
    # One level up in case the script was copied elsewhere.
    $rustRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
}
Write-Host "== cua-driver Windows release build =="
Write-Host "workspace: $rustRoot"

$failed = $false

# -- 1. Rust toolchain -------------------------------------------------------
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (-not ($env:Path -split ";" | Where-Object { $_ -eq $cargoBin })) {
    $env:Path += ";$cargoBin"
}

$cargo = Get-Command cargo.exe -ErrorAction SilentlyContinue
if (-not $cargo) {
    Write-Host "[FAIL] cargo.exe not found on PATH or in $cargoBin."
    Write-Host "       Install rustup from https://rustup.rs then re-run this script."
    $failed = $true
} else {
    # Read the pinned channel from rust-toolchain.toml.
    $toolchainFile = Join-Path $rustRoot "rust-toolchain.toml"
    $pinned = $null
    if (Test-Path $toolchainFile) {
        $match = Select-String -Path $toolchainFile -Pattern 'channel\s*=\s*"([^"]+)"'
        if ($match) { $pinned = $match.Matches[0].Groups[1].Value }
    }
    if ($pinned) {
        $installed = & rustup toolchain list 2>$null
        if ($installed -notmatch [regex]::Escape($pinned)) {
            Write-Host "[FAIL] rust-toolchain.toml pins channel $pinned, which is not installed."
            Write-Host "       Fix: rustup toolchain install $pinned --profile minimal --component rustfmt"
            $failed = $true
        } else {
            Write-Host "[ok]   rustup toolchain $pinned installed"
        }
    } else {
        Write-Host "[warn] could not parse a pinned channel from rust-toolchain.toml; skipping check"
    }
}

# -- 2. MSVC build tools ------------------------------------------------------
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vcToolsDir = $null
$vsPath = $null
if (-not (Test-Path $vswhere)) {
    Write-Host "[FAIL] vswhere.exe not found -- no Visual Studio Installer present."
    Write-Host '       Fix: winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"'
    $failed = $true
} else {
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
    if (-not $vsPath) {
        Write-Host "[FAIL] no Visual Studio installation with the C++ x64 build tools workload."
        Write-Host "       Fix: add workload Microsoft.VisualStudio.Workload.VCTools in the VS Installer,"
        Write-Host '       or: winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"'
        $failed = $true
    } else {
        $msvcRoot = Join-Path $vsPath "VC\Tools\MSVC"
        $versions = Get-ChildItem $msvcRoot -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending
        if (-not $versions) {
            Write-Host "[FAIL] $msvcRoot has no MSVC toolset directories."
            $failed = $true
        } else {
            $vcToolsDir = $versions[0].FullName
            Write-Host "[ok]   MSVC toolset $($versions[0].Name) at $vsPath"
        }
    }
}

# -- 3. Spectre-mitigated libraries -------------------------------------------
# The msvc_spectre_libs crate (a transitive dependency) probes for these in
# its build script and panics when they are absent.
if ($vcToolsDir) {
    $spectreLib = Join-Path $vcToolsDir "lib\spectre\x64\libcmt.lib"
    if (-not (Test-Path $spectreLib)) {
        Write-Host "[FAIL] Spectre-mitigated x64 runtime libs missing ($spectreLib)."
        Write-Host "       Fix: open Visual Studio Installer -> Modify -> Individual components,"
        Write-Host "       add 'MSVC v143 - VS 2022 C++ x64/x86 Spectre-mitigated libs (Latest)',"
        Write-Host "       or from an elevated prompt:"
        Write-Host "       & `"${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\setup.exe`" modify --installPath `"$vsPath`" --add Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre --quiet --wait"
        $failed = $true
    } else {
        Write-Host "[ok]   Spectre-mitigated x64 libs present"
    }
}

if ($failed) {
    Write-Host ""
    Write-Host "Prerequisites missing; fix the items above and re-run."
    exit 1
}

# -- 4. Build -----------------------------------------------------------------
Write-Host ""
Write-Host "== cargo build --release -p cua-driver --locked =="
Push-Location $rustRoot
try {
    & cargo build --release -p cua-driver --locked
    if ($LASTEXITCODE -ne 0) {
        Write-Host ""
        Write-Host "[FAIL] cargo build exited with $LASTEXITCODE"
        exit 2
    }
} finally {
    Pop-Location
}

# -- 5. Result ----------------------------------------------------------------
$exe = Join-Path $rustRoot "target\release\cua-driver.exe"
if (-not (Test-Path $exe)) {
    Write-Host "[FAIL] build succeeded but $exe is missing"
    exit 2
}
Write-Host ""
Write-Host "[ok]   built: $exe"
& $exe --version
if ($LASTEXITCODE -ne 0) {
    Write-Host "[warn] the binary built but --version exited with $LASTEXITCODE"
    exit 2
}
exit 0
