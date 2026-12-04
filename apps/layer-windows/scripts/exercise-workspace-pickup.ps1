param([Parameter(Mandatory)][string]$Executable,[ValidateSet('touch','pen','mouse')][string]$Device='touch',[string]$DebuggerPath,[ValidateSet('drawers')][string]$ColumnMode='drawers',[ValidateSet('dark','light')][string]$Theme='dark',[switch]$ZenOnly,[switch]$ColumnEarlyOnly)
$ErrorActionPreference='Stop'
if($ZenOnly -and $ColumnEarlyOnly){throw 'Choose one focused workspace scope'}
if($ZenOnly -and !$PSBoundParameters.ContainsKey('Theme')){
    foreach($theme in @('dark','light')){& $PSCommandPath -Executable $Executable -Device $Device -ColumnMode $ColumnMode -Theme $theme -ZenOnly}
    return
}
. (Join-Path $PSScriptRoot 'CapyUia.ps1')
$CapyFind='prefer-visible';$CapyPopups=$true
Add-Type -Path (Join-Path $PSScriptRoot 'RowPointerDriver.cs')
if($Device -eq 'touch'){Add-Type -Path (Join-Path $PSScriptRoot 'CanvasTouchDriver.cs')}
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$directory=Split-Path -Parent $Executable
$run=Join-Path $repo ('artifacts/windows/workspace-pickup/'+[Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($run)|Out-Null

function Gesture {
    $workspace=Workspace-Root
    if($workspace){try{$workspace.Current.HelpText|ConvertFrom-Json}catch{}}
}
function Wait-Gesture([scriptblock]$Accept,[string]$Message,[int]$Seconds=$script:CapyWaitSeconds) {
    $seen=@{}
    Wait-Until {$seen.gesture=Gesture;& $Accept $seen.gesture} $Message $Seconds
    $seen.gesture
}
function Presentation {
    $workspace=Workspace-Root
    if($workspace){try{$workspace.Current.ItemStatus|ConvertFrom-Json}catch{}}
}
function Layout { (Model).state.workspace.layout|ConvertTo-Json -Depth 90 -Compress }
function CommandTileId([string]$Command,[string]$Panel='commands') {
    $panels=@((Model).panels|Where-Object id -eq $Panel)
    if($panels.Count -ne 1){throw "Expected one $Panel panel"}
    $tiles=@($panels[0].tiles|Where-Object {$_.resolved_control.kind -ceq 'command' -and $_.resolved_control.command -ceq $Command})
    if($tiles.Count -ne 1 -or @($panels[0].tiles|Where-Object id -eq $tiles[0].id).Count -ne 1){throw "Expected one $Command command tile"}
    "tile-$Panel-$($tiles[0].id)"
}
function Settled-Layout {
    $state=@{value=$null;count=0}
    Wait-Until {
        $model=Model;$presentation=Presentation
        if($null -eq $model -or $null -eq $presentation -or $null -ne $model.workspace_update.drag -or $null -ne $presentation.workspace_update.drag){$state.value=$null;$state.count=0;return $false}
        $next=$model.state.workspace.layout|ConvertTo-Json -Depth 90 -Compress
        if($next -eq $state.value){$state.count++}else{$state.value=$next;$state.count=0}
        $state.count -ge 3
    } 'Workspace layout did not settle'
    $state.value
}
function Intact([string]$Expected) {
    $actual=Settled-Layout
    if($actual -ne $Expected){
        [IO.File]::WriteAllText((Join-Path $run 'expected-layout.json'),$Expected)
        [IO.File]::WriteAllText((Join-Path $run 'actual-layout.json'),$actual)
        throw 'Incomplete gesture changed workspace layout'
    }
}
function Point([string]$Id,[switch]$Name) {
    $stable=@{bounds=$null;count=0}
    Wait-Until {
        $item=Find $Id -Name:$Name
        if(!$item -or $item.Current.IsOffscreen){return $false}
        $bounds=$item.Current.BoundingRectangle
        if($bounds.IsEmpty -or $bounds.Width -le 0 -or $bounds.Height -le 0){return $false}
        if($bounds -eq $stable.bounds){$stable.count++}else{$stable.bounds=$bounds;$stable.count=0}
        $stable.count -ge 2
    } "Source $Id did not arrange visibly"
    @{x=[int]($stable.bounds.X+$stable.bounds.Width*.5);y=[int]($stable.bounds.Y+$stable.bounds.Height*.5)}
}
function Floating-Point($At,$Preview,$Area,[double]$Density) {
    @{x=[int]($At.x+($Area.x+$Area.width*.5-$Preview.x-$Preview.width*.5)*$Density)
      y=[int]($At.y+($Area.y+$Area.height*.5-$Preview.y-$Preview.height*.5)*$Density)}
}
function Floating-Toolbar($Model,[long]$After) {
    $Model.workspace_update.revision -gt $After -and $null -eq $Model.workspace_update.drag -and
        @($Model.state.workspace.layout.floating|Where-Object {$_.root.kind -eq 'tabs' -and $_.root.panels -contains 'toolbar'}).Count -eq 1 -and
        @($Model.layout.groups|Where-Object {$_.panels -contains 'toolbar' -and $_.floating}).Count -eq 1
}
function Move-To($At) {[CapyRowPointer]::Move([int]$At.x,[int]$At.y)}
function Tap([string]$Id) {
    $at=Point $Id
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    Start-Sleep -Milliseconds 35
    [CapyRowPointer]::Up()
}
function Drifting-Taps {
    # A short button tap may drift past drag slop while remaining in its bounds.
    # Disarm reordering without swallowing the native Button.Click. Keep the
    # pen in range between contacts to cover physical tablet hover routing.
    $script:case='drifting-short-taps'
    $before=Settled-Layout
    $commands=if(@((Model).state.commands|Where-Object id -eq 'pen')[0].selected){@('pencil','pen','pencil','pen')}else{@('pen','pencil','pen','pencil')}
    foreach($command in $commands){
        $at=Point (CommandTileId $command 'toolbar')
        if($Device -eq 'pen'){[CapyRowPointer]::PenHover($at.x,$at.y);Start-Sleep -Milliseconds 35}
        $ready=Model
        if($ready.state.customization.drawer -or @($ready.state.commands|Where-Object id -eq $command)[0].selected){throw 'Drifting tap requires an unselected tool and a closed tool drawer'}
        [CapyRowPointer]::Down($Device,$at.x,$at.y)
        Start-Sleep -Milliseconds 35
        [CapyRowPointer]::Move($at.x+8,$at.y)
        Start-Sleep -Milliseconds 35
        [CapyRowPointer]::Up($Device -eq 'pen')
        Wait-Until {@(@((Model).panels|Where-Object id -eq 'toolbar')[0].tiles|Where-Object {$_.resolved_control.command -eq $command})[0].selected} 'Small movement inside a button swallowed its short tap'
        Wait-Until {(Gesture).phase -eq 'idle' -and !(Gesture).ignore_click} 'Short tap left gesture suppression active'
        Intact $before
    }
}
function Use-Drawers([string]$Id) {
    $at=Point $Id
    [CapyRowPointer]::RightClick($at.x,$at.y)
    $item=Control 'Open individual panels' -Name
    $toggle=$item.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    if($toggle.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::Off){$toggle.Toggle()}
    Dismiss
}
function Source-Matches($Source,[string]$Id) {
    $tile=[regex]::Match($Id,'^(?:zen-)?tile-(.+)-(\d+)$')
    if($tile.Success){return $Source.kind -eq 'tile' -and $Source.panel -eq $tile.Groups[1].Value -and $Source.tile -eq [int]$tile.Groups[2].Value}
    $panel=[regex]::Match($Id,'^(?:column-icon-|ribbon-grip-)(.+)$')
    $panel.Success -and $Source.kind -eq 'panel' -and $Source.panel -eq $panel.Groups[1].Value
}
function Press([string]$Id,[switch]$Immediate) {
    $at=Point $Id
    $prior=(Gesture).generation
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    $hit=Wait-Gesture {param($g)$g.generation -gt $prior -and $g.phase -in @('pressed','held')} 'Native source did not receive pointer down'
    if(!(Source-Matches $hit.source $Id)){throw "Pointer hit another workspace source instead of $Id"}
    if($hit.device -ne $Device -or $hit.requires_hold -eq [bool]$Immediate){throw 'Native source misclassified the device or pickup surface'}
    $at
}
function Hold([string]$Id) {
    $null=Press $Id
    $held=Wait-Gesture {param($g)$g.phase -eq 'held'} "$Device did not reach a native stationary hold" 4
    if(!$held.captured){throw 'Held contact did not transfer to stable workspace capture'}
    if($Device -eq 'mouse'){
        if($held.menu_open){throw 'Mouse hold opened a menu'}
    }else{
        Wait-Until {(Gesture).menu_open} 'Touch/pen hold did not show its native menu'
    }
    $held|ConvertTo-Json -Depth 8|Set-Content (Join-Path $run ($script:case+'-held.json'))
}
function Dismiss {
    [CapyRowPointer]::Key(0x1b)
    Wait-Until {!(Gesture).menu_open} 'Native context menu did not close'
}
function WindowCommand([string]$Id) {
    # Keep mouse hover away from the compact flyout while UIA opens its submenu.
    $bounds=(Control 'drawing-canvas').Current.BoundingRectangle
    [CapyRowPointer]::Hover([int]($bounds.Right-16),[int]($bounds.Bottom-16))
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'window'
    Invoke $Id
}
function Toggle-Zen {
    $command=@((Model).state.commands|Where-Object id -eq 'zen_mode')[0]
    $button=Find $command.label -Name -Type ([System.Windows.Automation.ControlType]::Button)
    if($button){$button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}
    else{(Control 'drawing-canvas').SetFocus();[CapyRowPointer]::Key(0x09)}
}
function Undo-Redo([string]$Before,[string]$After) {
    WindowCommand 'undo_workspace'
    Wait-Until {(Layout) -eq $Before} 'One Undo did not restore the original workspace'
    WindowCommand 'redo_workspace'
    Wait-Until {(Layout) -eq $After} 'One Redo did not restore the completed move'
    WindowCommand 'undo_workspace'
    Wait-Until {(Layout) -eq $Before} 'Final Undo did not restore the fixture'
}
function Early-Motion([string]$Id,$To) {
    $before=Settled-Layout
    $at=Point $Id
    $prior=(Gesture).generation
    # Do not block on UIA between these frames: this motion must precede hold.
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    Start-Sleep -Milliseconds 35
    Move-To $To
    [CapyRowPointer]::Up()
    $terminal=Wait-Gesture {param($g)$g.phase -eq 'idle' -and $g.last_cancel.generation -gt $prior} 'Early motion did not retire the pending hold'
    if(!(Source-Matches $terminal.last_cancel.source $Id)){throw "Early motion hit another workspace source instead of $Id"}
    if($terminal.last_cancel.reason -notin @('motion_before_hold','capture_lost','pointer_canceled','native_scroll')){throw 'Early motion ended for an unrelated reason'}
    if($terminal.menu_open){throw 'Early motion left a menu'}
    $terminal|ConvertTo-Json -Depth 8|Set-Content (Join-Path $run ($script:case+'-early.json'))
    Intact $before
}
function Held-Release([string]$Id) {
    $before=Settled-Layout
    Hold $Id
    [CapyRowPointer]::Up()
    Wait-Until {(Gesture).phase -eq 'idle'} 'Held release retained a pointer'
    if($Device -ne 'mouse'){
        if(!(Gesture).menu_open){throw 'Held release dismissed its menu'}
        Dismiss
    }elseif((Gesture).menu_open){throw 'Mouse release opened a menu'}
    Intact $before
}
function Held-Blur([string]$Id) {
    $before=Settled-Layout
    Hold $Id
    $held=Gesture
    $window=$root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern)
    $window.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Minimized)
    try {
        Wait-Until {$g=Gesture;$g.phase -eq 'idle' -and !$g.menu_open -and $g.last_cancel.generation -ge $held.generation} 'Minimizing left the held contact or menu active'
        [CapyRowPointer]::Cancel()
    }finally{
        $window.SetWindowVisualState([System.Windows.Automation.WindowVisualState]::Normal)
        $null=[CapyRowPointer]::SetForegroundWindow($drawing.Handle)
    }
    Intact $before
}
function Collapse-Column {
    $menu=@{collapse=$null;expand=$null}
    Wait-Until {$menu.collapse=Find 'Collapse column' -Name;$menu.expand=Find 'Expand column' -Name;$menu.collapse -or $menu.expand} 'Column menu did not expose its collapse state'
    if($menu.collapse){Invoke 'Collapse column' -Name}else{Dismiss}
}
function Held-Drag([string]$Id,$To,[switch]$Cancel) {
    $before=Settled-Layout
    Hold $Id
    Move-To $To
    $moving=Wait-Gesture {
        param($g)
        if($g.phase -ne 'dragging' -or $g.menu_open){return $false}
        if($g.source.kind -eq 'tile'){return $g.can_drop}
        # Empty canvas accepts floating panels without a docking indicator.
        # Require the shared live floating placement, not just native capture.
        $null -ne (Presentation).workspace_update.drag.group
    } 'Same-contact movement did not close the menu and reach a shared drop or floating placement'
    if($Cancel){
        if($Device -eq 'mouse'){[CapyRowPointer]::Key(0x1b);[CapyRowPointer]::Up()}
        else{[CapyRowPointer]::Cancel()}
        Wait-Until {$g=Gesture;$g.phase -eq 'idle' -and $g.last_cancel.generation -ge $moving.generation} 'Canceled drag did not receive a fresh native terminal event'
        if((Gesture).menu_open){throw 'Canceled drag left a menu'}
        Intact $before
    }else{
        [CapyRowPointer]::Up()
        Wait-Until {(Gesture).phase -eq 'idle' -and (Layout) -ne $before} 'Completed drag did not change the shared layout'
        $after=Settled-Layout
        Undo-Redo $before $after
    }
    (Gesture)|ConvertTo-Json -Depth 8|Set-Content (Join-Path $run ($script:case+'-terminal.json'))
}
function Check-ColumnEarly {
    $script:case='collapsed-column'
    $at=Point 'panel-tab-sizes'
    [CapyRowPointer]::RightClick($at.x,$at.y)
    Collapse-Column
    Wait-Until {$null -ne (Find 'column-icon-sizes')} 'Panel context did not collapse its column'
    Use-Drawers 'column-icon-sizes'
    Tap 'column-icon-sizes'
    Wait-Until {@((Model).state.customization.column_drawers).Count -gt 0} 'Short icon tap did not open its drawer'
    Tap 'column-icon-sizes'
    Wait-Until {@((Model).state.customization.column_drawers).Count -eq 0} 'Short icon tap did not close its drawer'
    $at=Point 'column-icon-sizes'
    $distance=[int](32*[CapyRowPointer]::GetDpiForWindow($drawing.Handle)/96.)
    $tangent=@{x=$at.x;y=$at.y+$distance}
    if(!$root.Current.BoundingRectangle.Contains($tangent.x,$tangent.y)){$tangent.y=$at.y-$distance}
    $script:case='column-early';Early-Motion 'column-icon-sizes' $tangent
}
$closeAttempted=$false
try {
    Enter-CapyEnvironment
    $env:CAPY_STORAGE_DIR=Join-Path $run 'profile'
    [IO.Directory]::CreateDirectory($env:CAPY_STORAGE_DIR)|Out-Null
    [IO.File]::WriteAllText((Settings-File),(@{language=@{Explicit='en'};theme=$Theme}|ConvertTo-Json -Depth 4))
    $env:CAPY_TRACE_UI='1'
    $stderr=Join-Path $run 'stderr.log'
    $review=Start-Process -FilePath $Executable -WorkingDirectory $directory -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $run 'stdout.log') -RedirectStandardError $stderr
    $null=$review.Handle
    @{process_id=$review.Id;run=$run;device=$Device}|ConvertTo-Json|Set-Content (Join-Path $repo 'artifacts/windows/workspace-pickup-review.json')
    Write-Output "Owned workspace pickup review $($review.Id) ($Device)"
    Wait-Canvas {$script:drawing=Owned-DrawingWindow $review;$null -ne $drawing -and (Review-Ready) -and (Model).state.theme -eq $Theme -and !(Model).windows_workspace.busy} 'Workspace review did not start' 45
    $root=$drawing.Root
    if($DebuggerPath){
        $debugger=Start-CapyDebugger $review $DebuggerPath $run $drawing
        @{process_id=$review.Id;debugger_id=$debugger.Id;run=$run;device=$Device}|ConvertTo-Json|Set-Content (Join-Path $repo 'artifacts/windows/workspace-pickup-review.json')
    }
    if(Find 'Test stroke' -Name){throw 'Workspace fixture requires the production editor'}
    $null=[CapyRowPointer]::SetThreadDpiAwarenessContext([IntPtr](-4))
    $null=[CapyRowPointer]::SetForegroundWindow($drawing.Handle)
    [CapyRowPointer]::Initialize([uint32]$review.Id)
    $null=Settled-Layout
    if($ZenOnly){
        $script:case='zen-visibility'
        $before=Settled-Layout
        $null=Control 'panel-tab-layers' -Arranged
        foreach($cycle in 1..2){
            Toggle-Zen;Wait-Until {(Model).chrome_hidden} 'Zen did not hide chrome'
            Wait-Until {$tab=Find 'panel-tab-layers';!$tab -or $tab.Current.IsOffscreen} 'Hidden Zen panel retained a visible native peer'
            Intact $before
            Toggle-Zen;Wait-Until {!(Model).chrome_hidden} 'Zen did not restore chrome'
            $null=Control 'panel-tab-layers' -Arranged
            Intact $before
        }
        $closeAttempted=$true
        & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawing.Handle.ToInt64() -Action Close
        if((Get-Item -LiteralPath $stderr).Length){throw 'Native Zen stderr requires review'}
        @{theme=$Theme;zen_hide_restore_twice='passed';native_collapsed_peer='passed';layout_preserved='passed';scope='Native lifecycle functional checks; 180ms frame pacing and physical input unverified'}|ConvertTo-Json
        return
    }
    if($ColumnEarlyOnly){Check-ColumnEarly}else{
    $toolbarPen=CommandTileId 'pen' 'toolbar';$toolbarPencil=CommandTileId 'pencil' 'toolbar';$toolbarEraser=CommandTileId 'eraser' 'toolbar'
    $dividers=@(@((Model).panels|Where-Object id -eq 'toolbar')[0].tiles|Where-Object {$_.control.kind -eq 'divider'})
    if(!$dividers.Count){throw 'Shared toolbar does not contain a divider'}
    $toolbarDivider="tile-toolbar-$($dividers[0].id)"
    $script:case='canvas-native-cursor'
    $canvas=(Control 'drawing-canvas').Current.BoundingRectangle
    $model=Model;$area=$model.layout.work_area;$density=$canvas.Width/$model.layout.viewport[0]
    $canvasX=[int]($canvas.X+($area.x+$area.width*.5)*$density)
    $canvasY=[int]($canvas.Y+($area.y+$area.height*.5)*$density)
    [CapyRowPointer]::Hover($canvasX,$canvasY)
    Wait-Until {![CapyRowPointer]::CursorVisible()} 'Canvas left the Windows mouse cursor visible'
    $at=Point $toolbarPencil
    [CapyRowPointer]::Hover($at.x,$at.y)
    Wait-Until {[CapyRowPointer]::CursorVisible()} 'Toolbar did not restore the Windows cursor'
    $script:case='short-click'
    if((Model).state.customization.drawer){throw 'Short click requires a closed tool drawer'}
    if(!@((Model).state.commands|Where-Object id -eq 'pen')[0].selected){
        Invoke $toolbarPen
        Wait-Until {@((Model).state.commands|Where-Object id -eq 'pen')[0].selected} 'Short-click setup did not select Pen'
    }
    $ready=Model
    if($ready.state.customization.drawer -or @($ready.state.commands|Where-Object id -eq 'pencil')[0].selected){throw 'Short click requires an unselected Pencil and a closed tool drawer'}
    Tap $toolbarPencil
    Wait-Until {@(@((Model).panels|Where-Object id -eq 'toolbar')[0].tiles|Where-Object {$_.resolved_control.command -eq 'pencil'})[0].selected} 'Short pointer tap did not activate Pencil'
    if($Device -eq 'touch'){
        $script:case='second-contact-preserves-first-click'
        $first=Point $toolbarPen;$second=Point $toolbarDivider;$before=Settled-Layout
        [CapyCanvasTouch]::Initialize([uint32]$review.Id)
        try{
            [CapyCanvasTouch]::Down(1,$first.x,$first.y);Start-Sleep -Milliseconds 35
            [CapyCanvasTouch]::Down(2,$second.x,$second.y);Start-Sleep -Milliseconds 35
            [CapyCanvasTouch]::Up(2);[CapyCanvasTouch]::Up(1)
            Wait-Until {@(@((Model).panels|Where-Object id -eq 'toolbar')[0].tiles|Where-Object {$_.resolved_control.command -eq 'pen'})[0].selected} 'A second chrome contact canceled the first native click'
            Wait-Until {(Gesture).phase -eq 'idle'} 'Two chrome contacts retained a native owner'
            Intact $before
        }finally{[CapyCanvasTouch]::Dispose()}
    }
    Drifting-Taps
    $destination=Point $toolbarEraser
    $script:case='toolbar-early';Early-Motion $toolbarPen $destination
    $script:case='toolbar-release';Held-Release $toolbarPen
    $script:case='toolbar-drag';Held-Drag $toolbarPen $destination
    $script:case='toolbar-cancel';Held-Drag $toolbarPen $destination -Cancel
    $script:case='divider-early';Early-Motion $toolbarDivider $destination
    $script:case='divider-release';Held-Release $toolbarDivider
    $script:case='divider-drag';Held-Drag $toolbarDivider $destination
    $script:case='divider-keyboard'
    (Control $toolbarDivider).SetFocus()
    [CapyRowPointer]::Key(0x5d)
    Wait-Until {(Gesture).menu_open} 'Divider did not expose its keyboard context menu'
    Dismiss
    $disabled=CommandTileId 'undo'
    if((Control $disabled).Current.IsEnabled){throw 'Undo must be disabled in the empty review document'}
    $disabledDestination=Point (CommandTileId 'clear_layer')
    $script:case='disabled-early';Early-Motion $disabled $disabledDestination
    $script:case='disabled-release';Held-Release $disabled
    $script:case='disabled-drag';Held-Drag $disabled $disabledDestination
    if((Control $disabled).Current.IsEnabled){throw 'Customization unexpectedly enabled a disabled command'}
    $script:case='immediate-grip'
    $before=Settled-Layout
    $at=Point 'ribbon-grip-toolbar'
    $gripDestination=Point 'drawing-canvas'
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    Start-Sleep -Milliseconds 35
    Move-To $gripDestination
    Wait-Until {(Gesture).phase -eq 'dragging'} 'Toolbar grip did not start immediately'
    if((Gesture).requires_hold){throw 'Toolbar grip incorrectly requires a hold'}
    if((Gesture).menu_open){throw 'Immediate grip drag opened a menu'}
    if($Device -eq 'mouse'){[CapyRowPointer]::Key(0x1b);[CapyRowPointer]::Up()}else{[CapyRowPointer]::Cancel()}
    Wait-Until {(Gesture).phase -eq 'idle'} 'Grip cancel retained a pointer'
    Intact $before
    $script:case='floating-toolbar'
    $at=Point 'ribbon-grip-toolbar'
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    Start-Sleep -Milliseconds 35
    Move-To $gripDestination
    Wait-Until {(Gesture).phase -eq 'dragging' -and $null -ne (Presentation).workspace_update.drag.group} 'Toolbar did not reach shared floating placement'
    $heldUpdate=(Presentation).workspace_update
    $model=Model;$canvas=(Control 'drawing-canvas').Current.BoundingRectangle
    $gripDestination=Floating-Point $gripDestination $heldUpdate.drag.group.bounds $model.layout.work_area ($canvas.Width/$model.layout.viewport[0])
    Move-To $gripDestination
    Wait-Until {
        $update=(Presentation).workspace_update
        (Gesture).phase -eq 'dragging' -and $update.revision -gt $heldUpdate.revision -and $null -ne $update.drag.group -and $null -eq $update.drag.drop_hint
    } 'Toolbar preview did not reach free workspace'
    $releasedAfter=(Presentation).workspace_update.revision
    [CapyRowPointer]::Up()
    Wait-Until {(Gesture).phase -eq 'idle' -and (Floating-Toolbar (Model) $releasedAfter)} 'Toolbar grip did not commit a floating panel'
    Drifting-Taps
    $destination=Point $toolbarEraser
    $script:case='floating-early';Early-Motion $toolbarPen $destination
    $script:case='floating-release';Held-Release $toolbarPen
    $script:case='floating-drag';Held-Drag $toolbarPen $destination
    WindowCommand 'undo_workspace'
    Wait-Until {(Layout) -eq $before} 'One Undo did not restore the toolbar dock'
    $script:case='zen-visibility'
    $before=Settled-Layout
    Toggle-Zen
    Wait-Until {(Model).chrome_hidden} 'Zen did not hide chrome'
    Intact $before
    Toggle-Zen
    Wait-Until {!(Model).chrome_hidden} 'Zen did not restore chrome'
    Intact $before
    Check-ColumnEarly
    $destination=Point 'drawing-canvas'
    $script:case='column-release';Held-Release 'column-icon-sizes'
    $script:case='column-drag';Held-Drag 'column-icon-sizes' $destination
    $script:case='column-cancel';Held-Drag 'column-icon-sizes' $destination -Cancel
    $script:case='toolbar-drawer'
    if(Find 'column-icon-properties'){
        $at=Point 'column-icon-properties'
        [CapyRowPointer]::RightClick($at.x,$at.y)
        Invoke 'Expand column' -Name
    }
    $target=@{group=$null}
    Wait-Until {$target.group=@((Model).layout.groups|Where-Object {$_.panels -contains 'properties'})[0];$null -ne $target.group} 'Properties column did not expand for toolbar placement'
    $group=$target.group
    $at=Point ("group-grip-"+$group.id)
    [CapyRowPointer]::RightClick($at.x,$at.y)
    (Control 'Add Toolbar' -Name).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    (Control 'Tools toolbar' -Name -Type ([System.Windows.Automation.ControlType]::MenuItem)).GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Wait-Until {@((Model).layout.groups|Where-Object {$_.id -eq $group.id -and $_.panels -contains 'toolbar'}).Count -eq 1} 'Group menu did not place Tools in the column'
    $at=Point 'panel-tab-toolbar'
    [CapyRowPointer]::RightClick($at.x,$at.y)
    Collapse-Column
    Wait-Until {$null -ne (Find 'column-icon-toolbar')} 'Toolbar context did not collapse its column'
    Use-Drawers 'column-icon-toolbar'
    Start-Sleep -Milliseconds 300
    Tap 'column-icon-toolbar'
    Wait-Until {$null -ne (Find 'drawer-panel-toolbar')} 'Collapsed toolbar did not open its contents'
    Drifting-Taps
    $destination=Point $toolbarEraser
    $script:case='drawer-early';Early-Motion $toolbarPen $destination
    $script:case='drawer-release';Held-Release $toolbarPen
    $script:case='drawer-drag';Held-Drag $toolbarPen $destination
    $script:case='nested-drawer'
    # History dismisses transient drawers but retains attached group panels.
    # Reopen only when the current native presentation actually needs it.
    $null=Point 'column-icon-toolbar'
    if(!(Find 'drawer-panel-toolbar')){Tap 'column-icon-toolbar'}
    Wait-Until {$null -ne (Find 'drawer-panel-toolbar')} 'Toolbar contents did not return after workspace history'
    $toolbar=@((Model).panels|Where-Object id -eq 'toolbar')[0]
    $color=@($toolbar.tiles|Where-Object {$_.control.kind -eq 'color'})[0]
    Tap ('tile-toolbar-'+$color.id)
    Wait-Until {$null -ne (Model).state.customization.drawer -and $null -ne (Find 'tool-drawer')} 'Color tile did not open its nested tool drawer'
    if(!@((Model).state.customization.column_drawers).Count){throw 'Opening a nested tool drawer discarded its toolbar column drawer'}
    # The color drawer can cover the other tiles. Its exposed origin remains
    # a tile source; holding it must not activate the ordinary close toggle.
    Held-Release ('tile-toolbar-'+$color.id)
    if($null -eq (Model).state.customization.drawer){throw 'Held release activated the nested drawer origin'}
    $script:case='held-blur';Held-Blur ('tile-toolbar-'+$color.id)
    }
    if((Model).state.document_file.modified){throw 'Workspace gestures unexpectedly modified the drawing'}
    [CapyRowPointer]::Dispose()
    $closeAttempted=$true
    & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -Action Close
    if((Get-Item -LiteralPath $stderr).Length){throw 'Native stderr requires review'}
    if($ColumnEarlyOnly){
        @{device=$Device;theme=$Theme;scope='column-early-only';early_rejection='passed';layout_preserved='passed';zero_exit='passed'}|ConvertTo-Json
        return
    }
    [pscustomobject]@{device=$Device;column_mode=$ColumnMode;canvas_cursor='passed';short_click='passed';drifting_taps='passed';early_rejection='passed';hold_release_menu='passed';same_contact_drag='passed';immediate_grip='passed';native_cancellation='passed';one_step_undo_redo='passed';collapsed_icons='passed';floating_tiles='passed';divider_tiles='passed';disabled_commands='passed';drawer_tiles='passed';nested_drawer='passed';zen_visibility='passed';divider_keyboard='passed';held_blur='passed';native_submenu='passed';zero_exit='passed';scope='OS-delivered synthetic input; physical devices, full presentation matrix and timing remain separate'}|ConvertTo-Json
}catch{
    $failure=$_
    try{Model|ConvertTo-Json -Depth 90|Set-Content (Join-Path $run 'failure-model.json')}catch{}
    @{case=$script:case;error=$failure.ToString();gesture=(Gesture)}|ConvertTo-Json -Depth 10|Set-Content (Join-Path $run 'failure.json')
    if($review -and !$review.HasExited){
        & (Join-Path $PSScriptRoot 'inspect-window.ps1') -TraceDirectory $CapyTraceDirectory -ProcessId $review.Id -WindowHandle $drawing.Handle.ToInt64() -Output (Join-Path $run 'failure.png') -ClientOnly *> (Join-Path $run 'failure-window.json')
    }
    throw $failure
}finally{
    [CapyRowPointer]::Dispose()
    try{
        if(!$closeAttempted -and $review -and !$review.HasExited){
            if(!$drawing){throw 'Owned drawing window unavailable during failure cleanup'}
            $closeAttempted=$true
            & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawing.Handle.ToInt64() -Action Close
        }
    }catch{
        try{[IO.File]::WriteAllText((Join-Path $run 'cleanup-failure.txt'),($_|Out-String))}catch{}
    }
    Exit-CapyEnvironment
}
