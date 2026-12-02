param([Parameter(Mandatory)][string]$Executable,[ValidateSet('Pointer','Automation')][string]$InputMode='Pointer')
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'CapyUia.ps1')
$CapyCacheModel=$true
Add-Type -Path (Join-Path $PSScriptRoot 'RowPointerDriver.cs')
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$directory=Split-Path -Parent $Executable
$run=Join-Path $repo ('artifacts/windows/new-features/'+[Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($run)|Out-Null

function At([string]$Id) {
    $ready=@{box=$null}
    Wait-Until {$c=Find $Id;if(!$c -or $c.Current.IsOffscreen){return $false};$ready.box=$c.Current.BoundingRectangle;return $ready.box.Width -gt 0 -and $ready.box.Height -gt 0} "Unarranged $Id"
    @{x=[int]($ready.box.X+$ready.box.Width/2);y=[int]($ready.box.Y+$ready.box.Height/2)}
}
function Tap([string]$Id,[string]$Device='mouse') {
    if($Id -match '^header-item-(\d+)$'){
        $entry=[int]$Id.Substring('header-item-'.Length);$zone=-1
        for($i=0;$i -lt 3;$i++){if(@((Model).header.model.zones[$i]|Where-Object id -eq $entry).Count){$zone=$i;break}}
        Wait-Until {(Find $Id) -or (Find ('header-overflow-'+$zone))} "Header item $entry did not arrange"
        if(!(Find $Id)){Invoke ('header-overflow-'+$zone);$Id='header-overflow-item-'+$entry}
    }
    if($InputMode -eq 'Automation'){
        $control=Control $Id
        if(!$control.Current.IsKeyboardFocusable){$control=$control.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::IsKeyboardFocusableProperty,$true))}
        if(!$control){throw "No accessible button for $Id"}
        Wait-Until {$control.Current.IsEnabled} "Disabled $Id" 120
        $pattern=$null
        if($control.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
        elseif($control.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){$pattern.Toggle()}
        else{throw "No action for $Id"}
        Start-Sleep -Milliseconds 250;return
    }
    Wait-Canvas {(Control $Id).Current.IsEnabled -and (Model).brush_ready} "Disabled $Id" 120
    $null=[CapyRowPointer]::SetForegroundWindow($ownedDrawing.Handle);Start-Sleep -Milliseconds 100
    $at=At $Id;[CapyRowPointer]::Down($Device,$at.x,$at.y);Start-Sleep -Milliseconds 60;[CapyRowPointer]::Up();Start-Sleep -Milliseconds 240
}
function HeaderId([string]$Kind,[string]$Value) {
    $entry=@((Model).header.model.zones|ForEach-Object {$_}|Where-Object {$_.item.control.$Kind -eq $Value})[0]
    if(!$entry){throw "Header lacks $Kind=$Value"};'header-item-'+$entry.id
}
function Drawer([string[]]$Panels) {
    Wait-Until {$d=(Model).state.customization.drawer; $d -and (@($d.columns|ForEach-Object {$_}) -join ',') -eq ($Panels -join ',')} "Wrong drawer: $Panels"
    foreach($panel in $Panels){$null=Control ('drawer-panel-'+$panel)}
}
function Swipe([int]$Id,[int]$Dx,[string]$Device) {
    $row=(Control "layer-row-$Id" -Arranged).Current.BoundingRectangle
    $at=if($Dx -lt 0){At "layer-$Id-name"}else{@{x=[int]($row.Left+12);y=[int]($row.Top+$row.Height/2)}}
    $before=@((Model).state.layers|Where-Object id -eq $Id)[0]
    [CapyRowPointer]::Down($Device,$at.x,$at.y)
    for($i=1;$i -le 8;$i++){[CapyRowPointer]::Move([int][Math]::Min([Math]::Max(($at.x+[int]($Dx*$i/8)),$row.Left+4),$row.Right-4),$at.y);Start-Sleep -Milliseconds 20}
    [CapyRowPointer]::Up();Start-Sleep -Milliseconds 200
    @{id=$Id;dx=$Dx;device=$Device;point=$at;row=$row.ToString();before=$before;after=@((Model).state.layers|Where-Object id -eq $Id)[0];gesture=(Control 'layer-list').Current.ItemStatus}|ConvertTo-Json -Depth 12 -Compress|Add-Content (Join-Path $run 'swipe-input.jsonl')
}
function Preference([string]$Title){@((Model).preferences.pages.groups.rows|Where-Object title -eq $Title)[0]}
function Preference-Switch([string]$Title){Control $Title -Name -Type ([System.Windows.Automation.ControlType]::Button)}
function Check-InputPreferences {
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Edit'
    Invoke 'Preferences' -Name;Invoke 'Pen & Mouse' -Name
    Wait-Until {$null -ne (Find 'Cursor shape' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox))} 'Cursor shape setting missing'
    $expected=@((Preference 'Cursor shape').kind.options)
    foreach($index in 0..($expected.Count-1)){
        (Control 'Cursor shape' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
        (Control $expected[$index] -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        Wait-Until {(Preference 'Cursor shape').kind.selected -eq $index} 'Cursor choice did not apply';Start-Sleep -Milliseconds 200
    }
    if((Preference 'Brush outline').kind.selected -ne 1){throw 'Brush outline does not hide while painting by default'}
    $outlines=@((Preference 'Brush outline').kind.options)
    foreach($index in @(2,0,1)){
        (Control 'Brush outline' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
        (Control $outlines[$index] -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        Wait-Until {(Preference 'Brush outline').kind.selected -eq $index} 'Brush outline choice did not apply';Start-Sleep -Milliseconds 200
    }
    if(!(Preference 'Use Windows stroke prediction').kind.active -or (Preference 'Prediction amount').enabled){throw 'Native prediction defaults differ'}
    (Preference-Switch 'Use Windows stroke prediction').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Wait-Until {!(Preference 'Use Windows stroke prediction').kind.active -and (Preference 'Prediction amount').enabled} 'Shared prediction fallback did not enable'
    (Preference-Switch 'Use Windows stroke prediction').GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    (Control 'Cursor shape' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    (Control $expected[0] -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Capture 'input-preferences' -WithModel
    $dialog=Control 'Preferences' -Name -Type ([System.Windows.Automation.ControlType]::Window)
    (Control 'CloseButton' -Within $dialog).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Until {!(Model).preferences} 'Input preferences did not close'
    Write-Output 'PASS: All cursor shapes and brush outline choices, native/shared prediction preferences'
}
function Set-Theme([string]$Theme) {
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Edit'
    Invoke 'Preferences' -Name
    Wait-Until {$null -ne (Find 'Color theme' -Name)} 'Preferences missing'
    (Control 'Color theme' -Name -Type ([System.Windows.Automation.ControlType]::ComboBox)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    (Control $Theme -Name -Type ([System.Windows.Automation.ControlType]::ListItem)).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Wait-Until {(Model).state.theme -eq $Theme.ToLowerInvariant()} 'Theme did not apply'
    $dialog=Control 'Preferences' -Name -Type ([System.Windows.Automation.ControlType]::Window)
    (Control 'CloseButton' -Within $dialog).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Wait-Until {!(Find 'Color theme' -Name)} 'Preferences did not close'
    $null=[CapyRowPointer]::SetForegroundWindow($ownedDrawing.Handle);Start-Sleep -Milliseconds 200
}
try {
    Enter-CapyEnvironment
    $env:CAPY_STORAGE_DIR=Join-Path $run 'profile';$env:CAPY_TRACE_UI='1'
    $stderr=Join-Path $run 'stderr.log'
    $review=Start-Process -FilePath $Executable -WorkingDirectory $directory -WindowStyle Hidden -PassThru -RedirectStandardError $stderr
    $null=$review.Handle
    Write-Output "Owned feature review $($review.Id): $run"
    Wait-Canvas {$script:ownedDrawing=Owned-DrawingWindow $review;$null -ne $ownedDrawing -and (Review-Ready) -and !(Model).windows_workspace.busy} 'Feature review did not start' 90
    $root=$ownedDrawing.Root
    $null=[CapyRowPointer]::SetThreadDpiAwarenessContext([IntPtr](-4));$null=[CapyRowPointer]::SetForegroundWindow($ownedDrawing.Handle)
    [CapyRowPointer]::Initialize([uint32]$review.Id)
    Check-InputPreferences
    $switch=Find 'workspace-switch-builtin:workspace:painter'
    if(!$switch -or $switch.Current.IsOffscreen){Invoke 'header-workspace-menu';$switch=Control 'Sketch' -Name -Type ([System.Windows.Automation.ControlType]::MenuItem)}
    $switch.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Wait-Until {(Model).windows_workspace.id -eq 'builtin:workspace:painter' -and !(Model).windows_workspace.busy} 'Sketch did not open'
    $brush=HeaderId 'command' 'drawing_brush';$sculpt=HeaderId 'command' 'sculpt';$eraser=HeaderId 'command' 'eraser'
    $filters=HeaderId 'panel' 'adjustments';$layers=HeaderId 'panel' 'layers'
    Tap $brush;Drawer @('brush_sets','tools','tool_settings')
    $sets=@((Model).state.tool_panels.brush_sets.groups)
    if(($sets.label -join ',') -ne 'Pen,Pencil,Pastel,Paint,Watercolor,Oil paint,Airbrush'){throw 'Brush categories differ from shared reference'}
    foreach($pair in @(@('mouse','pencil'),@('touch','pastel'),@('pen','paintbrush'))){
        $choice=$sets|Where-Object {$_.icon -eq $pair[1] -or $_.label -eq $(switch($pair[1]){'pencil'{'Pencil'};'pastel'{'Pastel'};default{'Paint'}})}|Select-Object -First 1
        Tap ('brush-set-'+$choice.icon) $pair[0];Drawer @('brush_sets','tools','tool_settings')
        $preset=(Model).state.tool_panels.tools.subtools[0].preview
        Tap 'tool-subtool-0' $pair[0];Wait-Until {(Model).state.brush.preset -eq $preset} 'Subtool did not activate'
    }
    $drawing=(Model).state.brush.preset
    foreach($theme in @('Light','Dark')){Set-Theme $theme;Tap $brush;if(!(Model).state.customization.drawer){Tap $brush};Drawer @('brush_sets','tools','tool_settings');Capture ('brush-'+$theme.ToLowerInvariant()) -WithModel}
    Tap $sculpt 'pen';Drawer @('sculpt_sets','tools','tool_settings')
    foreach($device in @('mouse','touch','pen')){foreach($choice in @((Model).state.tool_panels.sculpt_sets.groups)){Tap ('sculpt-set-'+$choice.icon) $device;Drawer @('sculpt_sets','tools','tool_settings')}}
    $sculptPreset=(Model).state.brush.preset;Capture 'sculpt-dark' -WithModel
    Tap $eraser 'touch';Drawer @('tool_settings');Capture 'eraser-dark' -WithModel
    $eraserChoices=(Model).state.tool_panels.tools
    if(@($eraserChoices.groups).Count -or @($eraserChoices.subtools).Count){throw 'The pinned Eraser unexpectedly exposes tool choices'}
    Tap $brush;Drawer @('brush_sets','tools','tool_settings');if((Model).state.brush.preset -ne $drawing){throw 'Drawing tool memory lost'}
    Tap $sculpt;Drawer @('sculpt_sets','tools','tool_settings');if((Model).state.brush.preset -ne $sculptPreset){throw 'Sculpt tool memory lost'}
    Write-Output "PASS: Brush/Sculpt/Eraser drawers, $InputMode input, retained tool memory"
    Tap $filters;Drawer @('filter_types','adjustments','properties')
    Wait-Until {@((Model).state.adjustments).Count -gt 1} 'Filters not loaded' 120
    $count=@((Model).state.layers).Count;$choices=@((Model).state.adjustments|Select-Object -First 2);$filterId=$null
    $i=0;foreach($device in @('mouse','touch','pen')){
        $choice=$choices[$i%2];Tap ('filter-'+$choice.id) $device
        Wait-Until {(Model).state.filter_picker.selected -eq $choice.id} 'Filter did not select'
        $current=(Model).state.layer_properties.layer
        if($null -ne $filterId -and $current -ne $filterId){throw 'Replacement changed filter identity'};$filterId=$current
        if(@((Model).state.layers).Count -ne $count+1){throw 'Replacement inserted another filter'}
        if((Control ('filter-'+$choice.id)).Current.ItemStatus -ne 'Selected'){throw 'Selected filter has no native highlight'}
        if(!(@((Model).state.layers|Where-Object drawing).Count)){throw 'Filter lost drawing target'};$i++
    }
    Tap $filters;Wait-Until {!(Model).state.customization.drawer} 'Filter drawer did not close'
    Tap $filters;Drawer @('filter_types','adjustments','properties');if((Model).state.layer_properties.layer -ne $filterId){throw 'Filter selection lost on reopen'}
    Capture 'filters-dark' -WithModel;Set-Theme 'Light';Tap $filters;Drawer @('filter_types','adjustments','properties');Capture 'filters-light' -WithModel
    Tap 'cancel-filter' 'pen';Wait-Until {!(Model).state.customization.drawer -and @((Model).state.layers).Count -eq $count} 'Cancel did not delete filter and close'
    Tap $layers;Drawer @('layers')
    $paper=@((Model).state.layers|Where-Object label -eq 'Paper')[0];Tap ('layer-'+$paper.id+'-name')
    Tap $filters;Drawer @('filter_types','adjustments','properties');Tap 'color-bucket' 'touch'
    foreach($theme in @('Light','Dark')){
        Set-Theme $theme;if(!(Model).state.customization.drawer){Tap $filters};Drawer @('filter_types','adjustments','properties')
        Wait-Until {$properties=(Model).state.layer_properties;$panel=Control 'layer-properties';$panel.Current.Name -eq $properties.title -and (Control 'properties-layer-name' -Within $panel).Current.Name -eq $properties.name -and (!$properties.layer_type -or (Control 'properties-layer-type' -Within $panel).Current.Name -eq $properties.layer_type)} 'Paper properties heading differs from shared title/name/type'
        Capture ('paper-properties-'+$theme.ToLowerInvariant()) -WithModel
    }
    if(!(Model).state.layer_properties.controls){throw 'Paper properties missing'}
    $fill=@((Model).state.layers|Where-Object id -eq $paper.id)[0]
    if($fill.has_mask -or !$fill.has_thumbnail -or $fill.content_icon -ne 'layer-paper-symbolic' -or !(Model).state.layer_tools.controls.opacity){throw 'Paper does not publish its maskless fill, Paper icon, thumbnail and opacity control'}
    Write-Output 'PASS: Filter replacement/reopen/cancel, drawing target, paper color'
    Tap $layers;Drawer @('layers')
    Wait-Until {$image=Find ('layer-'+$paper.id+'-thumbnail');$image -and $image.Current.ItemStatus -eq 'Ready'} 'Paper thumbnail did not finish' 30
    foreach($theme in @('Light','Dark')){
        Set-Theme $theme;if(!(Model).state.customization.drawer){Tap $layers};Drawer @('layers')
        Wait-Until {$image=Find ('layer-'+$paper.id+'-thumbnail');$image -and $image.Current.ItemStatus -eq 'Ready'} 'Fill thumbnail did not finish' 30
        if(!(Find ('layer-'+$paper.id+'-type-symbol'))){throw 'Fill thumbnail has no type symbol'}
        Capture ('fill-thumbnail-'+$theme.ToLowerInvariant()) -WithModel
    }
    Tap $filters;Drawer @('filter_types','adjustments','properties')
    Tap 'filter-type-fill';Tap 'filter-gradient_fill'
    Wait-Until {(Model).state.filter_picker.selected -eq 'gradient_fill'} 'Gradient did not select'
    (Control 'property-angle').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('0')
    Tap $layers;Drawer @('layers')
    foreach($theme in @('Light','Dark')){
        Set-Theme $theme;if(!(Model).state.customization.drawer){Tap $layers};Drawer @('layers')
        Wait-Until {$image=Find ('layer-'+$paper.id+'-thumbnail');$image -and $image.Current.ItemStatus -eq 'Ready'} 'Gradient thumbnail did not finish' 30
        $fill=@((Model).state.layers|Where-Object id -eq $paper.id)[0]
        if(!$fill.has_thumbnail -or $fill.content_icon -ne 'layer-gradient-symbolic' -or !(Find ('layer-'+$paper.id+'-type-symbol'))){throw 'Gradient thumbnail has no type symbol'}
        Capture ('gradient-thumbnail-'+$theme.ToLowerInvariant()) -WithModel
    }
    Write-Output 'PASS: Gradient thumbnails in both themes'
    if($InputMode -eq 'Pointer'){
        foreach($device in @('pen','touch')){
            $id=@((Model).state.layers)[0].id;Swipe $id -90 $device
            Wait-Until {$button=Find "layer-$id-swipe-delete";$button -and !$button.Current.IsOffscreen -and $button.Current.BoundingRectangle.Width -gt 60} 'Swipe did not reveal Delete'
            Capture ('swipe-'+$device) -WithModel
            $reverseModel=Model;$reverseRevision=$reverseModel.state.document_file.revision;$reverseLayer=@($reverseModel.state.layers|Where-Object id -eq $id)[0]
            Swipe $id 90 $device
            Wait-Until {$button=Find "layer-$id-swipe-delete";!$button -or $button.Current.IsOffscreen} 'Reverse swipe did not close'
            $reversed=Model;$reversedLayer=@($reversed.state.layers|Where-Object id -eq $id)[0]
            if($reversed.state.document_file.revision -ne $reverseRevision -or $reversedLayer.locked -ne $reverseLayer.locked -or $reversedLayer.alpha_locked -ne $reverseLayer.alpha_locked){throw 'Reverse swipe changed the drawing or layer lock state'}
            Swipe $id -90 $device;$escapeRevision=(Model).state.document_file.revision;[CapyRowPointer]::Key(0x1b)
            Wait-Canvas {$button=Find "layer-$id-swipe-delete";$m=Model;$drawer=$m.state.customization.drawer;(!$button -or $button.Current.IsOffscreen) -and $drawer -and (@($drawer.columns|ForEach-Object {$_}) -join ',') -eq 'layers' -and $m.state.document_file.revision -eq $escapeRevision} 'Escape did not close only the swipe while preserving the Layers drawer and drawing'
            Swipe $id -90 $device;Tap 'layer-actions' $device
            Wait-Until {$button=Find "layer-$id-swipe-delete";!$button -or $button.Current.IsOffscreen} 'Outside press did not close swipe'
            [CapyRowPointer]::Key(0x1b)
            Swipe $id -90 $device;Tap "layer-$id-swipe-delete" $device
            Wait-Until {!(@((Model).state.layers|Where-Object id -eq $id).Count)} 'Swipe Delete did not remove layer'
        }
        if(@((Model).state.layers).Count -ne 0){throw 'Final layer was not deleted'};Capture 'empty-canvas' -WithModel
        [CapyRowPointer]::Key(0x1b)
        foreach($step in 1..$count){
            & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Edit'
            Invoke 'Undo' -Name
            Wait-Until {@((Model).state.layers).Count -eq $step} 'Delete Undo did not restore layer'
        }
        Wait-Until {@((Model).state.layers).Count -eq $count} 'Delete Undo did not restore both layers'
        Write-Output 'PASS: Pen/touch swipe-delete, reversal/Escape/outside cancellation, empty document and Undo'
    }
    if($InputMode -eq 'Automation'){
        foreach($step in 1..$count){
            $id=@((Model).state.layers)[0].id;Tap ('layer-'+$id+'-name');Tap 'layer-delete'
            Wait-Until {!(@((Model).state.layers|Where-Object id -eq $id).Count)} 'Delete did not remove layer'
        }
        if(@((Model).state.layers).Count -ne 0){throw 'Final layer was not deleted'};Capture 'empty-canvas' -WithModel
        foreach($step in 1..$count){
            & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Edit'
            Invoke 'Undo' -Name
            Wait-Until {@((Model).state.layers).Count -eq $step} 'Delete Undo did not restore layer'
        }
        Write-Output 'PASS: Accessible deletion of Paper and the last layer, empty canvas and Undo'
    }
    function Filter-Fill([string]$Name){
        & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Filter'
        (Control 'Fill' -Name -Type ([System.Windows.Automation.ControlType]::MenuItem)).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
        Invoke $Name -Name
    }
    function Command-Enabled([string]$Id){[bool]((Model).state.commands|Where-Object id -eq $Id).enabled}
    $before=@((Model).state.layers).Count
    Filter-Fill 'Solid Color'
    Wait-Until {@((Model).state.layers).Count -eq $before+1} 'Filter Fill did not add a fill layer'
    if(@((Model).state.layers|Where-Object selected)[0].has_mask){throw 'A fill without a selection gained a mask'}
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Select';Invoke 'select_all'
    Wait-Until {Command-Enabled 'deselect'} 'Select All did not create a selection'
    Filter-Fill 'Gradient Fill'
    Wait-Until {@((Model).state.layers).Count -eq $before+2} 'Filter Fill did not add a fill layer from the selection'
    if(!@((Model).state.layers|Where-Object selected)[0].has_mask -or (Command-Enabled 'deselect')){throw 'A fill did not take the selection as its mask'}
    & (Join-Path $PSScriptRoot 'open-application-menu.ps1') -Root $root -Name 'Edit';Invoke 'Undo' -Name
    Wait-Until {@((Model).state.layers).Count -eq $before+1 -and (Command-Enabled 'deselect')} 'One Undo did not remove the fill and restore the selection'
    Write-Output 'PASS: Filter Fill without and with a selection, and one Undo'
    [CapyRowPointer]::Dispose()
    & (Join-Path $PSScriptRoot 'exercise-window.ps1') -ProcessId $review.Id -WindowHandle $ownedDrawing.Handle.ToInt64() -Action Close -DiscardUnsaved
    if($review.ExitCode -ne 0){throw "Native review exit code $($review.ExitCode)"}

    if((Get-Item $stderr).Length){throw 'Review stderr is not empty'}
    @{status='passed';captures=$run;input_mode=$InputMode;swipe_tested=($InputMode -eq 'Pointer');scope='Pointer mode uses guarded OS-delivered synthetic input; Automation mode checks accessible commands only. Physical digitizers are not tested.'}|ConvertTo-Json
} catch {
    $_|Out-String|Set-Content (Join-Path $run 'failure.txt');$_.ScriptStackTrace|Add-Content (Join-Path $run 'failure.txt')
    if($review){$review.Refresh();if(!$review.HasExited){try{Capture 'failure' -WithModel}catch{$_|Out-String|Set-Content (Join-Path $run 'capture-error.txt')}}};throw
} finally {
    [CapyRowPointer]::Dispose()
    Exit-CapyEnvironment
}
