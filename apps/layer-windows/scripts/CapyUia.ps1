. (Join-Path $PSScriptRoot '../../../tools/windows-vm/CapyEnvironment.ps1')
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
if(!('CapyWindowApi' -as [type])){Add-Type -TypeDefinition @"
using System;using System.Runtime.InteropServices;using System.Text;
public static class CapyWindowApi {
 [StructLayout(LayoutKind.Sequential)] public struct Rect {public int left,top,right,bottom;}
 [StructLayout(LayoutKind.Sequential)] public struct Point {public int x,y;}
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window,out Rect rect);
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr window,out Rect rect);
 [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr window,ref Point point);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent,IntPtr after,string name,string title);
 public static Rect ContentRect(IntPtr window){
   const string name="Microsoft.UI.Content.DesktopChildSiteBridge";
   var child=FindWindowEx(window,IntPtr.Zero,name,null);var bounds=new Rect();
   if(child==IntPtr.Zero||FindWindowEx(window,child,name,null)!=IntPtr.Zero||!GetWindowRect(child,out bounds))
     throw new Exception("The drawing window has no unique native XAML content bounds.");
   return bounds;
 }
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);

 [DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint owner);
 [DllImport("user32.dll")]public static extern bool PostMessage(IntPtr h,uint m,UIntPtr w,IntPtr l);
 [DllImport("user32.dll")]public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")]public static extern bool ShowWindow(IntPtr h,int n);
 [DllImport("user32.dll")]public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr SendMessageTimeout(IntPtr h,uint m,UIntPtr w,IntPtr l,uint f,uint t,out UIntPtr r);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr SendMessageTimeout(IntPtr h,uint m,UIntPtr w,StringBuilder l,uint f,uint t,out UIntPtr r);
 public static void Path(IntPtr h,string s){UIntPtr r;SendMessageTimeout(h,0xB1,UIntPtr.Zero,new IntPtr(-1),2,2000,out r);SendMessageTimeout(h,0x303,UIntPtr.Zero,IntPtr.Zero,2,2000,out r);foreach(char c in s)SendMessageTimeout(h,0x102,new UIntPtr(c),IntPtr.Zero,2,2000,out r);var actual=new StringBuilder(32768);SendMessageTimeout(h,13,new UIntPtr((uint)actual.Capacity),actual,2,2000,out r);if(actual.ToString()!=s)throw new Exception("Picker path mismatch");}
}
"@}
$CapyScripts=$PSScriptRoot
$CapyWaitSeconds=8
$CapyEach=$null
$CapyFind='prefer-visible'
$CapyPopups=$false
$CapyTraceDirectory=$null
$CapyStateFile=$null
$CapyCacheModel=$false
$CapyCaptureDelay=0
$CapyTrace=$null
$CapyEnvironment=$null

function Sta([scriptblock]$Script,[object[]]$Arguments=@()){
 $shell=[powershell]::Create();$shell.Runspace=[runspacefactory]::CreateRunspace();$shell.Runspace.ApartmentState='STA';$shell.Runspace.Open()
 try{$null=$shell.AddScript('Add-Type -AssemblyName System.Windows.Forms,System.Drawing').AddStatement().AddScript($Script);foreach($a in $Arguments){$null=$shell.AddArgument($a)};$result=$shell.Invoke();if($shell.HadErrors){throw ($shell.Streams.Error|Out-String)};$result}
 finally{$shell.Runspace.Dispose();$shell.Dispose()}
}

function Wait-Scale{if($env:CAPY_WAIT_SCALE){[double]$env:CAPY_WAIT_SCALE}else{1}}
function Wait-CapyCondition([scriptblock]$Condition,[string]$Message,[int]$Seconds=$script:CapyWaitSeconds,[switch]$Closing,[scriptblock]$ResetBound,[switch]$Unscaled,[scriptblock]$TimeoutMessage){
    $watch=[Diagnostics.Stopwatch]::StartNew()
    do{
        if($script:CapyEach){& $script:CapyEach}
        try{if($ResetBound -and (& $ResetBound)){$watch.Restart()};if(& $Condition){return}}catch [System.Windows.Automation.ElementNotAvailableException]{}
        if($review){$review.Refresh();if($review.HasExited){if($Closing){return};throw "Owned review exited with code $($review.ExitCode): $Message"}}
        Start-Sleep -Milliseconds 50
    }while($watch.Elapsed.TotalSeconds -lt $Seconds*$(if($Unscaled){1}else{Wait-Scale}))
    if($TimeoutMessage){$Message=& $TimeoutMessage}
    throw $Message
}
function Wait-Until([scriptblock]$Condition,[string]$Message,[int]$Seconds=$script:CapyWaitSeconds,[switch]$Closing,[scriptblock]$ResetBound){
    Wait-CapyCondition $Condition $Message $Seconds -Closing:$Closing -ResetBound $ResetBound
}
function Read-CanvasProgress{
    if(!$review){return}
    $path=State-File
    if(!$path){return}
    $presentationPath=Join-Path (Split-Path -Parent $path) ((Split-Path -Leaf $path) -replace '^ui-state-','presentation-state-')
    if(![IO.File]::Exists($path) -or ![IO.File]::Exists($presentationPath)){return}
    $ui=Read-Snapshot $path
    $sample=Read-Snapshot $presentationPath
    $progress=$sample.render_progress
    if($ui.process_id -ne $review.Id -or $null -eq $ui.window_id -or $sample.process_id -ne $review.Id -or $sample.window_id -ne $ui.window_id -or !$progress){return}
    foreach($value in @($progress.owner,$progress.epoch,$progress.revision)){
        if(($value -isnot [int] -and $value -isnot [long] -and $value -isnot [uint64]) -or $value -lt 0){return}
    }
    if($progress.settled -isnot [bool] -or $progress.outstanding_work -isnot [bool]){return}
    if($null -ne $progress.content_revision){
        foreach($value in @($progress.content_owner,$progress.content_epoch,$progress.content_revision)){
            if(($value -isnot [int] -and $value -isnot [long] -and $value -isnot [uint64]) -or $value -lt 0){return}
        }
    }
    if($null -ne $sample.displayed -and (($sample.displayed -isnot [int] -and $sample.displayed -isnot [long] -and $sample.displayed -isnot [uint64]) -or $sample.displayed -lt 0)){return}
    $file=$ui.model.state.document_file
    if($null -eq $file.epoch -or $progress.epoch -ne $file.epoch -or $progress.revision -ne $file.revision){return}
    $sample
}
function Test-CanvasProgress($WaitState){
    $sample=Read-CanvasProgress;$previous=$WaitState.previous;$WaitState.previous=$sample
    if(!$sample){$WaitState.presentingWithoutWork=$false;return $false}
    $progress=$sample.render_progress;$before=$previous.render_progress
    $same=$previous -and $previous.process_id -eq $sample.process_id -and $previous.window_id -eq $sample.window_id -and $before.owner -eq $progress.owner -and $before.epoch -eq $progress.epoch
    $advanced=$same -and ($progress.revision -gt $before.revision -or
        ($null -ne $progress.content_revision -and $null -ne $before.content_revision -and $progress.content_owner -eq $progress.owner -and $progress.content_epoch -eq $progress.epoch -and $progress.content_owner -eq $before.content_owner -and $progress.content_epoch -eq $before.content_epoch -and $progress.content_revision -gt $before.content_revision))
    $work=$progress.outstanding_work -or $advanced
    if($work -or !$same -or !$progress.settled){$WaitState.presentingWithoutWork=$false}
    elseif(($null -ne $sample.required -and $null -ne $previous.required -and $sample.required -gt $previous.required) -or
        ($null -ne $sample.displayed -and $null -ne $previous.displayed -and $sample.displayed -gt $previous.displayed)){$WaitState.presentingWithoutWork=$true}
    $work
}
function Wait-Canvas([scriptblock]$Condition,[string]$Message,[int]$Seconds=$script:CapyWaitSeconds,[switch]$Closing,[switch]$Unscaled){
    $canvasProgress=@{previous=$null;presentingWithoutWork=$false}
    Wait-CapyCondition $Condition $Message $Seconds -Closing:$Closing -ResetBound {Test-CanvasProgress $canvasProgress} -Unscaled:$Unscaled -TimeoutMessage {
        if($canvasProgress.presentingWithoutWork){
            $last=$canvasProgress.previous
            "Canvas kept presenting without work: required=$($last.required) displayed=$($last.displayed) revision=$($last.render_progress.revision)"
        }else{$Message}
    }
}
function Wait-CanvasStroke([scriptblock]$PaintAction){
    $strokeBefore=Model;$strokeBaseline=Read-CanvasProgress
    if(!$strokeBaseline -or $strokeBaseline.render_progress.epoch -ne $strokeBefore.state.document_file.epoch -or $strokeBaseline.render_progress.revision -ne $strokeBefore.state.document_file.revision){throw 'Stroke baseline lacks a matching renderer progress receipt'}
    & $PaintAction
    Wait-Canvas {
        $sample=Read-CanvasProgress;$model=Model;$file=$model.state.document_file
        if($file.epoch -ne $strokeBefore.state.document_file.epoch -or $model.windows_tabs.selected -ne $strokeBefore.windows_tabs.selected -or ($sample -and $sample.render_progress.owner -ne $strokeBaseline.render_progress.owner)){throw 'The drawing changed during its stroke progress wait'}
        if(!$sample){return $false}
        $progress=$sample.render_progress
        $file.revision -gt $strokeBefore.state.document_file.revision -and $null -ne $progress.content_revision -and
            $progress.content_owner -eq $strokeBaseline.render_progress.owner -and $progress.content_epoch -eq $file.epoch -and $progress.content_revision -ge $file.revision
    } 'The stroke did not commit and reach the displayed canvas'
}
function Start-CapyDebugger([Diagnostics.Process]$Process,[string]$DebuggerPath,[string]$Run,$Drawing){
    $owner=[uint32]0
    [CapyWindowApi]::GetWindowThreadProcessId($Drawing.Handle,[ref]$owner)|Out-Null
    $profile=[IO.Path]::GetFullPath($env:CAPY_STORAGE_DIR)
    $fixtureRoot=[IO.Path]::GetFullPath($Run).TrimEnd([IO.Path]::DirectorySeparatorChar)+[IO.Path]::DirectorySeparatorChar
    $context=Read-CapyFixtureContext
    $owned=@($context.windows|Where-Object {$_.process_id -eq $Process.Id -and $_.hwnd -eq $Drawing.Handle.ToInt64() -and $_.executable -eq $Process.Path})
    if(!$env:CAPY_PRIVATE_DESKTOP -or !$profile.StartsWith($fixtureRoot,[StringComparison]::OrdinalIgnoreCase) -or $owned.Count -ne 1 -or $Process.HasExited -or
        $Drawing.Handle -eq [IntPtr]::Zero -or $owner -ne $Process.Id -or $Drawing.Root.Current.ProcessId -ne $Process.Id){
        throw 'Console debugger requires the owned drawing and private fixture profile'
    }
    $DebuggerPath=(Resolve-Path -LiteralPath $DebuggerPath).Path
    $debugRun=Join-Path $Run ('debugger-'+$Process.Id)
    $symbols=Join-Path $debugRun 'symbols'
    [IO.Directory]::CreateDirectory($symbols)|Out-Null
    $debugCommands=Join-Path $debugRun 'commands.txt'
    $debugLog=Join-Path $debugRun 'debugger.log'
    @(
        ('.symfix "'+$symbols+'"')
        ('.sympath+ "'+(Split-Path -Parent $Process.Path)+'"')
        '.symopt+ 0x10'
        'sxe -c ".echo FIRST_CHANCE_AV; .exr -1; r; u @pc-0x20 L20; kv 60; gn" -c2 ".echo SECOND_CHANCE_AV; .exr -1; .ecxr; .dump /ma crash.dmp; r; u @pc-0x20 L20; kv 60; ~*kv; lmv; q" av'
        'sxe -c ".lastevent; q" epr'
        '.echo CAPY_DEBUGGER_READY'
        'g'
    )|Set-Content -LiteralPath $debugCommands
    $debugger=Start-Process -FilePath $DebuggerPath -WorkingDirectory $debugRun -WindowStyle Hidden -PassThru -ArgumentList @(
        '-p',[string]$Process.Id,'-G','-cf',('"'+$debugCommands+'"'),'-logo',('"'+$debugLog+'"')
    ) -RedirectStandardOutput (Join-Path $debugRun 'console.log') -RedirectStandardError (Join-Path $debugRun 'stderr.log')
    $null=$debugger.Handle
    try{
        Wait-Until {(Test-Path -LiteralPath $debugLog) -and (Select-String -LiteralPath $debugLog -Pattern '^CAPY_DEBUGGER_READY' -Quiet)} 'Console debugger did not attach' 30
    }catch{
        if(!$debugger.HasExited){$debugger.Kill();$null=$debugger.WaitForExit(5000)}
        throw
    }
    $debugger
}
function Read-CapyFixtureContext{Read-Snapshot $env:CAPY_FIXTURE_CONTEXT}
function Update-CapyFixtureContext([scriptblock]$Update){
    if(!$env:CAPY_FIXTURE_CONTEXT){return}
    $context=@{}
    if(Test-Path -LiteralPath $env:CAPY_FIXTURE_CONTEXT){foreach($property in (Read-CapyFixtureContext).PSObject.Properties){$context[$property.Name]=$property.Value}}
    & $Update $context
    $temporary=$env:CAPY_FIXTURE_CONTEXT+'.tmp-'+[guid]::NewGuid().ToString('N')
    $stream=[IO.FileStream]::new($temporary,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write)
    try{$bytes=[Text.UTF8Encoding]::new($false).GetBytes(($context|ConvertTo-Json -Depth 12));$stream.Write($bytes,0,$bytes.Length);$stream.Flush($true)}finally{$stream.Dispose()}
    if([IO.File]::Exists($env:CAPY_FIXTURE_CONTEXT)){[IO.File]::Replace($temporary,$env:CAPY_FIXTURE_CONTEXT,[NullString]::Value)}else{[IO.File]::Move($temporary,$env:CAPY_FIXTURE_CONTEXT)}
}
function Register-CapyFixtureWindow([Diagnostics.Process]$Process,[long]$WindowHandle,[string]$TraceDirectory){
    if(!$env:CAPY_FIXTURE_CONTEXT){return}
    $owner=[uint32]0;[CapyWindowApi]::GetWindowThreadProcessId([IntPtr]$WindowHandle,[ref]$owner)|Out-Null
    if($WindowHandle -eq 0 -or $owner -ne $Process.Id){throw 'Fixture census window is not owned by the review'}
    $executable=$Process.Path
    $context=if(Test-Path -LiteralPath $env:CAPY_FIXTURE_CONTEXT){Read-CapyFixtureContext}else{$null}
    $known=@($context.windows|Where-Object {$_.process_id -eq $Process.Id -and $_.hwnd -eq $WindowHandle})
    if($known.Count -gt 1 -or ($known.Count -eq 1 -and $known[0].executable -ne $executable)){throw 'Fixture census owner changed'}
    if(!$TraceDirectory){$TraceDirectory=if($known.Count){$known[0].trace_directory}elseif($script:CapyTraceDirectory){$script:CapyTraceDirectory}else{Split-Path -Parent $executable}}
    $entry=[ordered]@{process_id=$Process.Id;process_start_utc=$Process.StartTime.ToUniversalTime().ToString('o');hwnd=$WindowHandle;executable=$executable;trace_directory=$TraceDirectory;observed_utc=[DateTime]::UtcNow.ToString('o')}
    $registryPath=Join-Path $TraceDirectory ("windows-$($Process.Id).json")
    if(!(Test-Path -LiteralPath $registryPath) -or [IO.File]::GetLastWriteTimeUtc($registryPath) -lt $Process.StartTime.ToUniversalTime()){throw 'Fixture census requires current process window registration'}
    $registry=Read-Snapshot $registryPath
    $registered=@($registry.windows|Where-Object hwnd -eq $WindowHandle)
    if($registry.process_id -ne $Process.Id -or $registered.Count -ne 1 -or [long]$registered[0].id -le 0){throw 'Fixture census requires the registered owned drawing HWND'}
    $entry.window_id=[long]$registered[0].id
    $entry.registered_window=$registered[0]
    Update-CapyFixtureContext {
        param($context)
        $windows=@($context.windows|Where-Object {$null -ne $_})
        $old=@($windows|Where-Object {$_.process_id -eq $entry.process_id -and $_.hwnd -eq $entry.hwnd})
        if($old.Count -gt 1 -or ($old.Count -eq 1 -and ($old[0].executable -ne $entry.executable -or $old[0].trace_directory -ne $entry.trace_directory -or ($null -ne $old[0].window_id -and $old[0].window_id -ne $entry.window_id)))){throw 'Fixture census ownership changed'}
        $context.windows=@($windows|Where-Object {!($_.process_id -eq $entry.process_id -and $_.hwnd -eq $entry.hwnd)})+@($entry)
    }
}
function Record-CapyFixtureClose([int]$ProcessId,[long]$WindowHandle,[bool]$WindowOnly,[Parameter(Mandatory)][DateTime]$ProcessStartUtc,[ValidateSet('exercise-window original five-second authorization','image-rows original close_document exit30')][string]$Contract='exercise-window original five-second authorization'){
    if(!$env:CAPY_FIXTURE_CONTEXT){return}
    $entry=[ordered]@{process_id=$ProcessId;process_start_utc=$ProcessStartUtc.ToUniversalTime().ToString('o');hwnd=$WindowHandle;contract=$Contract;result='pass';window_only=$WindowOnly;completed_utc=[DateTime]::UtcNow.ToString('o')}
    Update-CapyFixtureContext {param($context);$context.closes=@($context.closes)+@($entry)}
}
function Owned-ProcessWindows([Diagnostics.Process]$Process,[long]$WindowHandle,[string]$TraceDirectory=$script:CapyTraceDirectory){
    if($Process.HasExited){return}
    $directory=$TraceDirectory
    if(!$directory){$executable=$Process.Path;if(!$executable){return};$directory=Split-Path -Parent $executable}
    $path=Join-Path $directory "windows-$($Process.Id).json"
    if(!(Test-Path -LiteralPath $path) -or [IO.File]::GetLastWriteTimeUtc($path) -lt $Process.StartTime.ToUniversalTime()){return}
    $trace=Read-Snapshot $path
    if($trace.process_id -ne $Process.Id){throw 'Window registration belongs to another process'}
    $windows=@($trace.windows|Where-Object {$null -ne $_})
    if(!$windows.Count){return}
    foreach($entry in $windows){
        if([long]$entry.hwnd -le 0 -or [long]$entry.id -le 0){throw 'Window registration has an invalid identity'}
    }
    if(@($windows|Group-Object {[long]$_.hwnd}|Where-Object Count -gt 1).Count -or @($windows|Group-Object {[long]$_.id}|Where-Object Count -gt 1).Count){throw 'Window registration has duplicate identities'}
    if($WindowHandle){
        $windows=@($windows|Where-Object {[long]$_.hwnd -eq $WindowHandle})
        if($windows.Count -ne 1){throw 'The specified window is not registered to the owned process'}
    }
    foreach($entry in $windows){
        $handle=[IntPtr][long]$entry.hwnd;$owner=[uint32]0
        [CapyWindowApi]::GetWindowThreadProcessId($handle,[ref]$owner)|Out-Null
        if($owner -ne $Process.Id){
            if($WindowHandle){throw 'The specified registered window is no longer owned by the process'}
            continue
        }
        if($entry.ready -ne $true){continue}
        $window=[System.Windows.Automation.AutomationElement]::FromHandle($handle)
        if(!$window -or $window.Current.ProcessId -ne $Process.Id -or [long]$window.Current.NativeWindowHandle -ne $handle.ToInt64()){throw 'Registered window automation ownership changed'}
        [pscustomobject]@{Root=$window;Handle=$handle}
    }
}
function Owned-ProcessSurface([Diagnostics.Process]$Process,[string]$AutomationId){
    $condition=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$AutomationId)
    $found=@(foreach($window in Owned-ProcessWindows $Process){
        foreach($surface in $window.Root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)){
            if($surface.Current.ProcessId -eq $Process.Id -and $surface.Current.AutomationId -ceq $AutomationId){
                [pscustomobject]@{Root=$window.Root;Handle=$window.Handle;Surface=$surface}
            }
        }
    })
    if($found.Count -gt 1){throw "The owned process has multiple $AutomationId surfaces"}
    if($found.Count){$found[0]}
}
function Owned-DrawingWindow([Diagnostics.Process]$Process,[long]$WindowHandle,[string]$TraceDirectory=$script:CapyTraceDirectory){
    $found=@(Owned-ProcessWindows $Process $WindowHandle $TraceDirectory)
    if($found.Count -gt 1){throw 'The owned process has multiple drawing windows; specify a window handle'}
    if($found.Count){
        Register-CapyFixtureWindow $Process $found[0].Handle.ToInt64() $TraceDirectory
        $found[0]
    }
}
function Close-OwnedDrawing([Diagnostics.Process]$Process,[long]$WindowHandle){
    $window=Owned-DrawingWindow $Process $WindowHandle
    if(!$window){return $false}
    [CapyWindowApi]::PostMessage($window.Handle,0x0010,[UIntPtr]::Zero,[IntPtr]::Zero)
}
function Drawing-Checkpoint{
 $m=Model;$stamp=@($m.windows_tabs.session_stamps|Where-Object id -eq $m.windows_tabs.selected)
 if($stamp.Count -ne 1 -or $null -eq $stamp[0].stamp.checkpoint){throw 'Drawing has no unique current checkpoint'}
 [ordered]@{checkpoint=$stamp[0].stamp.checkpoint;layers=@($m.state.layers.id)}|ConvertTo-Json -Depth 30 -Compress
}
function Same-Curve($Left,$Right){
    if($null -eq $Left -or $null -eq $Right -or $Left.Count -ne $Right.Count){return $false}
    for($i=0;$i -lt $Left.Count;$i++){
        if($Left[$i].Count -ne 2 -or $Right[$i].Count -ne 2){return $false}
        for($axis=0;$axis -lt 2;$axis++){if([single]$Left[$i][$axis] -ne [single]$Right[$i][$axis]){return $false}}
    }
    $true
}
function Maximize-DrawingWindow{
    [CapyWindowApi]::ShowWindow($drawingWindow,3)|Out-Null
    Wait-Until {$root.GetCurrentPattern([System.Windows.Automation.WindowPattern]::Pattern).Current.WindowVisualState -eq [System.Windows.Automation.WindowVisualState]::Maximized} 'The owned drawing did not maximize'
    $drawing=Owned-DrawingWindow $review $drawingWindow.ToInt64()
    $script:root=$drawing.Root
    Control 'drawing-canvas' -Arranged|Out-Null
    Wait-Until {
        $bounds=(Control 'drawing-canvas' -Arranged).Current.BoundingRectangle;$camera=(Model).state.camera
        [Math]::Abs($camera.viewport[0]-$bounds.Width) -lt 2 -and [Math]::Abs($camera.viewport[1]-$bounds.Height) -lt 2 -and (Model).state.workspace_ready -and !(Model).windows_workspace.busy
    } 'The maximized native canvas did not receive its viewport and workspace acknowledgement'
}
function Find-ClearCanvasSamplePoint([Windows.Rect]$bounds,[Windows.Rect]$paper,[Windows.Rect]$panel,[int]$Dx=0,[int]$Dy=0){
    foreach($rectangle in @($bounds,$paper,$panel)){
        if($rectangle.IsEmpty-or$rectangle.Width-le0-or$rectangle.Height-le0){throw 'Canvas sample requires nonempty native rectangles'}
        foreach($value in @($rectangle.X,$rectangle.Y,$rectangle.Width,$rectangle.Height,$rectangle.Right,$rectangle.Bottom)){
            if([double]::IsNaN($value)-or[double]::IsInfinity($value)){throw 'Canvas sample requires finite native rectangles'}
        }
    }
    $area=[Windows.Rect]::Intersect($paper,$bounds)
    if($area.IsEmpty){throw 'No clear visible paper sample fits outside the utility'}
    $minDx=[Math]::Min(0.,[double]$Dx);$maxDx=[Math]::Max(0.,[double]$Dx)
    $minDy=[Math]::Min(0.,[double]$Dy);$maxDy=[Math]::Max(0.,[double]$Dy)
    $left=[Math]::Ceiling($area.Left+48-$minDx);$right=[Math]::Floor($area.Right-48-$maxDx)
    $top=[Math]::Ceiling($area.Top+48-$minDy);$bottom=[Math]::Floor($area.Bottom-48-$maxDy)
    $ranges=@(
        @($left,([Math]::Min($right,[Math]::Ceiling($panel.Left-48-$maxDx)-1)),$top,$bottom),
        @(([Math]::Max($left,[Math]::Floor($panel.Right+48-$minDx)+1)),$right,$top,$bottom),
        @($left,$right,$top,([Math]::Min($bottom,[Math]::Ceiling($panel.Top-48-$maxDy)-1))),
        @($left,$right,([Math]::Max($top,[Math]::Floor($panel.Bottom+48-$minDy)+1)),$bottom)
    )
    foreach($range in $ranges){
        if($range[0]-gt$range[1]-or$range[2]-gt$range[3]){continue}
        $x=[int]($range[0]+[Math]::Floor(($range[1]-$range[0])/2));$y=[int]($range[2]+[Math]::Floor(($range[3]-$range[2])/2))
        $sample=[System.Windows.Rect]::new($x-48+[Math]::Min(0,$Dx),$y-48+[Math]::Min(0,$Dy),96+[Math]::Abs([double]$Dx),96+[Math]::Abs([double]$Dy))
        if($bounds.Contains($sample) -and $paper.Contains($sample) -and !$panel.IntersectsWith($sample)){return @($x,$y)}
    }
    throw 'No clear visible paper sample fits outside the utility'
}
function Clear-CanvasPoint([string]$Utility,[int]$Dx=0,[int]$Dy=0){
    $bounds=(Control 'drawing-canvas' -Arranged).Current.BoundingRectangle
    $camera=(Model).state.camera;$tab=@((Model).state.tabs|Where-Object active)[0]
    if($camera.rotation -ne 0 -or $camera.flipped[0] -or $camera.flipped[1]){throw 'Canvas pixel sampling requires the initial unrotated camera'}
    $left=[Math]::Max($camera.work_area[0],$camera.translation[0]);$right=[Math]::Min($camera.work_area[0]+$camera.work_area[2],$camera.translation[0]+$tab.width*$camera.zoom)
    $top=[Math]::Max($camera.work_area[1],$camera.translation[1]);$bottom=[Math]::Min($camera.work_area[1]+$camera.work_area[3],$camera.translation[1]+$tab.height*$camera.zoom)
    $sx=$bounds.Width/$camera.viewport[0];$sy=$bounds.Height/$camera.viewport[1]
    $paper=[System.Windows.Rect]::new($bounds.X+$left*$sx,$bounds.Y+$top*$sy,($right-$left)*$sx,($bottom-$top)*$sy)
    $panel=(Control $Utility -Arranged).Current.BoundingRectangle
    Find-ClearCanvasSamplePoint $bounds $paper $panel $Dx $Dy
}
function Assert-RendererHealthy([int]$ProcessId,$Drawing){
    $owner=[uint32]0
    [CapyWindowApi]::GetWindowThreadProcessId($Drawing.Handle,[ref]$owner)|Out-Null
    if($Drawing.Handle -eq [IntPtr]::Zero -or $owner -ne $ProcessId -or $Drawing.Root.Current.ProcessId -ne $ProcessId){throw 'Renderer health requires the owned drawing window'}
    $status=$Drawing.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'canvas-status'))
    if($status){
        if($status.Current.ProcessId -ne $ProcessId){throw 'Renderer status belongs to another process'}
        if(!$status.Current.IsOffscreen -and $status.Current.Name -match '^(canvas renderer failed:|Unexpected render worker failure$)'){throw $status.Current.Name}
    }
}
function Screen-Pixels([int]$X,[int]$Y,[string]$Path='',[switch]$Cursor) {
    Add-Type -AssemblyName System.Drawing
    $bitmap=[Drawing.Bitmap]::new(96,96)
    $graphics=[Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($X-48,$Y-48,0,0,$bitmap.Size)
        if($Cursor){
            $nativeCursor=[CapyRowPointer]::Cursor()
            $canvas=(Control 'drawing-canvas' -Arranged).Current.BoundingRectangle
            if([CapyRowPointer]::GetForegroundWindow() -ne [IntPtr]$root.Current.NativeWindowHandle -or !$canvas.Contains([double]$nativeCursor.position.x,[double]$nativeCursor.position.y) -or [Math]::Abs($nativeCursor.position.x-$X) -gt 2 -or [Math]::Abs($nativeCursor.position.y-$Y) -gt 2){throw 'Cursor capture does not belong to the owned canvas point'}
            $dc=$graphics.GetHdc()
            try{[CapyRowPointer]::DrawCursor($dc,$nativeCursor,$X-48,$Y-48)}finally{$graphics.ReleaseHdc($dc)}
        }
        $lock=$bitmap.LockBits([Drawing.Rectangle]::new(0,0,96,96),[Drawing.Imaging.ImageLockMode]::ReadOnly,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {$bytes=[byte[]]::new($lock.Stride*96);[Runtime.InteropServices.Marshal]::Copy($lock.Scan0,$bytes,0,$bytes.Length)}finally{$bitmap.UnlockBits($lock)}
        if($Path){$bitmap.Save($Path)}
        $hash=[Security.Cryptography.SHA256]::Create()
        try{[BitConverter]::ToString($hash.ComputeHash($bytes)).Replace('-','')}finally{$hash.Dispose()}
    }finally{$graphics.Dispose();$bitmap.Dispose()}
}
function Wait-PresentedFrame([switch]$Idle,[int]$Seconds=$script:CapyWaitSeconds,[string]$Message,[switch]$Unscaled){
    if(!$review){return}
    $path=State-File;if(!$path){return}
    $folder=Split-Path -Parent $path;$leaf=Split-Path -Leaf $path
    $states=@(foreach($kind in @('ui-state','camera-state')){
        $file=Join-Path $folder ($leaf -replace '^ui-state-',"$kind-")
        if([IO.File]::Exists($file)){$state=Read-Snapshot $file;if($state.process_id -eq $review.Id){$state}}
    })
    $frame=($states|ForEach-Object {$_.presented}|Measure-Object -Maximum).Maximum
    $epoch=($states|ForEach-Object {$_.presentation_epoch}|Measure-Object -Maximum).Maximum
    if($null -eq $frame -and !$Idle){return}
    $presentation=Join-Path $folder ($leaf -replace '^ui-state-','presentation-state-')
    $presentationTarget=@{required=$null}
    if(!$Message){$Message=if($Idle){'The canvas did not settle on screen'}else{'The display did not show the latest canvas frame'}}
    Wait-Canvas {
        $display=if($Idle){Read-CanvasProgress}elseif([IO.File]::Exists($presentation)){Read-Snapshot $presentation}
        if($display.process_id -ne $review.Id){return $false}
        if($null -ne $epoch -or $Idle){
            if($null -eq $epoch -or $null -eq $display.presentation_epoch -or $display.presentation_epoch -lt $epoch -or $null -eq $display.required){return $false}
            if($Idle){
                $progress=$display.render_progress
                return $null -ne $display.displayed -and $display.displayed -ge $display.required -and $progress.settled -and !$progress.outstanding_work -and
                    $null -ne $progress.content_revision -and $progress.content_owner -eq $progress.owner -and $progress.content_epoch -eq $progress.epoch -and $progress.content_revision -ge $progress.revision
            }
            if($null -eq $presentationTarget.required -or $display.required -lt $presentationTarget.required){$presentationTarget.required=$display.required}
            return $null -eq $display.displayed -or $display.displayed -ge $presentationTarget.required
        }
        $null -eq $display.displayed -or $display.displayed -ge $frame
    } $Message $Seconds -Unscaled:$Unscaled
}
function Wait-StablePixels([scriptblock]$CapturePixels,[switch]$Composed,[switch]$Idle){
    if(!$Composed){Wait-PresentedFrame -Idle:$Idle}
    $watch=[Diagnostics.Stopwatch]::StartNew();$last=& $CapturePixels;$stable=0;$comparisons=0;$pixelProgress=@{previous=$null}
    do{
        if(!$Composed -and (Test-CanvasProgress $pixelProgress)){$watch.Restart()}
        Start-Sleep -Milliseconds 100;$next=& $CapturePixels;$comparisons++
        if($next -eq $last){$stable++}else{$stable=0};$last=$next
        if($stable -ge 3){return $last}
    }while($watch.Elapsed.TotalSeconds -lt 5 -or $comparisons -lt 3)
    throw "Canvas pixels did not settle for comparison ($comparisons comparisons, $stable consecutive matches, $([Math]::Round($watch.Elapsed.TotalSeconds,3)) seconds)"
}
function Test-CapySearchItem($Item,$Surface,[int]$Owner){
    if(!$Item -or !$Surface -or $Item.Current.IsOffscreen -or $Surface.Current.IsOffscreen -or $Item.Current.ProcessId -ne $Owner -or $Surface.Current.ProcessId -ne $Owner){return $false}
    $bounds=$Item.Current.BoundingRectangle;$window=$Surface.Current.BoundingRectangle
    !$bounds.IsEmpty -and $bounds.Width -gt 0 -and $bounds.Height -gt 0 -and
        $bounds.X -lt $window.X+$window.Width -and $bounds.X+$bounds.Width -gt $window.X -and
        $bounds.Y -lt $window.Y+$window.Height -and $bounds.Y+$bounds.Height -gt $window.Y
}
function Find([string]$Value,[switch]$Name,$Within=$root,$Type,[switch]$Visible,[switch]$NoPopups){
    $shown={param($item,$surface=$root)
        if($item -and $script:CapyPopups -and !$NoPopups){
            for($parent=$item;$parent -and $parent -ne $root;$parent=[System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($parent)){
                if($parent.Current.ControlType -eq [System.Windows.Automation.ControlType]::Menu -and $parent.Current.ProcessId -eq $review.Id){$surface=$parent;break}
            }
        }
        Test-CapySearchItem $item $surface $review.Id
    }
    $property=if($Name){[System.Windows.Automation.AutomationElement]::NameProperty}else{[System.Windows.Automation.AutomationElement]::AutomationIdProperty}
    $condition=[System.Windows.Automation.PropertyCondition]::new($property,$Value)
    if($Type){$condition=[System.Windows.Automation.AndCondition]::new($condition,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,$Type))}
    if($NoPopups){$condition=[System.Windows.Automation.AndCondition]::new($condition,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$root.Current.ProcessId))}
    if(!$Within){$Within=$root}
    $searchScope=$Within
    if(!$Name -and $Within -eq $root -and $Value -match '^layer-(?:row-)?\d+(?:-|$)'){
        $parent=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'layer-list'))
        $bounds=if($parent){$parent.Current.BoundingRectangle}else{$null}
        if(!$parent -or $parent.Current.IsOffscreen -or !$bounds -or $bounds.IsEmpty -or $bounds.Width -le 0 -or $bounds.Height -le 0){
            if($NoPopups){$parent=Find 'layer-list' -Visible -Within $root -NoPopups}
            else{$parent=Find 'layer-list' -Visible -Within $root}
        }
        if($parent){$searchScope=$parent}
    }
    $found=$null
    if(!$Visible -and 'first' -eq $script:CapyFind){$found=$searchScope.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)}
    else{
        $first=$searchScope.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
        if(& $shown $first){return $first}
        $items=@();if($first){$items=$searchScope.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)}
        foreach($item in $items){if(& $shown $item){return $item}}
        if(!$Visible -and 'prefer-visible' -eq $script:CapyFind -and $items.Count){$found=$items[0]}
    }
    if(!$found -and $script:CapyPopups -and !$NoPopups -and $Within -eq $root){
        foreach($registered in Owned-ProcessWindows $review){
            $window=$registered.Root
            if($window -eq $root){continue}
            foreach($item in $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)){
                if(& $shown $item $window){return $item}
            }
        }
    }
    $found
}
function Control([string]$Value,[switch]$Name,$Within=$root,$Type,[int]$Seconds=$script:CapyWaitSeconds,[switch]$Arranged,[switch]$NoPopups){
    $hit=@{item=$null;bounds=$null;stable=0}
    Wait-Until {
        if(!$Arranged -or !$hit.item){
            if($NoPopups){$hit.item=Find $Value -Name:$Name -Within $Within -Type $Type -Visible:$Arranged -NoPopups}
            else{$hit.item=Find $Value -Name:$Name -Within $Within -Type $Type -Visible:$Arranged}
        }
        if(!$hit.item){return $false}
        if(!$Arranged){return $true}
        try{$bounds=$hit.item.Current.BoundingRectangle;$offscreen=$hit.item.Current.IsOffscreen}catch [System.Windows.Automation.ElementNotAvailableException]{$hit.item=$null;$hit.bounds=$null;$hit.stable=0;return $false}
        if($offscreen -or $bounds.IsEmpty -or $bounds.Width -le 0 -or $bounds.Height -le 0){$hit.item=$null;$hit.bounds=$null;$hit.stable=0;return $false}
        if($bounds -eq $hit.bounds){$hit.stable++}else{$hit.bounds=$bounds;$hit.stable=0}
        $hit.stable -ge 2
    } "Missing control: $Value" $Seconds
    $hit.item
}
function Read-ControlSnapshot([string[]]$Ids){
    $conditions=@(foreach($id in $Ids){[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$id)})
    if(!$conditions.Count){return}
    $idsCondition=if($conditions.Count -eq 1){$conditions[0]}else{[System.Windows.Automation.OrCondition]::new([System.Windows.Automation.Condition[]]$conditions)}
    $condition=[System.Windows.Automation.AndCondition]::new($idsCondition,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$review.Id))
    $cache=[System.Windows.Automation.CacheRequest]::new();$cache.TreeScope=[System.Windows.Automation.TreeScope]::Element
    $cache.TreeFilter=[System.Windows.Automation.Automation]::RawViewCondition;$cache.AutomationElementMode=[System.Windows.Automation.AutomationElementMode]::None
    foreach($property in @([System.Windows.Automation.AutomationElement]::AutomationIdProperty,[System.Windows.Automation.AutomationElement]::NameProperty,[System.Windows.Automation.AutomationElement]::IsEnabledProperty,[System.Windows.Automation.AutomationElement]::ItemStatusProperty,[System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.AutomationElement]::IsOffscreenProperty,[System.Windows.Automation.AutomationElement]::ProcessIdProperty)){$cache.Add($property)}
    $active=$cache.Activate()
    try{
        foreach($element in $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)){
            $info=$element.Cached
            if($info.ProcessId -eq $review.Id){[pscustomobject]@{AutomationId=$info.AutomationId;Name=$info.Name;IsEnabled=$info.IsEnabled;ItemStatus=$info.ItemStatus;ControlType=$info.ControlType;IsOffscreen=$info.IsOffscreen;ProcessId=$info.ProcessId}}
        }
    }finally{$active.Dispose()}
}
function Snapshot-Control($Snapshot,[string]$Id,$Type){
    $first=$null
    foreach($item in $Snapshot){
        if($item.AutomationId -cne $Id -or ($Type -and $item.ControlType -ne $Type)){continue}
        if($script:CapyFind -eq 'first' -or !$item.IsOffscreen){return $item}
        if(!$first){$first=$item}
    }
    if($script:CapyFind -eq 'prefer-visible'){$first}
}
function Scroll-Pattern($Control,[switch]$Focus,[string]$ViewportId){
    $provider=$Control;$pattern=$null
    $direct=$provider.TryGetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern,[ref]$pattern)
    if($direct -and $ViewportId){
        $viewport=Native-Bounds $ViewportId ([CapyRowPointer]::GetDpiForWindow([IntPtr]$root.Current.NativeWindowHandle)/96.)
        $current=$provider.Current;$bounds=$current.BoundingRectangle
        $direct=$current.ProcessId -eq $review.Id -and !$current.IsOffscreen -and !$bounds.IsEmpty -and
            [Math]::Abs($bounds.X-$viewport.X) -le 1 -and [Math]::Abs($bounds.Y-$viewport.Y) -le 1 -and
            [Math]::Abs($bounds.Width-$viewport.Width) -le 1 -and $bounds.Height+1 -ge $viewport.Height
    }
    if(!$direct){
        $condition=[System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'PART_ScrollPresenter'),
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::IsScrollPatternAvailableProperty,$true))
        $providers=@($Control.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition))
        if($ViewportId){
            $viewport=Native-Bounds $ViewportId ([CapyRowPointer]::GetDpiForWindow([IntPtr]$root.Current.NativeWindowHandle)/96.)
            $providers=@($providers|Where-Object {
                $current=$_.Current;$bounds=$current.BoundingRectangle
                $current.ProcessId -eq $review.Id -and !$current.IsOffscreen -and !$bounds.IsEmpty -and
                    [Math]::Abs($bounds.X-$viewport.X) -le 1 -and [Math]::Abs($bounds.Y-$viewport.Y) -le 1 -and
                    [Math]::Abs($bounds.Width-$viewport.Width) -le 1 -and $bounds.Height+1 -ge $viewport.Height
            })
        }
        if($providers.Count -ne 1){throw 'Native scroll container must have exactly one scroll provider'}
        $provider=$providers[0];$pattern=$provider.GetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern)
    }
    if($Focus){
        $focusTarget=if($Control.Current.IsKeyboardFocusable){$Control}else{$provider}
        if(!$focusTarget.Current.IsKeyboardFocusable){
            $condition=[System.Windows.Automation.AndCondition]::new(
                [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::IsKeyboardFocusableProperty,$true),
                [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::IsOffscreenProperty,$false))
            $focusTarget=$provider.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
        }
        if(!$focusTarget){throw 'Native scroll container has no keyboard focus target'}
        $focusTarget.SetFocus();Wait-Until {$focusTarget.Current.HasKeyboardFocus} 'Native scroll container did not receive keyboard focus'
    }
    $pattern
}
function Reveal([string]$Id,[switch]$Focus,[string]$ViewportId){
 $scroll=$null;$viewport=$null;$item=$null;$derivedViewport=$false
 if($ViewportId){
  if(Find $ViewportId -Visible -NoPopups){$viewport=Control $ViewportId -Arranged -NoPopups}
  else{
   if($ViewportId -notmatch '^panel-body-scroll-(\d+)$'){throw "No owned group for native viewport: $ViewportId"}
   $viewport=Control ('workspace-group-'+$Matches[1]) -Arranged -NoPopups
  }
 }else{
  $item=Control $Id
  if($Focus){$item.SetFocus();Wait-Until {$item.Current.HasKeyboardFocus} "$Id did not receive focus"}
  $walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;$node=$walker.GetParent($item)
  while($node){
   $pattern=$null
   if(!$scroll -and $node.TryGetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern,[ref]$pattern) -and $pattern.Current.VerticallyScrollable){$scroll=$pattern;$viewport=$node}
   if($node.Current.AutomationId -match '^panel-body-scroll-\d+$'){$ViewportId=$node.Current.AutomationId;break}
   if($node.Current.AutomationId -match '^workspace-group-(\d+)$'){
    $bodyId='panel-body-scroll-'+$Matches[1];$workspace=Workspace-Root
    if($workspace -and @((($workspace.Current.ItemStatus|ConvertFrom-Json).elements)|Where-Object id -eq $bodyId).Count){$ViewportId=$bodyId;$derivedViewport=$true}
    break
   }
   if($node.Equals($root)){break}
   $node=$walker.GetParent($node)
  }
 }
 $scanFromTop=$false
 for($step=0;$step -lt 40;$step++){
  $item=if($viewport){Find $Id -Within $viewport -NoPopups}else{Control $Id}
  $bounds=if($item){$item.Current.BoundingRectangle}else{$null}
  $clip=if($ViewportId){Native-Bounds $ViewportId ([CapyRowPointer]::GetDpiForWindow([IntPtr]$root.Current.NativeWindowHandle)/96.)}elseif($viewport){$viewport.Current.BoundingRectangle}else{$root.Current.BoundingRectangle}
  if($derivedViewport -and $viewport){$clip.Intersect($viewport.Current.BoundingRectangle)}
  $clip.Intersect($root.Current.BoundingRectangle);$clip.Inflate(1,1)
  if($item -and !$item.Current.IsOffscreen -and !$bounds.IsEmpty -and $clip.Contains($bounds)){
   $ready=if($viewport){Control $Id -Within $viewport -Arranged -NoPopups}else{Control $Id -Arranged}
   if($Focus -and $ViewportId){$ready.SetFocus();Wait-Until {$ready.Current.HasKeyboardFocus} "$Id did not receive focus"}
   return $ready
  }
  if(!$scroll -and $ViewportId){
   $lookup=@{scroll=$null}
   Wait-Until {
    try{$lookup.scroll=Scroll-Pattern $viewport -ViewportId $ViewportId}
    catch{if($_.Exception.Message -ne 'Native scroll container must have exactly one scroll provider'){throw};return $false}
    $true
   } 'Native scroll container must have exactly one scroll provider'
   $scroll=$lookup.scroll
   Wait-Until {$scroll.Current.VerticallyScrollable} "$Id has no vertically scrollable native provider"
  }
  if(!$scroll){throw "$Id is clipped outside any scroll container"}
  $before=$scroll.Current.VerticalScrollPercent
  if((!$bounds -or $bounds.IsEmpty) -and !$scanFromTop){
   $scanFromTop=$true
   if($before -gt 0){
    $scroll.SetScrollPercent([System.Windows.Automation.ScrollPattern]::NoScroll,0)
    Wait-Until {[Math]::Abs($scroll.Current.VerticalScrollPercent-$before) -gt .01} "$Id did not scroll into view"
    continue
   }
  }
  $amount=if($bounds -and !$bounds.IsEmpty -and $bounds.Top -lt $clip.Top){[System.Windows.Automation.ScrollAmount]::SmallDecrement}else{[System.Windows.Automation.ScrollAmount]::SmallIncrement}
  if(!$scroll.Current.VerticallyScrollable){throw "$Id has no vertically scrollable native provider"}
  $scroll.Scroll([System.Windows.Automation.ScrollAmount]::NoAmount,$amount)
  Wait-Until {[Math]::Abs($scroll.Current.VerticalScrollPercent-$before) -gt .01} "$Id did not scroll into view"
 }
 throw "$Id stayed clipped in its scroll container"
}
function Reveal-PanelControl([string]$Panel,[string]$Id){
 $groups=@((Model).layout.groups|Where-Object {$_.active -eq $Panel})
 if($groups.Count -ne 1){throw "$Panel panel has no single live scroll viewport"}
 Reveal $Id -ViewportId ('panel-body-scroll-'+$groups[0].id)
}
function Focus-Keyboard($Element,[switch]$Backward){
    $Element.SetFocus()
    Wait-Until {$Element.Current.HasKeyboardFocus} 'Native control did not receive focus'
    if($Backward){[CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x10),0x09)}else{[CapyRowPointer]::Key([uint32]$review.Id,0x09)}
    Wait-Until {!$Element.Current.HasKeyboardFocus} 'Keyboard navigation did not leave the native control'
    if($Backward){[CapyRowPointer]::Key([uint32]$review.Id,0x09)}else{[CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x10),0x09)}
    Wait-Until {$Element.Current.HasKeyboardFocus} 'Keyboard navigation did not return focus to the native control'
}
function Assert-TabKeyOrder([string[]]$Ids){
    Focus-Keyboard (Control $Ids[0] -Arranged)
    foreach($tabId in $Ids|Select-Object -Skip 1){
        $expectedTab=Control $tabId -Arranged
        [CapyRowPointer]::Key([uint32]$review.Id,0x09)
        Wait-Until {$expectedTab.Current.HasKeyboardFocus} "Tab-key focus did not follow visual order to $tabId"
    }
}
function Assert-CapyCompactSwitch($Control,[bool]$Expected,[IntPtr]$Window,[string]$Output){
    $bounds=$Control.Current.BoundingRectangle;$scale=[CapyRowPointer]::GetDpiForWindow($Window)/96.
    $toggle=$Control.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    $on=$toggle.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::On
    $name=$Control.Current.Name
    @{name=$name;class=$Control.Current.ClassName;width_dip=$bounds.Width/$scale;height_dip=$bounds.Height/$scale;expected=$Expected;actual=$on;scale=$scale}|ConvertTo-Json|Set-Content $Output
    if([Math]::Abs($bounds.Width-40*$scale) -gt 1.5){throw "Compact switch $name is not 40 DIP wide within 1.5 physical pixels"}
    if($on -ne $Expected){throw "Compact switch $name disagrees with the shared state"}
}
function Control-Trace($Element){
    $walker=[System.Windows.Automation.TreeWalker]::RawViewWalker
    $items=@();$node=$Element
    for($i=0;$node -and $i -lt 25;$i++){
        try {
        $current=$node.Current;$scroll=$null
        $item=[ordered]@{id=$current.AutomationId;name=$current.Name;type=$current.ControlType.ProgrammaticName;process=$current.ProcessId;bounds=$current.BoundingRectangle;offscreen=$current.IsOffscreen;focused=$current.HasKeyboardFocus}
        if($node.TryGetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll)){$item.scroll=@{vertical=$scroll.Current.VerticallyScrollable;percent=$scroll.Current.VerticalScrollPercent;view_size=$scroll.Current.VerticalViewSize}}
        $items+=[pscustomobject]$item
        $node=$walker.GetParent($node)
        } catch [System.Windows.Automation.ElementNotAvailableException] {break}
    }
    $items
}
function Input-Trace([int]$X,[int]$Y){
    $point=[System.Windows.Point]::new($X,$Y)
    $trace=@{point=@($X,$Y);foreground=[CapyRowPointer]::GetForegroundWindow().ToInt64();owned_window=[long]$root.Current.NativeWindowHandle;hit=@();focus=@();unavailable=@()}
    try {$trace.hit=@(Control-Trace ([System.Windows.Automation.AutomationElement]::FromPoint($point)))} catch [System.Windows.Automation.ElementNotAvailableException] {$trace.unavailable+='hit'}
    try {$trace.focus=@(Control-Trace ([System.Windows.Automation.AutomationElement]::FocusedElement))} catch [System.Windows.Automation.ElementNotAvailableException] {$trace.unavailable+='focus'}
    $trace
}
function Scroll-Position($Control,[ValidateRange(0,100)][double]$Percent){
    $walker=[System.Windows.Automation.TreeWalker]::ControlViewWalker;$scroller=$walker.GetParent($Control);$scroll=$null
    while($scroller -and !$scroller.TryGetCurrentPattern([System.Windows.Automation.ScrollPattern]::Pattern,[ref]$scroll)){$scroller=$walker.GetParent($scroller)}
    if(!$scroll){throw 'The native options have no scroll provider'}
    if(!$scroll.Current.VerticallyScrollable){return}
    $scroll.SetScrollPercent([System.Windows.Automation.ScrollPattern]::NoScroll,$Percent)
    Wait-Until {[Math]::Abs($scroll.Current.VerticalScrollPercent-$Percent) -lt .01} 'Native options did not acknowledge their scroll position'
}
function Invoke([string]$Value,[switch]$Name,$Within=$root,$Type){
    $target=@{item=$null};$pattern=$null
    Wait-Until {$target.item=Control $Value -Name:$Name -Within $Within -Type $Type;$target.item.Current.IsEnabled} "$Value remained disabled"
    if($target.item.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke()}
    else{$target.item.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()}
}
function Read-Snapshot([string]$Path,[switch]$Raw){
    for($attempt=0;$attempt -lt 20;$attempt++){
        try{
            $stream=[IO.File]::Open($Path,[IO.FileMode]::Open,[IO.FileAccess]::Read,([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
            $reader=[IO.StreamReader]::new($stream)
            try{$json=$reader.ReadToEnd()}finally{$reader.Dispose()}
        }catch{
            if($attempt -eq 19 -or $_.Exception.GetBaseException() -isnot [IO.IOException]){throw}
            Start-Sleep -Milliseconds 50
            continue
        }
        if($Raw){return $json}
        return ($json|ConvertFrom-Json)
    }
}
function Settings-File{
    $path=Join-Path $env:CAPY_STORAGE_DIR 'config/settings.json'
    [IO.Directory]::CreateDirectory((Split-Path -Parent $path))|Out-Null
    $path
}
function Trace-File([string]$Kind='ui-state',[switch]$Isolated){
    $folder=if($script:CapyTraceDirectory){$script:CapyTraceDirectory}else{$directory}
    foreach($path in [IO.Directory]::EnumerateFiles($folder,"$Kind-$($review.Id)-*.json")){
        if([IO.File]::GetLastWriteTimeUtc($path) -lt $review.StartTime.ToUniversalTime()){continue}
        try{$value=Read-Snapshot $path}catch{continue}
        if($value.process_id -eq $review.Id -and (!$Isolated -or $value.model.windows_isolated_settings)){return $path}
    }
}
function State-File{
    if($script:CapyStateFile){return $script:CapyStateFile}
    if(!$script:CapyTrace -or $script:CapyTrace.process -ne $review.Id){$script:CapyTrace=@{process=$review.Id;path=$null;model=$null}}
    if(!$script:CapyTrace.path){$script:CapyTrace.path=Trace-File -Isolated}
    $script:CapyTrace.path
}
function Search-State{
 $path=State-File;$base=Read-Snapshot $path
 $searchPath=Join-Path (Split-Path -Parent $path) ((Split-Path -Leaf $path) -replace '^ui-state-','search-state-')
 $search=Read-Snapshot $searchPath
 if($base.process_id -ne $review.Id -or $search.process_id -ne $review.Id -or $search.window_id -ne $base.window_id -or 'search' -notin $search.PSObject.Properties.Name){throw 'The search acknowledgement is not from the owned drawing'}
 $search.search
}
function Text-Input{
    $path=State-File
    if(!$path){return}
    $inputPath=Join-Path (Split-Path -Parent $path) ((Split-Path -Leaf $path) -replace '^ui-state-','text-input-')
    if(![IO.File]::Exists($inputPath)){return}
    $base=Read-Snapshot $path;$textInput=Read-Snapshot $inputPath
    if($base.process_id -ne $review.Id -or $textInput.process_id -ne $review.Id -or $textInput.window_id -ne $base.window_id){throw 'The text input trace is not from the owned drawing'}
    $textInput
}
function Camera-Receipt{
    $path=State-File
    if(!$path){return}
    $state=Read-Snapshot $path
    $registration=Read-Snapshot (Join-Path (Split-Path -Parent $path) "windows-$($review.Id).json")
    $registered=@($registration.windows|Where-Object hwnd -eq $drawingWindow.ToInt64())
    if($state.process_id -ne $review.Id -or !$state.model.windows_isolated_settings -or $registration.process_id -ne $review.Id -or $registered.Count -ne 1 -or $state.window_id -ne $registered[0].id){throw 'Camera receipt has no unique owned drawing trace'}
    $cameraPath=Join-Path (Split-Path -Parent $path) ((Split-Path -Leaf $path) -replace '^ui-state-','camera-state-')
    $receipt=Read-Snapshot $cameraPath
    if($cameraPath -eq $path -or $receipt.process_id -ne $review.Id -or $receipt.window_id -ne $state.window_id){throw 'Camera receipt is not from the owned drawing'}
    if(!$receipt.camera -or !$receipt.navigation){return}
    foreach($field in 'revision','zoom','viewport','work_area'){
        if($null -eq $receipt.camera.$field){return}
    }
    foreach($field in 'drawing_id','artwork','epoch','revision'){
        if($null -eq $receipt.navigation.$field){return}
    }
    $receipt
}
function Model{
    $model=$null
    try{
        $path=State-File
        if($path){
            $value=Read-Snapshot $path
            if($value.process_id -eq $review.Id -and $value.model.windows_isolated_settings){
                $model=$value.model
                $camera=Join-Path (Split-Path -Parent $path) ((Split-Path -Leaf $path) -replace '^ui-state-','camera-state-')
                if($camera -ne $path -and [IO.File]::Exists($camera)){
                    try{
                        $view=Read-Snapshot $camera
                        if($view.process_id -eq $review.Id -and $view.window_id -eq $value.window_id -and $view.camera.revision -ge $model.state.camera.revision){$model.state.camera=$view.camera}
                    }catch{}
                }
            }
        }
    }catch{}
    if(!$script:CapyCacheModel -or !$script:CapyTrace){return $model}
    if($model){$script:CapyTrace.model=$model}
    if($script:CapyTrace.process -eq $review.Id){$script:CapyTrace.model}
}
function Review-Ready($View=(Model),[long]$WindowHandle){
    if(!($View.brush_ready -and $View.windows_workspace.ready -and !$View.launch.visible)){return $false}
    $windows=@(Owned-ProcessWindows $review $WindowHandle)
    $cover=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'launch-splash')
    $windows.Count -gt 0 -and !@($windows|Where-Object {$splash=$_.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$cover);$splash -and !$splash.Current.IsOffscreen}).Count
}
function Input-Ready($View=(Model),[long]$WindowHandle){
    if(!(Review-Ready $View $WindowHandle)){return $false}
    $canvas=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'drawing-canvas')
    !@(Owned-ProcessWindows $review $WindowHandle|Where-Object {$surface=$_.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$canvas);!$surface -or !$surface.Current.IsEnabled}).Count
}
function Set-CapyTransparency([ValidateSet('off','low','medium','high')][string]$Value){
    $opened=!(Model).preferences
    if($opened){
        [CapyRowPointer]::SetForegroundWindow([IntPtr]$root.Current.NativeWindowHandle)|Out-Null
        Wait-Until {$canvas=Find 'drawing-canvas';$canvas -and $canvas.Current.IsEnabled} 'Previous native dialog did not release the drawing canvas'
        $canvas=Control 'drawing-canvas' -Arranged;$canvas.SetFocus()
        Wait-Until {$canvas.Current.HasKeyboardFocus} 'The drawing canvas did not take focus before Preferences'
        [CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x11),[uint16]0xBC)
        Wait-Until {(Model).preferences -and (Find 'preference-page-appearance')} 'Preferences did not open for transparency capture'
    }
    Invoke-Id 'preference-page-appearance'
    Wait-Until {(Model).preferences.page -eq 'appearance'} 'Appearance did not open for transparency capture'
    $index=[array]::IndexOf(@('off','low','medium','high'),$Value)
    Invoke-Id ('preference-transparency-'+$index)
    Wait-Until {(Model).state.settings.transparency -eq $Value} 'Panel transparency did not acknowledge its native choice'
    if($opened){
        Invoke-Id 'CloseButton'
        Wait-Until {$canvas=Find 'drawing-canvas';!(Model).preferences -and $canvas -and $canvas.Current.IsEnabled} 'Preferences did not close and release the drawing canvas after transparency capture'
    }
}
function Capture([string]$Name,[switch]$WithModel,[switch]$Composed){
    if($script:CapyCaptureDelay){Start-Sleep -Milliseconds $script:CapyCaptureDelay}
    $handle=[IntPtr]$root.Current.NativeWindowHandle;$owner=[uint32]0
    [CapyWindowApi]::GetWindowThreadProcessId($handle,[ref]$owner)|Out-Null
    if($owner -ne $review.Id){throw 'The capture window no longer belongs to the owned process'}
    & (Join-Path $script:CapyScripts 'inspect-window.ps1') -TraceDirectory $CapyTraceDirectory -ProcessId $review.Id -WindowHandle $handle.ToInt64() -Output (Join-Path $run ($Name+'.png')) -ClientOnly -Composed:$Composed -CaptureOnly:($Name -ne 'failure') *> (Join-Path $run ($Name+'.json'))
    $workspace=Workspace-Root
    if($workspace -and ('CapyRowPointer' -as [type])){
        $layout='{"presentation":'+$workspace.Current.ItemStatus+',"dpi":'+[CapyRowPointer]::GetDpiForWindow($handle)+',"process_id":'+$owner+',"window_handle":'+$handle.ToInt64()+'}'
        [IO.File]::WriteAllText((Join-Path $run ($Name+'-layout.json')),$layout)
    }
    if($WithModel){
        $model=Model
        [IO.File]::WriteAllText((Join-Path $run ($Name+'-model.json')),($model|ConvertTo-Json -Depth 80))
    }
}
function Enter-CapyEnvironment([string[]]$Names=@()){
    if($env:CAPY_FIXTURE_CONTEXT -and $run){Update-CapyFixtureContext {param($context);$context.Clear();$context.run=$run;$context.windows=@();$context.closes=@()}}
    $script:CapyEnvironment=@{}
    foreach($name in @('CAPY_STORAGE_DIR','CAPY_TRACE_UI','CAPY_SMOKE_TEST','CAPY_TEST_DISPLAY','CAPY_TEST_PRIMARY')+$Names){
        $script:CapyEnvironment[$name]=[Environment]::GetEnvironmentVariable($name,'Process')
        Remove-Item -LiteralPath ('Env:'+$name) -ErrorAction SilentlyContinue
    }
}
function Exit-CapyEnvironment{
    if(!$script:CapyEnvironment){return}
    if($env:CAPY_FIXTURE_CONTEXT -and $run){
        Update-CapyFixtureContext {param($context);$context.run=$run;$context.process_id=$review.Id;$context.process_start_utc=$(if($review -and !$review.HasExited){$review.StartTime.ToUniversalTime().ToString('o')}elseif($review){@($context.windows|Where-Object {$_.process_id -eq $review.Id}|Select-Object -Last 1).process_start_utc});$context.trace_directory=$(if($script:CapyTraceDirectory){$script:CapyTraceDirectory}else{$directory});$context.profile=$env:CAPY_STORAGE_DIR}
    }
    foreach($entry in $script:CapyEnvironment.GetEnumerator()){
        Restore-CapyEnvironmentValue $entry.Key $entry.Value
    }
}
function Wait-NativeGestureRelease($Before,[long]$TerminalGeneration){
    if(!$Before.edge -and $null -eq $Before.pointer_id){return}
    Wait-Until {
        $terminal=Gesture
        if($Before.edge){return !$terminal.edge -and $terminal.edge_reply.serial -eq $Before.edge.serial -and $terminal.edge_reply.phase -in 'up','cancel'}
        [Math]::Max([long]$terminal.last_release.generation,[long]$terminal.last_cancel.generation) -gt $TerminalGeneration
    } 'Native gesture release was not acknowledged'
}
function Invoke-Id([string]$Id){
    $hit=@{item=$null}
    Wait-Until {$hit.item=Find $Id;$hit.item -and $hit.item.Current.IsEnabled} "Missing enabled control: $Id"
    Invoke $Id
}
function Assert-NoDrawingMemoryRefusal($View){
    if(!$View -or !$View.state.notice){return}
    $tag=$View.windows_active_tag;$text=$View.state.notice.text
    if(!$tag -or !$text){return}
    $admission=Catalog-Text $tag 'documents-refusal-admission-budget' 'documents'
    $size=Catalog-Text $tag 'documents-too-large-memory' 'documents'
    if($text -cne $admission -and $text -cne $size){return}
    $caption=$View.state.new_drawing.page.memory
    throw ('Memory refusal: '+$text+'; '+$caption)
}
function New-DrawingControl([string]$Id,$Within=$root){
    $condition=[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$Id)
    $hit=$Within.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$condition)
    if($hit -or $Within -ne $root){return $hit}
    $owned=[System.Windows.Automation.AndCondition]::new($condition,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$review.Id))
    foreach($window in Owned-ProcessWindows $review){
        $item=$window.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$owned)
        if($item){return $item}
    }
}
function New-DrawingPixels([int]$Width,[int]$Height){
    $ready=@{unit=$null}
    Wait-Until {(Model).state.new_drawing -and (New-DrawingControl 'document-width') -and ($ready.unit=New-DrawingControl 'new-drawing-unit')} 'New drawing did not open' 30
    if((Model).state.new_drawing.setup.unit -ne 'px'){
        $index=[array]::IndexOf(@((Model).state.new_drawing.units.value),'px')
        $unit=$ready.unit
        $unit.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
        $choice=@{item=$null};Wait-Until {$choice.item=New-DrawingControl "new-drawing-unit-$index" $unit;$null -ne $choice.item} 'New drawing has no pixel unit'
        $choice.item.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
        Wait-Until {(Model).state.new_drawing.setup.unit -eq 'px'} 'New drawing did not switch to pixels'
    }
    Wait-Until {
        $view=(Model).state.new_drawing;$entry=New-DrawingControl 'document-width'
        $entry -and [double](($entry.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value) -replace '[^0-9.]','') -eq $view.values[0]
    } 'New drawing did not show pixel sizes'
    foreach($field in @(@('document-width',$Width),@('document-height',$Height))){
        $entry=New-DrawingControl $field[0];$entry.SetFocus();$entry.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue([string]$field[1])
    }
    (New-DrawingControl 'document-width').SetFocus()
    Wait-Until {$view=(Model).state.new_drawing;$view -and $view.values[0] -eq $Width -and $view.values[1] -eq $Height} 'New drawing did not apply pixel sizes'
}
function Tool-Tile([string]$Command){
    $target=@{id=$null}
    Wait-Until {foreach($panel in (Model).panels){foreach($tile in $panel.tiles){
        if($tile.control.command -eq $Command -or $tile.resolved_control.command -eq $Command){$target.id="tile-$($panel.id)-$($tile.id)";return $true}
    }};$false} "No $Command tile"
    $target.id
}
function Tool-PresetId($Item){
    if($Item.action.type -eq 'select_brush'){return $Item.action.id}
    if($Item.action.type -eq 'choose_tool_variant' -and $Item.action.variant.type -eq 'brush_preset'){return $Item.action.variant.id}
}
function Tool-Choice([string]$Command){
    $target=@{id=$null;list=$null;index=-1}
    Wait-Until {
        $set=(Model).state.tool_set
        foreach($list in @(@('groups','tool-group-'),@('subtools','tool-subtool-'))){
            $items=@($set.($list[0]))
            for($i=0;$i -lt $items.Count;$i++){$action=$items[$i].action
                if($action.command -eq $Command -or $action.variant.command -eq $Command){$target.id=$list[1]+$i;$target.list=$list[0];$target.index=$i;return $true}}
        }
        $false
    } "No $Command tool choice"
    $target
}
function Combo-Value($Combo){$selection=$Combo.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern).Current.GetSelection();if($selection.Count){$selection[0].Current.Name}}
function Combo-Item($Combo,[scriptblock]$Pick){
    $Combo.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
    $hit=@{item=$null};Wait-Until {$hit.item=@($Combo.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ListItem))|Where-Object $Pick)[0];$hit.item} 'Missing drop-down choice'
    $hit.item
}
function Combo-Select($Combo,[scriptblock]$Pick){(Combo-Item $Combo $Pick).GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()}
function Invoke-PickerButton($Picker,[string]$Id='1'){
    if($Picker.Current.ClassName -ne '#32770' -or $Picker.Current.ProcessId -ne $review.Id){throw 'Picker does not belong to the isolated review'}
    $window=[IntPtr]$Picker.Current.NativeWindowHandle;$hit=@{item=$null}
    Wait-Until {
        $fresh=$Picker
        if($fresh.Current.ProcessId -ne $review.Id -or $fresh.Current.ClassName -ne '#32770' -or [IntPtr]$fresh.Current.NativeWindowHandle -ne $window){return $false}
        $hit.item=$fresh.FindFirst([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$Id))
        $hit.item -and $hit.item.Current.ClassName -eq 'Button' -and $hit.item.Current.IsEnabled -and $hit.item.Current.NativeWindowHandle -ne 0
    } 'Native picker confirmation did not become ready' 15
    $handle=[IntPtr]$hit.item.Current.NativeWindowHandle;$owner=[uint32]0
    [CapyWindowApi]::GetWindowThreadProcessId($handle,[ref]$owner)|Out-Null
    if($owner -ne $review.Id){throw 'Native picker button has an unexpected owner'}
    if(![CapyWindowApi]::PostMessage($handle,245,[UIntPtr]::Zero,[IntPtr]::Zero)){throw 'Cannot invoke native picker button'}
}
function Open-Project([string]$Path,[ValidateSet('open_document','import_image')][string]$Command='open_document'){
    & (Join-Path $script:CapyScripts 'open-application-menu.ps1') -Root $root -Name 'File'
    Invoke-Id $Command
    $hit=@{edit=$null}
    Wait-Until {$hit.edit=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.AndCondition]::new([System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ClassNameProperty,'Edit'),[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'1148')));$null -ne $hit.edit} 'Missing Open picker' 45
    [CapyWindowApi]::Path([IntPtr]$hit.edit.Current.NativeWindowHandle,$Path)
    Invoke-PickerButton (Find 'Open' -Name)
    Wait-Until {!(Find 'Open' -Name)} 'Open did not finish' 90
}
function Zoom-Item([string]$Id){
    $owned=[System.Windows.Automation.AndCondition]::new(
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,$Id),
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$review.Id))
    foreach($window in Owned-ProcessWindows $review){
        $item=$window.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$owned)
        if($item){return $item}
    }
}
function Wait-CanvasViewport($Drawing,$Process,[string]$StatePath,[int[]]$OuterSize){
    $handle=$Drawing.Handle;$ProcessId=$Process.Id
    $registration=Read-Snapshot (Join-Path (Split-Path -Parent $StatePath) "windows-$ProcessId.json")
    $registered=@($registration.windows|Where-Object hwnd -eq $handle.ToInt64())
    if($registration.process_id -ne $ProcessId -or $registered.Count -ne 1){throw 'Viewport has no unique owned drawing trace.'}
    Wait-Until {
        $outer=New-Object CapyWindowApi+Rect;$client=New-Object CapyWindowApi+Rect
        if(![CapyWindowApi]::GetWindowRect($handle,[ref]$outer) -or ![CapyWindowApi]::GetClientRect($handle,[ref]$client)){throw 'Resize bounds are unavailable.'}
        $origin=New-Object CapyWindowApi+Point
        if(![CapyWindowApi]::ClientToScreen($handle,[ref]$origin)){throw 'Resize client origin is unavailable.'}
        $content=[CapyWindowApi]::ContentRect($handle)
        $canvas=$drawing.Root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'drawing-canvas'))
        if(!$canvas -or $canvas.Current.ProcessId -ne $ProcessId){return $false}
        $bounds=$canvas.Current.BoundingRectangle
        $snapshot=Read-Snapshot $statePath;$model=$snapshot.model;$scale=[CapyWindowApi]::GetDpiForWindow($handle)/96.
        if($snapshot.process_id -ne $ProcessId -or $snapshot.window_id -ne $registered[0].id -or !$model.windows_isolated_settings -or
            ($OuterSize -and ($outer.right-$outer.left -ne $OuterSize[0] -or $outer.bottom-$outer.top -ne $OuterSize[1]))){return $false}
        if($content.left -ne $origin.x -or $content.top -lt $origin.y -or $content.right -ne $origin.x+$client.right -or $content.bottom -ne $origin.y+$client.bottom){return $false}
        foreach($edge in 'Left','Top','Right','Bottom'){
            if([Math]::Round($bounds.$edge,0,[MidpointRounding]::AwayFromZero) -ne $content.$edge){return $false}
        }
        $pixels=@(($content.right-$content.left),($content.bottom-$content.top))
        foreach($axis in 0,1){
            if($pixels[$axis] -le 0 -or [single]$model.layout.viewport[$axis] -ne [single]($pixels[$axis]/[single]$scale) -or $model.state.camera.viewport[$axis] -ne $pixels[$axis]){return $false}
        }
        $true
    } 'The requested native resize did not receive its model viewport acknowledgement.'
}
function Fit-Canvas{
    $focus={
        $canvas=Find 'drawing-canvas'
        if(!$canvas -or !$canvas.Current.IsEnabled -or !$canvas.Current.IsKeyboardFocusable){return $false}
        $drawing=Owned-DrawingWindow $review
        if(!$drawing){return $false}
        $null=[CapyWindowApi]::SetForegroundWindow($drawing.Handle)
        try{$canvas.SetFocus();$canvas.Current.HasKeyboardFocus}catch [System.InvalidOperationException]{$false}
    }
    Wait-Until $focus 'The canvas did not take focus before Fit'
    $drawing=Owned-DrawingWindow $review
    $drawingWindow=$drawing.Handle
    $statePath=State-File
    if(!$statePath){
        foreach($id in @('fit_canvas','zoom_in')){
            & (Join-Path $script:CapyScripts 'open-application-menu.ps1') -Root $root -Name 'View'
            $item=@{node=$null}
            Wait-Until {$item.node=Zoom-Item $id;$item.node -and !$item.node.Current.IsOffscreen -and $item.node.Current.IsEnabled} "Missing enabled View command: $id"
            $item.node.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            Wait-Until {!(Zoom-Item $id) -and (Control 'drawing-canvas').Current.IsEnabled} "View command did not settle: $id"
            if($id -eq 'fit_canvas'){$fitted=(Control 'canvas-camera').Current.Name}
            else{Wait-Until {(Control 'canvas-camera').Current.Name -ne $fitted} 'Zoom In did not acknowledge a distinct camera'}
        }
        Wait-Until $focus 'The canvas did not take focus before Fit'
        [CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x11),0x30)
        Wait-Until {(Control 'canvas-camera').Current.Name -eq $fitted} 'Fit did not restore the native camera readout'
        return
    }
    Wait-CanvasViewport $drawing $review $statePath
    $hit=@{receipt=$null};$fitted=$null
    $identity=Camera-Receipt
    if(!$identity){throw 'Fit has no owned camera navigation receipt'}
    $acknowledge={
        $receipt=Camera-Receipt
        if(!$receipt){return $false}
        foreach($field in 'process_id','window_id'){
            if($receipt.$field -ne $identity.$field){throw 'Fit camera acknowledgement changed its owned drawing'}
        }
        foreach($field in 'drawing_id','artwork','epoch'){
            if($receipt.navigation.$field -cne $identity.navigation.$field){throw 'Fit camera acknowledgement changed its document'}
        }
        if($receipt.navigation.revision -gt $before.navigation.revision+1){throw 'Fit camera acknowledgement skipped the requested navigation'}
        if($fitted){
            foreach($field in 'viewport','work_area'){
                if(($receipt.camera.$field|ConvertTo-Json -Compress) -cne ($fitted.camera.$field|ConvertTo-Json -Compress)){throw 'Fit requires an unchanged canvas viewport and work area'}
            }
        }
        if($receipt.navigation.revision -ne $before.navigation.revision+1){return $false}
        if($id -eq 'zoom_in' -and $receipt.camera.zoom -eq $fitted.camera.zoom){return $false}
        if($id -eq 'shortcut' -and $receipt.camera.zoom -ne $fitted.camera.zoom){return $false}
        $hit.receipt=$receipt
        $true
    }
    foreach($id in @('fit_canvas','zoom_in')){
        $before=Camera-Receipt
        if(!$before){throw 'Fit has no owned camera navigation receipt'}
        if($hit.receipt -and $before.navigation.revision -ne $hit.receipt.navigation.revision){throw 'Fit camera changed before the requested navigation'}
        $caption=@((Model).application_menus|Where-Object id -eq 'view')[0].label
        & (Join-Path $script:CapyScripts 'open-application-menu.ps1') -Root $root -Name 'View' -Caption $caption
        $item=@{node=$null}
        Wait-Until {$item.node=Zoom-Item $id;$item.node -and !$item.node.Current.IsOffscreen -and $item.node.Current.IsEnabled} "Missing enabled View command: $id"
        $item.node.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Wait-Until $acknowledge "View command did not acknowledge its camera: $id"
        if($id -eq 'fit_canvas'){$fitted=$hit.receipt}
    }
    Wait-Until $focus 'The canvas did not take focus before Fit'
    $before=Camera-Receipt
    if(!$before){throw 'Fit has no owned camera navigation receipt'}
    if($before.navigation.revision -ne $hit.receipt.navigation.revision){throw 'Fit camera changed before the requested navigation'}
    $id='shortcut'
    [CapyRowPointer]::Chord([uint32]$review.Id,[uint16[]]@(0x11),0x30)
    Wait-Until $acknowledge 'Fit did not restore the shared camera zoom'
}
function Submit-SavePath([string]$Path){
    $hit=@{entry=$null;picker=$null}
    Wait-Until {
        $hit.picker=$root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ClassNameProperty,'#32770'))
        if(!$hit.picker){return $false}
        $hit.entry=$hit.picker.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ClassNameProperty,'Edit'),
            [System.Windows.Automation.OrCondition]::new(
                [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'1148'),
                [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'1001'))))
        $null -ne $hit.entry
    } 'The Save As filename edit did not appear' 45
    if($hit.picker.Current.ProcessId -ne $review.Id -or $hit.entry.Current.ProcessId -ne $review.Id){throw 'Wrong picker filename owner'}
    [CapyWindowApi]::Path([IntPtr]$hit.entry.Current.NativeWindowHandle,$Path)
    Invoke-PickerButton $hit.picker
}
function Save-ProjectAs([string]$Path,[scriptblock]$NativeSaved){
    & (Join-Path $script:CapyScripts 'open-application-menu.ps1') -Root $root -Name 'File'
    Invoke-Id 'save_document_as'
    Submit-SavePath $Path
    Wait-Until {
        if($NativeSaved){return (Test-Path -LiteralPath $Path) -and $root.Current.Name -eq ([IO.Path]::GetFileName($Path)+' · Capy Canvas') -and (& $NativeSaved $Path)}
        (Test-Path -LiteralPath $Path) -and (Model).state.document_file.location.uri -eq $Path -and !(Model).state.document_file.busy -and !(Model).state.document_file.modified
    } 'The drawing did not save' 90
    Wait-Until {!(Find 'Save As' -Name) -and (Control 'drawing-canvas').Current.IsEnabled} 'The Save As dialog did not close'
}
function Use-Workspace([string]$Id,[string]$Name){
    Wait-Until {(Model).windows_workspace.ready -and !(Model).windows_workspace.busy} 'Workspace startup did not finish'
    $previousPopups=$script:CapyPopups;$script:CapyPopups=$true
    try{
        if((Model).windows_workspace.id -ne $Id){
            $entry=Find ('workspace-switch-'+$Id) -Visible
            if(!$entry){
                $model=Model
                $choice=@($model.windows_workspace.switcher_menu.sections|ForEach-Object {$_}|Where-Object {$_.action.type -eq 'workspace_manager' -and $_.action.command.type -eq 'switch' -and $_.action.command.id -eq $Id})
                if($choice.Count -ne 1 -or !$choice[0].enabled){throw "Shared workspace switch is unavailable: $Id"}
                $sources=@($model.header.model.zones|ForEach-Object {$_}|Where-Object {$_.item.kind -eq 'workspaces'})
                $presentation=(Control 'title-bar').Current.ItemStatus|ConvertFrom-Json
                $zones=@(foreach($zone in 0..2){if($sources.Count -eq 1 -and $sources[0].id -in $presentation.geometry.hidden[$zone]){$zone}})
                if($zones.Count -eq 1){
                    Invoke-Id ('header-overflow-'+$zones[0]);Invoke-Id ('header-overflow-item-'+$sources[0].id)
                }elseif(Find 'header-workspace-menu' -Visible){
                    Invoke-Id 'header-workspace-menu'
                }else{
                    $window=$model.application_menus|Where-Object id -eq 'window'
                    $menus=@($window.model.sections|ForEach-Object {$_}|Where-Object {@($_.sections|ForEach-Object {$_}|Where-Object {$_.action.type -eq 'workspace_manager' -and $_.action.command.type -eq 'switch' -and $_.action.command.id -eq $Id}).Count -eq 1})
                    if($menus.Count -ne 1){throw "Shared Window menu has no unique workspace route: $Id"}
                    & (Join-Path $script:CapyScripts 'open-application-menu.ps1') -Root $root -Name 'window'
                    (Control $menus[0].label -Name -Type ([System.Windows.Automation.ControlType]::MenuItem) -Arranged).GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand()
                }
                $entry=Control $choice[0].label -Name -Type ([System.Windows.Automation.ControlType]::MenuItem) -Arranged
            }
            $entry.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
        }
        Wait-Until {(Model).windows_workspace.id -eq $Id -and (Model).windows_workspace.ready -and !(Model).windows_workspace.busy -and !(Model).windows_workspace.saving -and (Model).brush_ready -and (Model).canvas_ready} "$Name workspace did not settle" 30
        if(Find 'workspace-manager' -Visible){(Control 'workspace-manager').SetFocus();[CapyRowPointer]::Key([uint32]$review.Id,27)}
        Wait-Until {!(Find 'workspace-manager' -Visible) -and (Control 'drawing-canvas').Current.IsEnabled} 'Workspace selector did not release the drawing'
    }finally{$script:CapyPopups=$previousPopups}
}
function Expand-PanelColumn([string]$Panel){
    $id='column-icon-'+$Panel
    if(Find $id -Visible){
    $bounds=(Control $id -Arranged).Current.BoundingRectangle
    $ownsInput=![CapyRowPointer]::Initialized
    $previousPopups=$script:CapyPopups;$script:CapyPopups=$true
    try{
        if($ownsInput){[CapyRowPointer]::Initialize([uint32]$review.Id)}
        [void][CapyRowPointer]::SetForegroundWindow($drawingWindow)
        [CapyRowPointer]::RightClick([int]($bounds.Left+$bounds.Width/2),[int]($bounds.Top+$bounds.Height/2))
        Invoke 'Expand column' -Name
        Wait-Until {!@((Model).layout.collapsed_columns|Where-Object {@($_.groups.icons.panel) -contains $Panel}).Count} "The $Panel column did not expand"
    }finally{
        if($ownsInput){[CapyRowPointer]::Dispose()}
        $script:CapyPopups=$previousPopups
    }
    }
    $tab='panel-tab-'+$Panel
    if(Find $tab -Visible){
        (Control $tab -Arranged).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Wait-Until {@((Model).layout.groups|Where-Object active -eq $Panel).Count -gt 0} "The $Panel tab did not become active"
    }
}
function Use-PaintWorkspace{
    Use-Workspace 'builtin:workspace:illustrator' 'Paint'
    Wait-Until {Find 'color-edit' -Visible} 'The Paint workspace shows no color control' 20
}
function Workspace-Root{
    $traced=[System.Windows.Automation.NotCondition]::new([System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ItemStatusProperty,''))
    $workspaces=@($root)
    foreach($route in @(
        @([System.Windows.Automation.ControlType]::Pane,'Microsoft.UI.Content.DesktopChildSiteBridge'),
        @([System.Windows.Automation.ControlType]::Pane,'InputSiteWindowClass'),
        @([System.Windows.Automation.ControlType]::Group,'NamedContainerAutomationPeer'),
        @([System.Windows.Automation.ControlType]::Group,'NamedContainerAutomationPeer'))){
        $condition=[System.Windows.Automation.AndCondition]::new(
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,$route[0]),
            [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ClassNameProperty,$route[1]))
        $workspaces=@(foreach($parent in $workspaces){$parent.FindAll([System.Windows.Automation.TreeScope]::Children,$condition)})
        if(!$workspaces.Count){break}
    }
    foreach($local in @($true,$false)){
        if(!$local){$workspaces=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$traced)}
        foreach($workspace in $workspaces){
            $status=$workspace.Current.ItemStatus
            if(!$status.StartsWith('{')){continue}
            try{$presentation=$status|ConvertFrom-Json}catch{continue}
            if($presentation.PSObject.Properties.Name -contains 'groups' -and $presentation.PSObject.Properties.Name -contains 'elements'){
                $gesture=try{$workspace.Current.HelpText|ConvertFrom-Json}catch{}
                if($gesture -and $gesture.PSObject.Properties.Name -contains 'native_scrollers' -and @($gesture.native_scrollers).Count){throw "Workspace scrollers accept native touch or pen: $($gesture.native_scrollers|ConvertTo-Json -Compress)"}
                return $workspace
            }
        }
    }
}
function Compact-Choice([string]$Id,[double]$Scale,[double]$Height=26){
    $box=Control $Id -Arranged
    $bounds=Native-Bounds $Id $Scale
    $selected=$box.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern).Current.GetSelection()
    if($selected.Count -ne 1){throw "Compact choice $Id has no native selection"}
    $texts=@(foreach($text in $box.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)){
        $current=$text.Current
        if(!$current.IsOffscreen -and ($current.ControlType -eq [System.Windows.Automation.ControlType]::Text -or $current.ClassName -eq 'TextBlock')){
            @{name=$current.Name;bounds=$current.BoundingRectangle}
        }
    })
    $record=@{id=$Id;bounds=$bounds;selected=$selected[0].Current.Name;texts=$texts;dpi=96*$Scale;visual_review='Required when the closed caption has no native text provider'}
    $record|ConvertTo-Json -Depth 6|Set-Content (Join-Path $run ($Id+'-compact-geometry.json'))
    if([Math]::Abs($bounds.Height/$Scale-$Height) -gt 1){throw "Compact choice $Id has the wrong height"}
    $contained=$bounds;$contained.Inflate(1,1)
    foreach($text in $texts){
        if($text.name -ne $record.selected -or !$contained.Contains($text.bounds) -or $text.bounds.Height/$Scale -lt 18){throw "Compact choice $Id clips or mislabels its visible caption"}
    }
    $record
}
function Native-Bounds([string]$Id,[double]$Scale,[switch]$Group,$Snapshot=$null){
    if($Id.StartsWith('canvas-bar-')){
        if($Group -or !$Snapshot){throw 'Canvas caption bounds require the captured element presentation'}
        $workspace=Workspace-Root
        $owner=[uint32]0;$handle=[IntPtr]$root.Current.NativeWindowHandle
        [CapyWindowApi]::GetWindowThreadProcessId($handle,[ref]$owner)|Out-Null
        if(!$workspace -or $owner -ne $review.Id -or $root.Current.ProcessId -ne $review.Id -or $workspace.Current.ProcessId -ne $review.Id){throw 'Native caption bounds belong to another window or process'}
        if($Snapshot.process_id -ne $review.Id -or $Snapshot.window_handle -ne $handle.ToInt64() -or $Snapshot.dpi -ne [CapyRowPointer]::GetDpiForWindow($handle) -or $Scale -ne $Snapshot.dpi/96.){throw 'Native caption snapshot belongs to another window or scale'}
        $presentation=$Snapshot.presentation
        $current=$workspace.Current.ItemStatus|ConvertFrom-Json
        if($null -eq $presentation.revision -or $null -eq $presentation.model_revision -or $presentation.revision -ne $current.revision -or $presentation.model_revision -ne $current.model_revision){throw 'Native caption bounds are stale'}
        $records=@($presentation.elements|Where-Object id -CEQ $Id);$latest=@($current.elements|Where-Object id -CEQ $Id)
        if($records.Count -ne 1 -or $latest.Count -ne 1 -or $records[0].coordinate_space -cne 'window_content' -or $latest[0].coordinate_space -cne 'window_content'){throw 'Native caption arranged bounds are missing or ambiguous'}
        $bounds=$records[0].actual_bounds
        foreach($field in @('x','y','width','height')){
            $value=$bounds.$field
            if($null -eq $value -or [double]::IsNaN([double]$value) -or [double]::IsInfinity([double]$value) -or $value -ne $latest[0].actual_bounds.$field){throw 'Native caption arranged bounds are stale or invalid'}
        }
        if($bounds.width -le 0 -or $bounds.height -le 0){throw 'Native caption arranged bounds are empty'}
        $origin=[CapyWindowApi]::ContentRect($handle)
        return [Windows.Rect]::new($origin.left+$bounds.x*$Scale,$origin.top+$bounds.y*$Scale,$bounds.width*$Scale,$bounds.height*$Scale)
    }
    $hit=@{record=$null}
    Wait-Until {
        $workspace=Workspace-Root
        if(!$workspace){return $false}
        $presentation=if($Snapshot){$Snapshot}else{$workspace.Current.ItemStatus|ConvertFrom-Json}
        $records=if($Group){$presentation.groups}else{$presentation.elements}
        $hit.record=@($records|Where-Object id -eq $Id)[0]
        $bounds=if($Group){$hit.record.bounds}else{$hit.record.actual_bounds}
        $hit.record -and $bounds.width -gt 0 -and $bounds.height -gt 0
    } "Native arranged bounds did not become available: $Id"
    $bounds=if($Group){$hit.record.bounds}else{$hit.record.actual_bounds}
    $origin=[CapyRowPointer+Point]::new()
    if(![CapyRowPointer]::ClientToScreen([IntPtr]$root.Current.NativeWindowHandle,[ref]$origin)){throw 'Native client origin is unavailable'}
    [Windows.Rect]::new($origin.x+$bounds.x*$Scale,$origin.y+$bounds.y*$Scale,$bounds.width*$Scale,$bounds.height*$Scale)
}

function Write-ProfileFixture([string]$Path){
    [IO.File]::WriteAllBytes($Path,[Convert]::FromBase64String('AAACTGxjbXMEQAAAbW50clJHQiBYWVogB+oACgADAAYALwApYWNzcEFQUEwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAPbWAAEAAAAA0y1sY21zAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAALenp6egAAAQgAAAA2Y3BydAAAAUAAAABMd3RwdAAAAYwAAAAUY2hhZAAAAaAAAAAsclhZWgAAAcwAAAAUYlhZWgAAAeAAAAAUZ1hZWgAAAfQAAAAUclRSQwAAAggAAAAgZ1RSQwAAAggAAAAgYlRSQwAAAggAAAAgY2hybQAAAigAAAAkbWx1YwAAAAAAAAABAAAADGVuVVMAAAAaAAAAHABzAFIARwBCACAAYgB1AGkAbAB0AC0AaQBuAABtbHVjAAAAAAAAAAEAAAAMZW5VUwAAADAAAAAcAE4AbwAgAGMAbwBwAHkAcgBpAGcAaAB0ACwAIAB1AHMAZQAgAGYAcgBlAGUAbAB5WFlaIAAAAAAAAPbWAAEAAAAA0y1zZjMyAAAAAAABDEIAAAXe///zJQAAB5MAAP2Q///7of///aIAAAPcAADAblhZWiAAAAAAAABvoAAAOPUAAAOQWFlaIAAAAAAAACSfAAAPhAAAtsNYWVogAAAAAAAAYpcAALeHAAAY2XBhcmEAAAAAAAMAAAACZmYAAPKnAAANWQAAE9AAAApbY2hybQAAAAAAAwAAAACj1wAAVHsAAEzNAACZmgAAJmYAAA9c'))
}

function Capy-TooltipCondition{
 [System.Windows.Automation.OrCondition]::new(
   [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::ToolTip),
   [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'capy-tooltip'))
}
function Capy-Tooltips([int]$ProcessId){
 $condition=[System.Windows.Automation.AndCondition]::new(
  (Capy-TooltipCondition),
  [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$ProcessId))
 @(foreach($window in Owned-ProcessWindows (Get-Process -Id $ProcessId)){ $window.Root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)|Where-Object {!$_.Current.IsOffscreen} })
}

function Overview-Bounds{
    foreach($item in $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty,'navigator-overview'))){
        $current=$item.Current;$box=$current.BoundingRectangle
        if($current.ProcessId -eq $review.Id -and !$current.IsOffscreen -and $box.Width -gt 0 -and $box.Height -gt 0){$box}
    }
}
function Wait-OverviewProjection{
    $drawingWindow=[IntPtr]$root.Current.NativeWindowHandle
    $origin=[CapyRowPointer+Point]::new()
    if(![CapyRowPointer]::ClientToScreen($drawingWindow,[ref]$origin)){throw 'Cannot locate overview projection'}
    $scale=[CapyRowPointer]::GetDpiForWindow($drawingWindow)/96.
    Wait-Until {
        $workspace=Workspace-Root
        if(!$workspace){return $false}
        $slots=@(($workspace.Current.ItemStatus|ConvertFrom-Json).overviews|Where-Object {$_.opacity -gt 0})
        $visible=@(foreach($slot in $slots){
            $b=$slot.bounds;$c=$slot.clip
            $x=[Math]::Max($b[0],$c[0]);$y=[Math]::Max($b[1],$c[1])
            $right=[Math]::Min($b[0]+$b[2],$c[0]+$c[2]);$bottom=[Math]::Min($b[1]+$b[3],$c[1]+$c[3])
            if($right -gt $x -and $bottom -gt $y){@{left=$origin.x+$x*$scale;top=$origin.y+$y*$scale;right=$origin.x+$right*$scale;bottom=$origin.y+$bottom*$scale}}
        })
        $remaining=[Collections.Generic.List[object]]::new()
        foreach($box in (Overview-Bounds)){$remaining.Add($box)}
        if(!$visible.Count -or $visible.Count -ne $remaining.Count){return $false}
        foreach($box in $visible){
            $match=$remaining|Sort-Object {[Math]::Abs($_.Left-$box.left)+[Math]::Abs($_.Top-$box.top)}|Select-Object -First 1
            if([Math]::Abs($match.Left-$box.left) -gt 2 -or [Math]::Abs($match.Top-$box.top) -gt 2 -or
                [Math]::Abs($match.Right-$box.right) -gt 2 -or [Math]::Abs($match.Bottom-$box.bottom) -gt 2){return $false}
            $remaining.Remove($match)|Out-Null
        }
        $true
    } 'Published overview slots did not converge to live Navigator bounds'
}

. (Join-Path $PSScriptRoot 'InputReady.ps1')
