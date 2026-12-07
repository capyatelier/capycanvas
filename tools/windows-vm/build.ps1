param(
    [ValidateSet('dev','dev-perf','release')][string]$RustProfile = 'release',
    [ValidateSet('native','x64','arm64')][string]$Architecture = 'native',
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$PackagesDirectory,
    [switch]$ReleaseIdentity,
    [switch]$SkipRestore
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
. (Join-Path $PSScriptRoot 'WindowsArchitecture.ps1')
$build = Resolve-WindowsArchitecture $Architecture
if (!$PackagesDirectory) { $PackagesDirectory = Join-Path $repo 'artifacts/windows/packages' }
$config = Join-Path $repo 'apps/layer-windows-gpu/packaging/packages.config'
Enter-WindowsDeveloperShell $build | Out-Null
if (!$SkipRestore) {
    $nuget = Get-Command nuget -ErrorAction SilentlyContinue
    $nugetPath = if ($nuget) { $nuget.Source } else { Join-Path $env:USERPROFILE '.local/tools/nuget/nuget.exe' }
    if (!(Test-Path -LiteralPath $nugetPath)) { throw 'nuget.exe is required; install the official CLI under ~/.local/tools/nuget or on PATH.' }
    & $nugetPath restore $config -PackagesDirectory $PackagesDirectory -NonInteractive
    if ($LASTEXITCODE -ne 0) { throw 'NuGet restore failed.' }
}
Push-Location $repo
try {
    $features = if ($ReleaseIdentity) { @('--features', 'layer-windows-gpu/release-identity') } else { @() }
    & cargo build --locked --profile $RustProfile --target $build.target -p layer-windows-gpu -p layer-windows-common --bins @features
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
    $metadata = & cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve the Cargo target directory.' }
    $profileDirectory = if ($RustProfile -eq 'dev') { 'debug' } else { $RustProfile }
    $rust = Join-Path $metadata.target_directory "$($build.target)/$profileDirectory"
    [IO.Directory]::CreateDirectory($OutputDirectory) | Out-Null
    Copy-Item -LiteralPath (Join-Path $rust 'layer-windows-gpu.exe') -Destination (Join-Path $OutputDirectory 'CapyCanvas.exe') -Force
    Copy-Item -LiteralPath (Join-Path $rust 'capy-photo-reader.exe') -Destination $OutputDirectory -Force
    $dxc = @(([xml](Get-Content -LiteralPath $config -Raw)).packages.package | Where-Object id -eq 'Microsoft.Direct3D.DXC')[0]
    Copy-Item -LiteralPath (Join-Path $PackagesDirectory "$($dxc.id).$($dxc.version)/build/native/bin/$($build.architecture)/dxcompiler.dll") -Destination $OutputDirectory -Force
    Assert-WindowsBinaryArchitecture $OutputDirectory $build.architecture
    Join-Path $OutputDirectory 'CapyCanvas.exe'
} finally { Pop-Location }
