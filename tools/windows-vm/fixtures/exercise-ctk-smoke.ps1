param([Parameter(Mandatory)][string]$Executable)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../CapyEnvironment.ps1')
. (Join-Path $PSScriptRoot 'CtkFixture.ps1')
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$run = Join-Path $repo ('artifacts/windows/ctk-smoke/' + [Guid]::NewGuid().ToString('N'))
$storage = Join-Path $run 'storage'
$drawing = Join-Path $run 'Smoke drawing.capy'
[IO.Directory]::CreateDirectory($storage) | Out-Null
$saved = [Environment]::GetEnvironmentVariable('CAPY_STORAGE_DIR', 'Process')
$env:CAPY_STORAGE_DIR = $storage
$review = $null
try {
    $review = Start-CtkReview $Executable $run @()
    Wait-CtkReady $review $storage 'first launch'
    Save-CtkScreen (Join-Path $run '1-launched.png')
    $zen = Invoke-CtkPreferences $review 'Show Capy in Zen mode' -Change
    Invoke-CtkPenStroke $review
    Save-CtkScreen (Join-Path $run '3-stroke.png')
    Save-CtkDrawing $review $drawing
    Save-CtkScreen (Join-Path $run '4-saved.png')
    Close-CtkReview $review
    $review = Start-CtkReview $Executable $run @($drawing)
    Wait-CtkReady $review $storage 'relaunch'
    Wait-CtkTitle $review ([IO.Path]::GetFileNameWithoutExtension($drawing))
    Save-CtkScreen (Join-Path $run '5-reopened.png')
    if ((Invoke-CtkPreferences $review 'Show Capy in Zen mode') -ne $zen) { throw 'The relaunch lost the changed preference.' }
    Close-CtkReview $review
    [ordered]@{executable = $Executable; drawing_bytes = (Get-Item -LiteralPath $drawing).Length; zen_mode_capy = [string]$zen} | ConvertTo-Json | Set-Content (Join-Path $run 'result.json')
} finally {
    if ($review -and !$review.HasExited) { Stop-Process -Id $review.Id -Force; $review.WaitForExit() }
    Restore-CapyEnvironmentValue 'CAPY_STORAGE_DIR' $saved
}
