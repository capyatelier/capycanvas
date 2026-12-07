function Assert-HardwareTraces([string]$Directory, [string]$Output) {
    $adapters = @(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name } | Where-Object { $_ } | Sort-Object -Unique)
    $hardware = @($adapters | Where-Object { $_ -notmatch 'Microsoft Basic (Render|Display) (Driver|Adapter)|Remote Display Adapter' })
    if (!$hardware.Count) { throw "No hardware display adapter for the fixture: $($adapters -join '; ')" }
    @{hardware_gpu=$true;adapters=$hardware}|ConvertTo-Json|Set-Content -LiteralPath $Output
}
