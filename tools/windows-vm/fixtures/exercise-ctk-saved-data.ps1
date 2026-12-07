param([Parameter(Mandatory)][string]$Executable)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../CapyEnvironment.ps1')
. (Join-Path $PSScriptRoot 'CtkFixture.ps1')
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$run = Join-Path $repo ('artifacts/windows/ctk-saved-data/' + [Guid]::NewGuid().ToString('N'))
$saved = [Environment]::GetEnvironmentVariable('CAPY_STORAGE_DIR', 'Process')
$review = $null
function Use-Storage([string]$Name) {
    $env:CAPY_STORAGE_DIR = Join-Path $run $Name
    $workspaces = Join-Path $env:CAPY_STORAGE_DIR 'data/workspaces'
    [IO.Directory]::CreateDirectory($workspaces) | Out-Null
    [IO.File]::WriteAllBytes((Join-Path $workspaces 'workspaces.sqlite3'), [Text.Encoding]::UTF8.GetBytes('damaged SQLite store'))
    $workspaces
}
function Launch([string]$Name) {
    $script:review = Start-CtkReview $Executable $run @()
    Wait-CtkReady $script:review $env:CAPY_STORAGE_DIR $Name
    Save-CtkScreen (Join-Path $run "$Name.png")
}
function Assert-Notice([string]$Text, [bool]$Shown) {
    if ($Shown) { Wait-CtkUntil { $null -ne (Find-CtkNamed $script:review $Text) } "The notice '$Text' was not shown." }
    elseif ($null -ne (Find-CtkNamed $script:review $Text)) { throw "The notice '$Text' was repeated." }
}
try {
    $workspaces = Use-Storage 'damaged'
    $hash = (Get-FileHash -LiteralPath (Join-Path $workspaces 'workspaces.sqlite3')).Hash
    Launch 'damaged'
    Assert-Notice 'Your saved workspaces were damaged. Capy Canvas started new ones.' $true
    $copies = @(Get-ChildItem -LiteralPath $workspaces -Filter 'workspaces.damaged.*.sqlite3' -File)
    if ($copies.Count -ne 1 -or (Get-FileHash -LiteralPath $copies[0].FullName).Hash -ne $hash) { throw 'The damaged database was not kept byte for byte.' }
    Close-CtkReview $script:review
    Launch 'restart'
    Assert-Notice 'Your saved workspaces were damaged. Capy Canvas started new ones.' $false
    if ((Get-FileHash -LiteralPath $copies[0].FullName).Hash -ne $hash) { throw 'Restart changed the damaged copy.' }
    Close-CtkReview $script:review
    $workspaces = Use-Storage 'restored'
    $copy = 'workspaces.1.0.15.' + [Guid]::NewGuid().ToString() + '.sqlite3'
    Copy-Item -LiteralPath (Join-Path $repo 'crates/layer-workspace/tests/compat/1.0.15/workspaces.sqlite3') -Destination (Join-Path $workspaces $copy)
    $marker = @{version = ''; unreadable_identity = $null; copies = @(@{id = $copy; bytes = (Get-Item -LiteralPath (Join-Path $workspaces $copy)).Length})}
    [IO.File]::WriteAllText((Join-Path $workspaces 'last-version'), ($marker | ConvertTo-Json -Depth 4 -Compress))
    Launch 'restored'
    Assert-Notice 'Your saved workspaces were damaged. Capy Canvas restored an earlier copy.' $true
    if (Test-Path -LiteralPath (Join-Path $workspaces $copy)) { throw 'The installed copy was not consumed.' }
    if (@(Get-ChildItem -LiteralPath $workspaces -Filter 'workspaces.damaged.*.sqlite3' -File).Count -ne 1) { throw 'The damaged database was not kept aside.' }
    Close-CtkReview $script:review
    Launch 'restored-restart'
    Assert-Notice 'Your saved workspaces were damaged. Capy Canvas restored an earlier copy.' $false
    Close-CtkReview $script:review
    @{damaged_notice = 'passed'; preserved_bytes = 'passed'; persistent_restart = 'passed'; restored_copy = 'passed'; consumed_copy = 'passed'} | ConvertTo-Json | Set-Content (Join-Path $run 'result.json')
} finally {
    if ($script:review -and !$script:review.HasExited) { Stop-Process -Id $script:review.Id -Force; $script:review.WaitForExit() }
    Restore-CapyEnvironmentValue 'CAPY_STORAGE_DIR' $saved
}
