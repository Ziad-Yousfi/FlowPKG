# Build FlowPKG on Windows.
# Uses the default MSVC toolchain when the Visual Studio C++ workload is
# installed. Otherwise it falls back to a portable MinGW-w64 (x86_64)
# toolchain, downloaded once into %LOCALAPPDATA%\flowpkg-tools.
#
# Usage:
#   .\build.ps1                  # cargo build --release
#   .\build.ps1 run              # build release, then launch the app
#   .\build.ps1 run game.pkg     # build release, then launch the app with a file
#   .\build.ps1 <cargo args>     # any cargo arguments

$ErrorActionPreference = "Stop"
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }

$W64Version = "2.12.1"
$W64Url = "https://github.com/skeeto/w64devkit/releases/download/v$W64Version/w64devkit-x64-$W64Version.7z.exe"
$ToolsDir = Join-Path $env:LOCALAPPDATA "flowpkg-tools"
$W64Dir = Join-Path $ToolsDir "w64devkit"
$W64Bin = Join-Path $W64Dir "bin"

function Ensure-W64Devkit {
    if (Test-Path (Join-Path $W64Bin "x86_64-w64-mingw32-gcc.exe")) {
        return
    }

    Write-Host "[INFO] MinGW-w64 portable not found. Downloading w64devkit $W64Version..."
    New-Item -ItemType Directory -Force -Path $ToolsDir | Out-Null

    $sfx = Join-Path $ToolsDir "w64devkit-$W64Version.7z.exe"
    if (-not (Test-Path $sfx)) {
        Invoke-WebRequest -Uri $W64Url -OutFile $sfx
    }

    Write-Host "[INFO] Extracting w64devkit..."
    $proc = Start-Process -FilePath $sfx -ArgumentList "-y", "-o$ToolsDir" -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0) {
        throw "w64devkit extraction failed (exit code $($proc.ExitCode))."
    }
    Remove-Item -Force $sfx -ErrorAction SilentlyContinue

    if (-not (Test-Path (Join-Path $W64Bin "x86_64-w64-mingw32-gcc.exe"))) {
        throw "w64devkit extraction did not create $W64Bin."
    }
}

function Ensure-LibgccEh {
    # Rust's windows-gnu target links with -lgcc_eh. Recent w64devkit builds
    # ship only libgcc.a, so provide libgcc_eh.a as a copy when it is missing.
    $gccLibRoot = Join-Path $W64Dir "lib\gcc\x86_64-w64-mingw32"
    if (Test-Path $gccLibRoot) {
        Get-ChildItem -Path $gccLibRoot -Directory | ForEach-Object {
            $libgcc = Join-Path $_.FullName "libgcc.a"
            $libgccEh = Join-Path $_.FullName "libgcc_eh.a"
            if ((Test-Path $libgcc) -and -not (Test-Path $libgccEh)) {
                Copy-Item $libgcc $libgccEh
            }
        }
    }
}

function Ensure-GnuToolchain {
    $installed = (& rustup toolchain list 2>$null) -join "`n"
    if ($installed -notmatch "stable-x86_64-pc-windows-gnu") {
        Write-Host "[INFO] Installing Rust toolchain stable-x86_64-pc-windows-gnu..."
        & rustup toolchain install stable-x86_64-pc-windows-gnu
        if ($LASTEXITCODE -ne 0) {
            throw "rustup toolchain install failed."
        }
    }
}

function Test-MsvcAvailable {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (-not (Test-Path $vswhere)) { return $false }
    $found = & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
    return [bool]$found
}

$toolchain = $null
if (Test-MsvcAvailable) {
    Write-Host "[INFO] Using MSVC toolchain (default)."
} else {
    Ensure-W64Devkit
    Ensure-LibgccEh
    Ensure-GnuToolchain
    $env:PATH = "$W64Bin;$env:PATH"
    $toolchain = "+stable-x86_64-pc-windows-gnu"
}

if ($args.Count -eq 0) {
    $cargoArgs = @("build", "--release")
} elseif ($args[0] -eq "run") {
    $runApp = $true
    $appArgs = @($args | Select-Object -Skip 1)
    $cargoArgs = @("build", "--release")
} else {
    $cargoArgs = $args
}

if ($toolchain) {
    Write-Host "[INFO] Running: cargo $toolchain $($cargoArgs -join ' ')"
    & cargo $toolchain @cargoArgs
} else {
    Write-Host "[INFO] Running: cargo $($cargoArgs -join ' ')"
    & cargo @cargoArgs
}
$rc = $LASTEXITCODE
if ($rc -ne 0) {
    exit $rc
}

if ($runApp) {
    $exe = Join-Path $PSScriptRoot "target\release\flowpkg.exe"
    Write-Host "[INFO] Launching $exe"
    if ($appArgs.Count -gt 0) {
        Start-Process -FilePath $exe -ArgumentList $appArgs -WorkingDirectory $PSScriptRoot
    } else {
        Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot
    }
}
exit $rc
