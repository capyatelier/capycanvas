param([Parameter(Mandatory)][string]$Executable,[ValidateSet('light','dark')][string]$Theme='dark')
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'CapyUia.ps1')
Add-Type -AssemblyName System.Drawing
Add-Type -Path (Join-Path $PSScriptRoot 'RowPointerDriver.cs')
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$run=Join-Path $repo ('artifacts/windows/cursors/'+[Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($run)|Out-Null
$CapyTraceDirectory=$run
$CapyWaitSeconds=30
$CapyPopups=$true
$checks=[ordered]@{theme=$Theme}
function Start-App {
    $script:review=Start-Process -FilePath $Executable -WorkingDirectory $run -PassThru -RedirectStandardError (Join-Path $run ('stderr-'+[Guid]::NewGuid().ToString('N')+'.log'))
    $null=$review.Handle
    Wait-Until {$review.Refresh();$script:registeredWindow=Owned-DrawingWindow $review;$registeredWindow} 'Cursor review did not open' 60
    $script:root=$registeredWindow.Root
    Wait-Canvas {(Review-Ready) -and !(Model).windows_workspace.busy} 'Cursor review did not prepare' 120
    if(!(Model).windows_isolated_settings){throw 'Cursor review requires isolated settings'}
    $root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Maximized)
    [CapyRowPointer]::SetForegroundWindow($registeredWindow.Handle)|Out-Null
    [CapyRowPointer]::Initialize([uint32]$review.Id)
}
function Close-App {
    [CapyRowPointer]::Dispose()
    (Close-OwnedDrawing $review)|Out-Null
    Wait-Until {$review.Refresh();$review.HasExited} 'Cursor review did not close' 60 -Closing
}
function Row([string]$Id) {@((Model).preferences.pages.groups.rows|Where-Object id -eq $Id)[0]}
function Preferences {
    Invoke-Id 'settings-button'
    Wait-Until {(Model).preferences} 'Preferences did not open'
    Invoke-Id 'preference-page-input'
    Wait-Until {(Model).preferences.page -eq 'input' -and (Find 'preference-choice-cursor' -Visible) -and (Find 'preference-choice-brush_outline' -Visible)} 'Cursor choices did not appear'
    foreach($choice in @(@('cursor',8),@('brush_outline',3))) {
        $row=Row $choice[0]
        if(@($row.kind.options).Count -ne $choice[1] -or @($row.kind.icons).Count -ne $choice[1]){throw "$($choice[0]) choices must come from shared metadata"}
    }
}
function Choose([string]$Id,[string]$Key,[string]$Label,[string]$Value) {
    $dropdown=(Control "preference-choice-$Id").GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    $dropdown.Expand()
    (Control $Label -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    $dropdown.Collapse()
    Wait-Until {(Model).state.settings.$Key -eq $Value} "$Key did not change to $Value"
    Wait-Until {(Read-Snapshot (Settings-File)).$Key -eq $Value} "$Key choice did not persist"
}
function Tool([string]$Id) {
    $command=@((Model).state.commands|Where-Object id -eq $Id)[0]
    [CapyRowPointer]::SetForegroundWindow($registeredWindow.Handle)|Out-Null
    Wait-Until {
        $canvas=Find 'drawing-canvas' -Visible
        if(!$canvas -or !$canvas.Current.IsEnabled -or !$canvas.Current.IsKeyboardFocusable){return $false}
        $canvas.SetFocus()
        [System.Windows.Automation.AutomationElement]::FocusedElement.Current.AutomationId -eq 'drawing-canvas'
    } 'Drawing canvas did not regain native keyboard focus'
    [CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x11),0x4B)
    Wait-Until {Find 'command-search' -Visible} 'Command search did not open'
    (Control 'command-search').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($command.label)
    Wait-Until {$row=Find 'command-result-0' -Visible;$row -and $row.Current.Name.StartsWith($command.label)} "Tool search did not find $Id"
    [CapyRowPointer]::Key([uint32]$review.Id,0x0D)
    Wait-Canvas {!(Find 'command-search' -Visible) -and @((Model).state.commands|Where-Object {$_.id -eq $Id -and $_.selected}).Count -eq 1 -and (Model).brush_ready -and (Model).canvas_ready -and (Model).shaders_ready} "Tool did not activate: $Id"
}
function Pixels([string]$Name='') {
    $path=if($Name){Join-Path $run ($Name+'.png')}else{''}
    Screen-Pixels $script:x $script:y $path
}
try {
    Enter-CapyEnvironment
    $previousDpi=[CapyRowPointer]::SetThreadDpiAwarenessContext([IntPtr](-4))
    $env:CAPY_STORAGE_DIR=Join-Path $run 'profile';$env:CAPY_TRACE_UI='1'
    [IO.File]::WriteAllText((Settings-File),(@{theme=$Theme;language=@{Explicit='en'}}|ConvertTo-Json -Depth 4))
    Start-App
    if((Model).state.theme -ne $Theme){throw 'Cursor review did not apply the requested theme'}
    $revision=(Model).state.document_file.revision
    foreach($mode in @(@('Never','never'),@('Always','always'))) {
        Preferences
        Choose 'cursor' 'cursor_shape' 'Tool' 'tool'
        Choose 'brush_outline' 'brush_outline' $mode[0] $mode[1]
        Capture ('settings-tool-'+$mode[1]) -WithModel -Composed
        Invoke-Id 'CloseButton'
        Wait-Until {!(Model).preferences -and !(Find 'CloseButton' -Visible)} 'Preferences did not close'
        foreach($device in @('mouse','pen')) {
            $seen=@()
            foreach($id in @('pen','pencil','brush','eraser','lasso','rectangle_select')) {
                Tool $id
                $canvas=(Control 'drawing-canvas' -Arranged).Current.BoundingRectangle;$camera=(Model).state.camera
                $ratio=$canvas.Width/$camera.viewport[0]
                $script:x=[int]($canvas.X+($camera.work_area[0]+$camera.work_area[2]/2)*$ratio)
                $script:y=[int]($canvas.Y+($camera.work_area[1]+$camera.work_area[3]/2)*$ratio)
                [CapyRowPointer]::Hover($x+160,$y)
                $empty=Wait-StablePixels {Pixels}
                if($device -eq 'pen'){[CapyRowPointer]::PenHover($x,$y)}else{[CapyRowPointer]::Hover($x,$y)}
                Wait-Until {$hash=Pixels;$hash -ne $empty -and $seen -notcontains $hash} "$device $($mode[1]) $id did not present a distinct tool cursor"
                $icon=Wait-StablePixels {Pixels}
                if($icon -eq $empty -or $seen -contains $icon){throw "$device $($mode[1]) $id has no distinct presented tool cursor"}
                $seen+=$icon
                $null=Pixels "$device-$($mode[1])-$id"
                [CapyRowPointer]::PenLeave()
                [CapyRowPointer]::Hover($x+160,$y)
                Wait-Until {(Pixels) -eq $empty} 'Leaving the pointer did not clear the retained cursor'
                if((Wait-StablePixels {Pixels}) -ne $empty){throw 'Leaving the pointer did not clear the retained cursor'}
            }
            $checks["$device-$($mode[1])"]='six distinct presented tool icons; pointer leave clears'
        }
    }
    if((Model).state.document_file.revision -ne $revision){throw 'Cursor hover edited the drawing'}
    Close-App
    Start-App
    if((Model).state.settings.cursor_shape -ne 'tool' -or (Model).state.settings.brush_outline -ne 'always'){throw 'Cursor shape and brush outline did not survive reopening'}
    $checks.persistence='passed'
    Close-App
    $checks.evidence=$run
    $checks|ConvertTo-Json|Tee-Object -FilePath (Join-Path $run 'results.json')
}finally {
    [CapyRowPointer]::Dispose()
    if($previousDpi){[CapyRowPointer]::SetThreadDpiAwarenessContext($previousDpi)|Out-Null}
    Exit-CapyEnvironment
}
