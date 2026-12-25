<#
.SYNOPSIS
Builds the app and opens the folder with its installer: step 4 of the README in one go.
.DESCRIPTION
First checks that everything needed is there and says plainly what is missing. It installs nothing on
the PC and changes no Windows setting.
.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/setup.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/setup.ps1 -CheckOnly
#>
param(
    # Only check what is there; build nothing.
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$missing = @()

$again = 'install it (README, step 1), then close PowerShell and open it again.'
if (-not (Get-Command node -ErrorAction SilentlyContinue) -or -not (Get-Command npm.cmd -ErrorAction SilentlyContinue)) {
    $missing += "Node.js: $again"
}
elseif ([version]((node --version) -replace '^v|-.*$') -lt [version]'22.18') {
    $missing += "Node.js 22.18 or newer (this one is older): $again"
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { $missing += "Rust: $again" }

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = $null
if (Test-Path $vswhere) {
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $vs) { $missing += "Visual Studio Build Tools with the C++ part: $again" }

$models = if ($env:WHISPER_MODELS) { $env:WHISPER_MODELS } else { Join-Path $env:USERPROFILE 'Whisper-models' }
$lib = Join-Path $models 'sherpa-onnx-lib-v2.0.3\sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-lib\lib'
if (-not (Test-Path (Join-Path $lib 'sherpa-onnx-c-api.lib'))) {
    $missing += 'The models (README, step 3): powershell -NoProfile -ExecutionPolicy Bypass -File app/ai/scripts/fetch-models.ps1 (everything), or add -Set Speech for the speech models only'
}

if ($missing) {
    Write-Host 'Not ready. Missing:'
    $missing | ForEach-Object { Write-Host "  - $_" }
    exit 1
}
if ($CheckOnly) { Write-Host 'Everything needed is here.'; exit 0 }

Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
$env:SHERPA_ONNX_LIB_DIR = $lib
Set-Location $root

function Invoke-Npm([string]$What, [string[]]$Arguments) {
    Write-Host "== $What"
    & npm.cmd @Arguments
    if ($LASTEXITCODE -ne 0) {
        Write-Host "Failed: $What. Read the lines above, then see 'Common problems' in the README."
        exit 1
    }
}
Invoke-Npm 'Fetching what the screens need' @('--prefix', 'app/ui', 'ci')
Invoke-Npm 'Fetching what the agent needs' @('--prefix', 'app/ai/agent', 'ci')
Invoke-Npm 'Building. The first time takes a long while' @('--prefix', 'app/ui', 'run', 'tauri', 'build')

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$out = Join-Path $target 'release\bundle\nsis'
Write-Host "Done. The installer is the file ending in _x64-setup.exe in $out"
explorer.exe $out
