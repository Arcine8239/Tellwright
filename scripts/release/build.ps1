<#
.SYNOPSIS
Builds the installer on a GitHub Actions runner (docs/oss/installer.yml). Not for your own PC: use
scripts/setup.ps1 there.
.DESCRIPTION
Fetches the two libraries the build packs, hash-checked, lays out llama.cpp and Microsoft's C++ runtime for the
installer, builds, and leaves in -Out the installer, its SHA-256 and its unpacked files.
-Old builds an earlier version, for the upgrade test: nothing extra is packed.
#>
param(
    [Parameter(Mandatory)][string]$Out,
    # The checkout to build; this one by default.
    [string]$Source = (Join-Path $PSScriptRoot '..\..'),
    [switch]$Old
)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'build.ps1 runs on a GitHub Actions runner only' }

$root = (Resolve-Path -LiteralPath $Source).Path
$models = Join-Path $env:RUNNER_TEMP 'models'
$env:WHISPER_MODELS = $models

# fetch-models.ps1's own checks (hosts, redirects, size, SHA-256) with a plain download in place of
# BITS, which needs a signed-in user that a runner does not have.
$want = 'sherpa-onnx-lib-v2.0.3', 'llama-cpp-vulkan'
. (Join-Path $root 'app\ai\scripts\fetch-models.ps1') -Only $want -Dest $models
function Invoke-Download([string]$Url, [string]$Part, [string]$Name) {
    Assert-DownloadRoute $Url
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $Url -OutFile $Part -UseBasicParsing
}
Invoke-FetchModels

# What tauri.release.conf.json packs: llama\ with its own copy of the runtime, and the runtime beside the app.
$tauri = 'run', 'tauri', 'build'
if (-not $Old) {
    $shipped = Join-Path $root 'app\core\shipped'
    if (Test-Path -LiteralPath $shipped) { Remove-Item -LiteralPath $shipped -Recurse -Force }
    $llama = Join-Path $shipped 'llama'
    $vc = Join-Path $shipped 'vc'
    New-Item -ItemType Directory -Force $llama, $vc | Out-Null
    Get-ChildItem -LiteralPath (Join-Path $models 'llama-cpp-vulkan') -File |
        Where-Object { $_.Name -eq 'llama-server.exe' -or $_.Extension -eq '.dll' -or $_.Name -like 'LICENSE*' } |
        ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $llama }

    $vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
    $redist = Get-ChildItem -LiteralPath (Join-Path $vs 'VC\Redist\MSVC') -Directory |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+$' } | Sort-Object { [version]$_.Name } | Select-Object -Last 1
    # The folders first: Windows PowerShell 5.1 applies -Filter to the folder names a wildcard -Path matched.
    $runtime = @(Get-Item -Path (Join-Path $redist.FullName 'x64\Microsoft.VC*.CRT'), (Join-Path $redist.FullName 'x64\Microsoft.VC*.OpenMP') |
        Get-ChildItem -File -Filter '*.dll')
    foreach ($need in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
        if ($runtime.Name -notcontains $need) { throw "$need is not under $($redist.FullName)" }
    }
    $runtime | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $llama; Copy-Item -LiteralPath $_.FullName -Destination $vc }

    $env:TELLWRIGHT_PACK_NODE = '1'
    $tauri += '--', '--config', 'tauri.release.conf.json'
}

$env:SHERPA_ONNX_LIB_DIR = Join-Path $models 'sherpa-onnx-lib-v2.0.3\sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-lib\lib'
# The runner's folders hold nobody's name; the paths are still cut out of the program.
$env:RUSTC_WRAPPER = ''
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$env:USERPROFILE=home"
    "--remap-path-prefix=$root=src"
    '-Clink-arg=/PDBALTPATH:%_PDB%'
) -join [char]0x1f

function Invoke-Npm([string[]]$Arguments) {
    & npm.cmd @Arguments
    if ($LASTEXITCODE -ne 0) { throw "npm $($Arguments -join ' ') failed" }
}
Set-Location -LiteralPath $root
Invoke-Npm '--prefix', 'app/ui', 'ci'
Invoke-Npm '--prefix', 'app/ai/agent', 'ci'
Invoke-Npm (@('--prefix', 'app/ui') + $tauri)

$setup = @(Get-ChildItem -Path (Join-Path $root 'target\release\bundle\nsis') -Filter '*-setup.exe')
if ($setup.Count -ne 1) { throw "expected one installer, found $($setup.Count)" }
New-Item -ItemType Directory -Path $Out -Force | Out-Null
Copy-Item -LiteralPath $setup[0].FullName -Destination $Out
$file = Join-Path $Out $setup[0].Name
"$((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash)  $($setup[0].Name)" | Set-Content -Path (Join-Path $Out 'SHA256.txt') -Encoding ascii
& 7z.exe x $file "-o$(Join-Path $Out 'unpacked')" -y | Out-Null
if ($LASTEXITCODE -ne 0) { throw '7z could not unpack the installer' }
