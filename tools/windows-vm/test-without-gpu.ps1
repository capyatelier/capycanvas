param([ValidateSet('Debug','Release')][string]$Configuration = 'Release')
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
. (Join-Path $PSScriptRoot 'WindowsArchitecture.ps1')
. (Join-Path $PSScriptRoot 'CapyEnvironment.ps1')
$build = Resolve-WindowsArchitecture 'native'
$rustProfile = if ($Configuration -eq 'Release') { 'release' } else { 'dev' }
& (Join-Path $PSScriptRoot 'build.ps1') -RustProfile $rustProfile -OutputDirectory (Join-Path $repo "artifacts/windows/check-$rustProfile")
$saved = [Environment]::GetEnvironmentVariable('CAPY_STORAGE_DIR', 'Process')
$env:CAPY_STORAGE_DIR = Join-Path $repo ('artifacts/windows/test-storage/' + [Guid]::NewGuid().ToString('N'))
Push-Location $repo
try {
    $failed = @()
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p ctk-win32 -p layer-windows-gpu -p layer-windows-common -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { $failed += 'Windows GPU UI tests' }
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p layer-host --lib gallery -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { $failed += 'Windows gallery host tests' }
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p layer-ui-owner --lib gallery -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { $failed += 'Windows gallery owner tests' }
    if ($failed.Count -gt 0) { throw "$($failed -join ', ') failed." }
} finally {
    Pop-Location
    Restore-CapyEnvironmentValue 'CAPY_STORAGE_DIR' $saved
}
