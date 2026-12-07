param([Parameter(Mandatory)][string]$Executable)
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'PortablePackage.ps1')
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$run=Join-Path $repo ('artifacts/windows/launch-review/'+[Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($run)|Out-Null
$profile=Join-Path $run 'profile'
$review=$null
try{
    Enter-CapyEnvironment
    $env:CAPY_STORAGE_DIR=$profile
    $review=Start-Process -FilePath $Executable -WorkingDirectory $run -PassThru
    $null=$review.Handle
    Wait-Until {$review.Refresh();$review.HasExited -or $review.MainWindowHandle -ne [IntPtr]::Zero} 'The app did not open its window.' 60
    if($review.HasExited){throw "The app exited during startup with code $($review.ExitCode)."}
    Wait-Until {@(Get-ChildItem -LiteralPath $profile -Recurse -File -Filter 'workspaces.sqlite3' -ErrorAction SilentlyContinue).Count -gt 0} 'The app did not open its workspace store.' 60
    $title=$review.MainWindowTitle
    if(!$review.CloseMainWindow()){throw 'The app did not accept Close.'}
    if(!$review.WaitForExit(15000)){throw 'The app did not close within 15 seconds.'}
    if($review.ExitCode -ne 0){throw "The app closed with exit code $($review.ExitCode)."}
    [ordered]@{executable=$Executable;title=$title;exit_code=$review.ExitCode;scope='Launch, open the workspace store and close. Painting needs a hardware GPU and is checked on devices.'}|ConvertTo-Json|Tee-Object -FilePath (Join-Path $run 'result.json')
}finally{
    if($review -and !$review.HasExited){Stop-Process -Id $review.Id -Force;$review.WaitForExit()}
    Exit-CapyEnvironment
}
