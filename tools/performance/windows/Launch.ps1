param(
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Label,
    [int]$Strokes = 3
)
$ErrorActionPreference = 'Stop'
$run = Join-Path $Root "runs\$Label"
$motion = "$Root\repo\tools\windows-vm\fixtures\CtkMotion.ps1"
$desktop = "$Root\repo\tools\windows-vm\test-desktop.ps1"
$command = "& '$desktop' -Script '$motion' -Parameters @{Executable='$Executable';Out='$run';PresentMon='$Root\tools\PresentMon.exe';Strokes=$Strokes} -TimeoutSeconds 400 *> '$run.log'; exit `$LASTEXITCODE"
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
$taskName = "capy-bench-windows-$Label"
$user = (Get-CimInstance Win32_ComputerSystem).UserName
$action = New-ScheduledTaskAction -Execute "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" -Argument "-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand $encoded"
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 10)
Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal -Settings $settings | Out-Null
try {
    Start-ScheduledTask -TaskName $taskName
    Start-Sleep -Seconds 3
    $deadline = (Get-Date).AddMinutes(9)
    while ((Get-ScheduledTask -TaskName $taskName).State -in 'Running', 'Queued' -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
    "task result: $((Get-ScheduledTaskInfo -TaskName $taskName).LastTaskResult)"
} finally { Unregister-ScheduledTask -TaskName $taskName -Confirm:$false }
if (Test-Path "$run.log") { Get-Content "$run.log" -Tail 40 }
