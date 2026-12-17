param([Parameter(Mandatory)][string]$Executable)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../CapyEnvironment.ps1')
. (Join-Path $PSScriptRoot 'CtkFixture.ps1')
$Executable = (Resolve-Path -LiteralPath $Executable).Path
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$run = Join-Path $repo ('artifacts/windows/ctk-smoke/' + [Guid]::NewGuid().ToString('N'))
$storage = Join-Path $run 'storage'
$galleryDir = Join-Path $storage 'gallery'
$drawing = Join-Path $run 'Smoke drawing.capy'
[IO.Directory]::CreateDirectory($storage) | Out-Null
$saved = [Environment]::GetEnvironmentVariable('CAPY_STORAGE_DIR', 'Process')
$env:CAPY_STORAGE_DIR = $storage
$review = $null

function Save-CtkDrawingAs($Review, [string]$Path) {
    Send-CtkKeys $Review @(0x11, 0x10, 0x53)
    try { Wait-CtkUntil { $script:dialog = Find-CtkDialog $Review; $null -ne $script:dialog } 'Ctrl+Shift+S did not open the Save As dialog.' }
    catch { Save-CtkScreen (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'save-failure.png'); Write-CtkWindows $Review (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'save-failure-windows.json'); throw }
    $nameBox = $script:dialog.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, '1001'),
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)))
    if (!$nameBox) { throw 'The save dialog has no file name box.' }
    $nameBox.SetFocus()
    [CtkInput]::Keys(@(0x11, 0x41))
    [CtkInput]::Type($Path)
    Wait-CtkUntil { $nameBox.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -eq $Path } 'The save dialog did not take the file name.'
    [CtkInput]::Keys(@(0x0D))
    try { Wait-CtkUntil { (Test-Path -LiteralPath $Path) -and (Get-Item -LiteralPath $Path).Length -gt 0 } 'The drawing was not saved.' 60 }
    catch { Save-CtkScreen (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'save-wait.png'); Write-CtkWindows $Review (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'save-wait-windows.json'); Get-ChildItem -LiteralPath (Split-Path $Path) -Recurse -Filter '*.capy' | ForEach-Object FullName | Set-Content (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'save-wait-files.txt'); throw }
    Wait-CtkUntil { $null -eq (Find-CtkDialog $Review) } 'The save dialog stayed open.'
}

try {
    $review = Start-CtkReview $Executable $run @()
    Wait-CtkReady $review $storage 'first launch'
    Save-CtkScreen (Join-Path $run '1-launched.png')
    $zen = Invoke-CtkPreferences $review 'Show Capy in Zen mode' -Change
    New-CtkDrawing $review
    Invoke-CtkPenStroke $review
    Save-CtkScreen (Join-Path $run '3-stroke.png')
    $starters = @(Get-ChildItem -LiteralPath $galleryDir -File -Filter '*.capy' | ForEach-Object Name)
    Send-CtkKeys $review @(0x11, 0x53)
    $script:galleryFile = $null
    Wait-CtkUntil {
        $found = @(Get-ChildItem -LiteralPath $galleryDir -File -Filter '*.capy' -ErrorAction SilentlyContinue | Where-Object { $_.Length -gt 0 -and $starters -notcontains $_.Name })
        if ($found.Count -gt 0) { $script:galleryFile = $found[0]; $true } else { $false }
    } 'Ctrl+S did not save the drawing to the gallery.' 60
    Save-CtkDrawingAs $review $drawing
    Save-CtkScreen (Join-Path $run '4-saved.png')
    Close-CtkReview $review
    $review = Start-CtkReview $Executable $run @($drawing)
    Wait-CtkReady $review $storage 'relaunch'
    Wait-CtkTitle $review ([IO.Path]::GetFileNameWithoutExtension($drawing))
    Save-CtkScreen (Join-Path $run '5-reopened.png')
    if ((Invoke-CtkPreferences $review 'Show Capy in Zen mode') -ne $zen) { throw 'The relaunch lost the changed preference.' }
    Close-CtkReview $review
    [ordered]@{executable = $Executable; gallery_bytes = $script:galleryFile.Length; drawing_bytes = (Get-Item -LiteralPath $drawing).Length; zen_mode_capy = [string]$zen} | ConvertTo-Json | Set-Content (Join-Path $run 'result.json')
} finally {
    if ($review -and !$review.HasExited) { Stop-Process -Id $review.Id -Force; $review.WaitForExit() }
    Restore-CapyEnvironmentValue 'CAPY_STORAGE_DIR' $saved
}
