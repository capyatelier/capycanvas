param([Parameter(Mandatory)][string]$Executable,[ValidateSet('dark','light','panel-dark','panel-light')][string]$Theme='dark')
$ErrorActionPreference='Stop'
$panelOnly=$Theme.StartsWith('panel-');if($panelOnly){$Theme=$Theme.Substring(6)}
. (Join-Path $PSScriptRoot 'CapyUia.ps1')
$CapyCacheModel=$true
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class CapyEditorWindow {
 [StructLayout(LayoutKind.Sequential)] public struct Rect {public int left,top,right,bottom;}
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window,out Rect rect);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr window,uint message,IntPtr wParam,IntPtr lParam);
}
'@
if(!('CapyRowPointer' -as [type])){Add-Type -Path (Join-Path $PSScriptRoot 'RowPointerDriver.cs')}
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$directory=Split-Path -Parent $Executable
$run=Join-Path $repo ('artifacts/windows/editor/'+[Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($run)|Out-Null
function WindowCommand([string]$Id){
    Wait-Until {$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::MenuItem)).Count -eq 0} 'Previous native menu remained visible'
    Start-Sleep -Milliseconds 250
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'window';Invoke $Id
}
function Toolbar([string]$Id){(Model).panels|Where-Object id -eq $Id}
function ToolbarContext([string]$Id){
    Wait-Until {$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::MenuItem)).Count -eq 0} 'Previous native menu remained visible'
    Start-Sleep -Milliseconds 250
    (Control $Id).SetFocus();[CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x10),0x79)
}
function Edit([string]$Id,[string]$Value){(Control $Id).GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value)}
function DialogButton([string]$Id,[string]$Name){
    $dialog=Control $Id;$found=@{item=$null}
    $buttonMatch=[System.Windows.Automation.AndCondition]::new(
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$Name),
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button))
    Wait-Until {$found.item=$dialog.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$buttonMatch);$null -ne $found.item} "Missing dialog button $Name"
    $found.item
}
function InvokeDialog([string]$Id,[string]$Name){(DialogButton $Id $Name).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}
function Set-Viewport {
    # Match Chrome's integer CSS viewport at the actual monitor scale. Client
    # and non-client dimensions differ, so adjust the window by the measured
    # canvas delta instead of assuming a fixed frame thickness.
    for($attempt=0;$attempt -lt 3;$attempt++){
        $scale=[CapyRowPointer]::GetDpiForWindow($drawingWindow)/96.
        $canvas=(Control 'drawing-canvas').Current.BoundingRectangle
        $dx=[Math]::Round(986*$scale-$canvas.Width);$dy=[Math]::Round(658*$scale-$canvas.Height)
        if([Math]::Abs($dx) -lt 1 -and [Math]::Abs($dy) -lt 1){return}
        $window=[CapyEditorWindow+Rect]::new()
        if(![CapyEditorWindow]::GetWindowRect($drawingWindow,[ref]$window)){throw 'Cannot measure review window'}
        & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawingWindow.ToInt64() -Action Resize -Width ($window.right-$window.left+$dx) -Height ($window.bottom-$window.top+$dy)
        Start-Sleep -Milliseconds 350
    }
    throw 'Native viewport did not match the Chrome fixture'
}
function Capture([string]$Name){
    & (Join-Path $PSScriptRoot 'inspect-window.ps1') -TraceDirectory $CapyTraceDirectory -ProcessId $review.Id -WindowHandle $drawingWindow.ToInt64() -Output (Join-Path $run ($Name+'.png')) -ClientOnly -CaptureOnly:($Name -ne 'failure') *> (Join-Path $run ($Name+'.json'))
    $scale=[CapyRowPointer]::GetDpiForWindow($drawingWindow)/96.
    $canvas=(Control 'drawing-canvas').Current.BoundingRectangle
    $origin=[CapyRowPointer+Point]::new()
    if(![CapyRowPointer]::ClientToScreen($drawingWindow,[ref]$origin)){throw 'Cannot locate client origin'}
    $bitmap=[Drawing.Bitmap]::new((Join-Path $run ($Name+'.png')))
    try{
        [IO.File]::WriteAllText((Join-Path $run ($Name+'-metrics.json')),(@{
            viewport=@(($canvas.Width/$scale),($canvas.Height/$scale));scale=$scale;
            viewport_origin_physical=@(($canvas.Left-$origin.x),($canvas.Top-$origin.y));
            client_capture=@($bitmap.Width,$bitmap.Height);camera=(Model).state.camera
        }|ConvertTo-Json))
    }finally{$bitmap.Dispose()}
}
function Command([string]$Id){(Model).state.commands|Where-Object id -eq $Id}
function Set-Zen {
    $button=Find (Command 'zen_mode').label -Name -Type ([System.Windows.Automation.ControlType]::Button)
    if($button){$button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}
    else{(Control 'drawing-canvas').SetFocus();[CapyRowPointer]::Key([uint32]$review.Id,0x09)}
}
function Check-Rect($Control,$Box,[double]$X=0,[double]$Y=0){
    $origin=[CapyRowPointer+Point]::new()
    if(![CapyRowPointer]::ClientToScreen($drawingWindow,[ref]$origin)){throw 'Cannot locate client origin'}
    $scale=[CapyRowPointer]::GetDpiForWindow($drawingWindow)/96.
    $actual=$Control.Current.BoundingRectangle
    $expected=@(($origin.x+($X+$Box.x)*$scale),($origin.y+($Y+$Box.y)*$scale),($Box.width*$scale),($Box.height*$scale))
    $values=@($actual.Left,$actual.Top,$actual.Width,$actual.Height)
    for($i=0;$i -lt 4;$i++){
        if([Math]::Abs($values[$i]-$expected[$i]) -gt 2){throw "Native bounds differ from Core: $($Control.Current.AutomationId) [$values] vs [$expected]"}
    }
}
function Check-Editor {
    $model=Model
    foreach($group in $model.layout.groups){
        $panel=$model.panels|Where-Object id -eq $group.active
        if($group.tabs_visible){
            $first=$group.panels[0];$tab=Control "panel-tab-$first"
            $measure=$model.panel_measurements|Where-Object panel -eq $first
            Check-Rect $tab @{x=0;y=0;width=$measure.tab_widths[0];height=36} $group.bounds.x $group.bounds.y
            Check-Rect (Control "group-grip-$($group.id)") @{x=($group.bounds.width-20);y=0;width=20;height=36} $group.bounds.x $group.bounds.y
        }
        if($group.tiles){
            for($i=0;$i -lt $panel.tiles.Count;$i++){
                if($panel.tiles[$i].control.kind -eq 'divider'){continue}
                $tile=Control $(if($panel.tiles[$i].component){"toolbar-component-$($panel.tiles[$i].id)"}else{"tile-$($panel.id)-$($panel.tiles[$i].id)"})
                $tabHeight=if($group.tabs_visible){36}else{0}
                Check-Rect $tile $group.tiles.tiles[$i] $group.bounds.x ($group.bounds.y+$tabHeight)
            }
        }
    }
}
function Check-Zen {
    $model=Model
    if(!$model.state.workspace.zen_mode -or !$model.chrome_hidden){throw 'Full Zen projection differs from the shared model'}
    $elements=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
    foreach($element in $elements){
        $id=$element.Current.AutomationId
        if(($id -match '^(tile-|panel-tab-|group-grip-|zen-tile-|application-menu-)' -or $id -in @('settings-button','application-menus')) -and !$element.Current.IsOffscreen){throw "Full Zen retained visible chrome: $id"}
    }
    if([bool](Find 'zen-capy' -Visible) -ne [bool]$model.keep_zen_button){throw 'Full Zen Capy visibility differs'}
    Wait-Until {!(Find 'canvas-view-info' -Visible)} 'Full Zen retained the canvas footer'
}
function Check-Header {
    $scale=[CapyRowPointer]::GetDpiForWindow($drawingWindow)/96.
    $menu=(& (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Window' -Inspect).Current.BoundingRectangle
    $settings=(Control 'settings-button' -Type ([System.Windows.Automation.ControlType]::Button)).Current.BoundingRectangle
    $points=@(
        @{x=$menu.Left+$menu.Width/2;y=$menu.Top+$menu.Height/2;expected=1;name='Window menu'},
        @{x=$settings.Left+$settings.Width/2;y=$settings.Top+$settings.Height/2;expected=1;name='Preferences'},
        @{x=$menu.Right+11*$scale;y=$menu.Top+$menu.Height/2;expected=2;name='unused header space'}
    )
    foreach($entry in $points){
        $x=[int]$entry.x;$y=[int]$entry.y
        $point=[IntPtr](([int64]($y -band 65535) -shl 16) -bor ($x -band 65535))
        if([CapyEditorWindow]::SendMessage($drawingWindow,0x84,[IntPtr]::Zero,$point).ToInt64() -ne $entry.expected){
            throw "Incorrect native titlebar hit region for $($entry.name)"
        }
    }
}
function Preferences {
    if(Find 'settings-button' -Visible){Invoke 'settings-button'}
    else { & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'edit';Invoke 'settings' }
    Control 'Preferences' -Name -Type ([System.Windows.Automation.ControlType]::Window)
}
function Close-Preferences($Dialog){
    (Control 'CloseButton' -Within $Dialog).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Until {$null -eq (Find 'Preferences' -Name -Type ([System.Windows.Automation.ControlType]::Window)) -and (Control 'drawing-canvas').Current.IsEnabled} 'Preferences did not release canvas'
}

try{
    Enter-CapyEnvironment
    $env:CAPY_STORAGE_DIR=Join-Path $run 'profile'
    $env:CAPY_TRACE_UI='1';$env:CAPY_SMOKE_TEST='1';$env:CAPY_TEST_DISPLAY='1';$env:CAPY_TEST_PRIMARY='1'
    if($panelOnly){[IO.File]::WriteAllText((Settings-File),(@{language=@{Explicit='en'};theme=$Theme}|ConvertTo-Json -Depth 4))}
    $stderr=Join-Path $run 'stderr.log'
    $review=Start-Process -FilePath $Executable -WorkingDirectory $directory -WindowStyle Hidden -PassThru -RedirectStandardError $stderr
    $null=$review.Handle
    [IO.File]::WriteAllText((Join-Path $repo 'artifacts/windows/editor-review.json'),(@{process_id=$review.Id;run=$run}|ConvertTo-Json))
    Write-Output "Owned editor review $($review.Id)"
    $native=@{window=$null}
    Wait-Canvas {$native.window=Owned-DrawingWindow $review;$null -ne $native.window -and (Review-Ready)} 'Review did not start' 45
    [CapyRowPointer]::SetThreadDpiAwarenessContext([IntPtr](-4))|Out-Null
    $root=$native.window.Root;$drawingWindow=$native.window.Handle
    Wait-Until {(Model).windows_workspace.ready -and !(Model).windows_workspace.busy} 'Workspace startup did not complete' 45
    if((Model).windows_workspace.id -ne 'builtin:workspace:illustrator'){
        $switch=Find 'workspace-switch-builtin:workspace:illustrator'
        if(!$switch){Invoke 'header-workspace-menu';$switch=Control 'Paint' -Name -Type ([System.Windows.Automation.ControlType]::MenuItem)}
        $switch.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
        Wait-Until {(Model).windows_workspace.id -eq 'builtin:workspace:illustrator' -and !(Model).windows_workspace.busy} 'Paint workspace did not open' 20
    }
    # Open secondary tools when the workspace keeps them in a collapsed column.
    if(Find 'column-icon-brushes'){Invoke 'column-icon-brushes'}
    Wait-Until {@((Model).layout.groups|Where-Object active -eq 'brushes').Count -eq 1} 'Secondary tools did not open'
    Set-Viewport
    Wait-Until {@((Model).panel_measurements|Where-Object {$_.panel -eq 'brushes' -and $_.content_height -gt 0 -and $_.content_height -ne 320}).Count -eq 1} 'Native content measurements did not reach Core'
    Start-Sleep -Milliseconds 400
    $model=Model
    foreach($panel in @('toolbar','brushes','tool_settings','color','navigator','properties','layers','commands')){
        if(@($model.layout.groups|Where-Object active -eq $panel).Count -ne 1){throw "Default editor does not show $panel"}
    }
    if(Find 'Drawing tool' -Name){throw 'Temporary tool chooser survived the full toolbar'}
    Check-Editor
    Check-Header
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'view';Invoke 'fit_canvas'
    Wait-Until {
        foreach($layer in (Model).state.layers){
            $thumbnail=Find "layer-$($layer.id)-thumbnail"
            if(!$thumbnail -or $thumbnail.Current.ItemStatus -ne 'Ready'){return $false}
        }
        $true
    } 'Initial layer thumbnails did not reach the native controls' 20
    (Control 'drawing-canvas').SetFocus()
    Start-Sleep -Milliseconds 350
    Capture 'editor-dark'
    [IO.File]::WriteAllText((Join-Path $run 'editor-model.json'),($model|ConvertTo-Json -Depth 100))
    $measured=$model.panel_measurements|ConvertTo-Json -Compress
    Start-Sleep -Milliseconds 600
    if(((Model).panel_measurements|ConvertTo-Json -Compress) -ne $measured){throw 'Native measurements did not settle'}
    & (Join-Path $PSScriptRoot 'exercise-tools.ps1') -ProcessId $review.Id -StateFile (State-File) -OutputDirectory $run
    if($panelOnly){
        Capture ('tools-panel-'+$Theme)
        & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawingWindow.ToInt64() -Action Close -DiscardUnsaved
        @{theme=$Theme;tool_controls='passed'}|ConvertTo-Json|Set-Content (Join-Path $run 'results.json')
        return
    }
    $normal=(Model).layout|ConvertTo-Json -Compress -Depth 70
    $retained=(Control 'drawing-canvas').GetRuntimeId() -join ':'
    $generation=(Model).windows_gpu_generation
    $null=Control 'canvas-view-info' -Arranged
    Set-Zen
    Wait-Until {(Model).chrome_hidden} 'Full Zen did not hide workspace chrome'
    Check-Zen
    Capture 'zen-dark'
    & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawingWindow.ToInt64() -Action Resize -Width 900 -Height 720
    Start-Sleep -Milliseconds 400
    Check-Zen
    if(((Control 'drawing-canvas').GetRuntimeId() -join ':') -ne $retained -or (Model).windows_gpu_generation -ne $generation){throw 'Zen resize replaced the native canvas or its device'}
    Capture 'zen-narrow'
    Set-Viewport
    Set-Zen
    Wait-Until {!(Model).chrome_hidden} 'Leaving Zen did not restore workspace'
    Wait-Until {((Model).layout|ConvertTo-Json -Compress -Depth 70) -eq $normal} 'Zen changed saved workspace geometry'
    Check-Editor
    $dialog=Preferences
    (Control 'Color theme' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    (Control 'Light' -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until {(Model).state.theme -eq 'light'} 'Light theme did not apply'
    Close-Preferences $dialog
    Start-Sleep -Milliseconds 400
    Check-Editor
    Check-Header
    Capture 'editor-light'
    Set-Zen
    Wait-Until {(Model).chrome_hidden} 'Light full Zen did not activate'
    Start-Sleep -Milliseconds 300
    Check-Zen
    Capture 'zen-light'
    if((Model).keep_zen_button){(Control 'zen-capy').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}else{Set-Zen}
    Wait-Until {!(Model).chrome_hidden -and !(Model).state.workspace.zen_mode} 'Zen Capy did not leave Zen'
    & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $drawingWindow.ToInt64() -Action Close -DiscardUnsaved
    if((Get-Item -LiteralPath $stderr).Length){throw 'Native stderr requires inspection'}
    [pscustomobject]@{full_editor='passed';titlebar_hit_regions='passed';core_rectangles='passed';native_measurements='passed';tools='passed';full_zen='passed';zen_activation='passed';retained_canvas_resize='passed';restored_workspace='passed';themes='passed';zero_exit='passed';scope='native projection; complete visual and physical input acceptance remain separate'}|ConvertTo-Json
}catch{
    if($review -and !$review.HasExited){try{Capture 'failure'}catch{}}
    [IO.File]::WriteAllText((Join-Path $run 'failure.txt'),($_|Out-String)+$_.ScriptStackTrace);throw
}finally{
    Exit-CapyEnvironment
}
