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
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p ctk-win32 -p layer-windows-gpu -p layer-windows-common -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Windows GPU UI tests failed.' }
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p layer-host --lib gallery -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Windows gallery host tests failed.' }
    & cargo test --locked --no-fail-fast --profile $rustProfile --target $build.target -p layer-ui-owner --lib gallery -- --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Windows gallery owner tests failed.' }
} finally {
    Pop-Location
    Restore-CapyEnvironmentValue 'CAPY_STORAGE_DIR' $saved
}
