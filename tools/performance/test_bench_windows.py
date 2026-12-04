import base64
import contextlib
import hashlib
import io
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import bench_windows as bench

ROOT = 'C:\\Users\\hogba\\AppData\\Local\\CapyCanvasAgent\\bench'


def decoded(command):
    return base64.b64decode(command[-1]).decode('utf-16-le')


@unittest.skipUnless(sys.platform == 'win32', 'Requires Windows PowerShell and WindowsBase')
class NativeRunnerTest(unittest.TestCase):
    def run_functions(self, names, script):
        runner = bench.REPO / 'tools/performance/bench-chain-windows.ps1'
        prefix = '$runner=' + bench.quote(runner) + '\n$functions=@(' + ','.join(map(bench.quote, names)) + ')\n'
        source = prefix + r'''
$ErrorActionPreference='Stop'
Add-Type -AssemblyName WindowsBase,UIAutomationClient,UIAutomationTypes
$tokens=$errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile($runner,[ref]$tokens,[ref]$errors)
if($errors){throw ($errors -join "`n")}
foreach($name in $functions){
 $function=$ast.Find({param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name},$false)
 if(!$function){throw "Missing runner function: $name"}
 . ([scriptblock]::Create($function.Extent.Text))
}
''' + script
        command = ['powershell', '-NoProfile', '-NonInteractive', '-EncodedCommand',
                   base64.b64encode(source.encode('utf-16-le')).decode()]
        result = subprocess.run(command, capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def test_native_obstacles_leave_a_clear_work_area(self):
        result = self.run_functions(('Rect-List', 'Clear-Work-Area'), r'''
$canvas=[Windows.Rect]::new(0,0,100,100)
$docks=@([Windows.Rect]::new(0,0,20,100),[Windows.Rect]::new(80,0,20,100))
$float=[Windows.Rect]::new(40,25,20,50)
$nested=[Windows.Rect]::new(45,30,10,20)
$results=@{
 empty=@(Rect-List (Clear-Work-Area $canvas @()))
 docks=@(Rect-List (Clear-Work-Area $canvas $docks))
 float=@(Rect-List (Clear-Work-Area $canvas ($docks+@($float))))
 nested=@(Rect-List (Clear-Work-Area $canvas ($docks+@($float,$nested,$float))))
 blocked=$false
}
try {Clear-Work-Area $canvas @($canvas)|Out-Null} catch {$results.blocked=$_.Exception.Message -like 'Owned controls leave no usable canvas work area*'}
$results|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'empty': [0, 0, 100, 100], 'docks': [20, 0, 60, 100],
            'float': [20, 0, 60, 25], 'nested': [20, 0, 60, 25], 'blocked': True,
        })

    def test_observe_waits_for_arranged_canvas_and_resets_on_resize(self):
        result = self.run_functions(('Screen-Hash', 'Observe'), r'''
Add-Type -TypeDefinition @'
public static class CapyBenchScreen {
 public static System.Collections.Generic.List<int> X = new System.Collections.Generic.List<int>();
 public static ulong Hash(int x, int y, int width, int height) { X.Add(x); return 1; }
}
'@
$review=[Diagnostics.Process]::GetCurrentProcess()
$script:attempt=0;$script:time=0;$script:lastPresent=[long]0
function Now {$script:time+=100000000;$script:time}
function Last-CanvasPresent {
 if($script:attempt -ge 6){$script:lastPresent=[long]620000000}
 $script:lastPresent
}
function Find([string]$Name,[switch]$Visible){
 if($Name -ne 'drawing-canvas' -or !$Visible){throw 'Expected the visible canvas peer'}
 $script:time+=20000000
 $rect=switch($script:attempt){
  1 {throw 'Observed the canvas while readiness was false'}
  2 {[Windows.Rect]::Empty}
  3 {[Windows.Rect]::new([double]::PositiveInfinity,0,30,30)}
  4 {[Windows.Rect]::new(0,0,30,30)}
  default {[Windows.Rect]::new(2,0,30,30)}
 }
 [pscustomobject]@{Current=[pscustomobject]@{BoundingRectangle=$rect}}
}
$settled=Observe {$script:attempt++;$script:attempt -gt 1} 'Observation did not settle' 2 -Stable -Changed 0 -After 100000000 -Surface 'canvas'
$hashesAfterChanged=[CapyBenchScreen]::X.Count
$script:attempt=0;$script:time=2000000000;$script:lastPresent=[long]2150000000
$windowSettled=Observe {$true} 'Window observation did not settle' 2 -Stable -After 2000000000 -Surface 'window'
$hashesAfterWindow=[CapyBenchScreen]::X.Count
$script:time=4000000000;$script:lastPresent=[long]3900000000
$noPresentSettled=Observe {$true} 'Canvas observation without new present did not settle' 2 -Stable -After 4000000000 -Surface 'canvas'
$null=Screen-Hash ([Windows.Rect]::new(10,0,30,30))
@{
 settled=$settled
 window_settled=$windowSettled
 no_present_settled=$noPresentSettled
 captures=@([CapyBenchScreen]::X)
 hashes_after_changed=$hashesAfterChanged
 hashes_after_window=$hashesAfterWindow
 current_x=$script:canvasRect.X
}|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'settled': 620000000,
            'window_settled': 2120000000,
            'no_present_settled': 4120000000,
            'captures': [0, 2, 2, 2, 2, 2, 2, 10],
            'hashes_after_changed': 7,
            'hashes_after_window': 7,
            'current_x': 2,
        })

    def test_presentmon_stream_tracks_canvas_swapchains_and_buffers_early_rows(self):
        result = self.run_functions(('Ns',), r'''
$typeText=($ast.Find({param($node) $node -is [Management.Automation.Language.StringConstantExpressionAst] -and $node.Value -like '*class CapyBenchPresentMon*'},$true)).Value
Add-Type -TypeDefinition $typeText
$qpcFrequency=[long]10000000
$pm=[CapyBenchPresentMon]::new([uint32]4936,$qpcFrequency)
$ignored=$pm.ParseLine('not a csv header')
$missingDropped=$pm.ParseLine('Application,ProcessID,SwapChainAddress,msUntilDisplayed,QPCTime')
$header=$pm.ParseLine(([char]0xFEFF)+'Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents,AllowsTearing,PresentMode,msUntilRenderComplete,msUntilDisplayed,msBetweenDisplayChange,msFlipDelay,msUntilRenderStart,msGPUActive,msSinceInput,QPCTime')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,0,1.0,0.1,16.0,0,Composed: Flip,2.0,20.0,16.0,0.0,1.0,1.0,0.0,10000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,1,1.5,0.1,16.0,0,Composed: Flip,2.0,0.0,0.0,0.0,1.0,1.0,0.0,15000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,1,1.6,0.1,16.0,0,Composed: Flip,2.0,12.0,0.0,0.0,1.0,1.0,0.0,16000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x000001815754DB50,DXGI,0,0,0,2.0,0.1,16.0,0,Composed: Flip,2.0,10.0,16.0,0.0,1.0,1.0,0.0,20000000')
$null=$pm.ParseLine('other.exe,9999,0x0000018157546950,DXGI,0,512,0,3.0,0.1,16.0,0,Composed: Flip,2.0,10.0,16.0,0.0,1.0,1.0,0.0,30000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,0,4.0,0.1,16.0,0,Composed: Flip,2.0,NA,16.0,0.0,1.0,1.0,0.0,40000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0')
$beforeChains=$pm.LastCanvasPresentNs()
$pm.SetCanvasChains([uint64[]]@([uint64]0x18157546950))
$afterChains=$pm.LastCanvasPresentNs()
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x000001815754DB50,DXGI,0,0,0,5.0,0.1,16.0,0,Composed: Flip,2.0,10.0,16.0,0.0,1.0,1.0,0.0,50000000')
$afterWindow=$pm.LastCanvasPresentNs()
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,0,6.0,0.1,16.0,0,Composed: Flip,2.0,15.5,16.0,0.0,1.0,1.0,0.0,60000000')
$afterCanvas=$pm.LastCanvasPresentNs()
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,1,7.0,0.1,16.0,0,Composed: Flip,2.0,0.0,0.0,0.0,1.0,1.0,0.0,70000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,1,8.0,0.1,16.0,0,Composed: Flip,2.0,12.0,0.0,0.0,1.0,1.0,0.0,80000000')
$null=$pm.ParseLine('layer-windows-gpu.exe,4936,0x0000018157546950,DXGI,0,512,true,9.0,0.1,16.0,0,Composed: Flip,2.0,12.0,0.0,0.0,1.0,1.0,0.0,90000000')
$afterDropped=$pm.LastCanvasPresentNs()
$pm.Dispose()
@{
 ignored=$ignored
 missing_dropped=$missingDropped
 header=$header
 before_chains=$beforeChains
 after_chains=$afterChains
 after_window=$afterWindow
 after_canvas=$afterCanvas
 after_dropped=$afterDropped
}|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'ignored': False,
            'missing_dropped': False,
            'header': True,
            'before_chains': 0,
            'after_chains': 1020000000,
            'after_window': 1020000000,
            'after_canvas': 6015500000,
            'after_dropped': 6015500000,
        })

    def test_drawing_tab_uses_compact_drawing_row_title(self):
        result = self.run_functions(('Drawing-Tab',), r'''
function Peer([string]$Id,[string]$Name,[string]$Title){
 $peer=[pscustomobject]@{Current=[pscustomobject]@{AutomationId=$Id;Name=$Name};Title=$Title}
 $peer|Add-Member ScriptMethod FindFirst {
  param($Scope,$Condition)
  [pscustomobject]@{Current=[pscustomobject]@{Name=$this.Title}}
 }
 $peer
}
function Tabs {if($script:mode -eq 'strip'){Peer 'drawing-tab-2' 'giga-panorama' ''}}
function Find([string]$Name,[switch]$Visible){if($Name -eq 'drawing-selector' -and $Visible -and $script:mode -eq 'compact'){Peer $Name '' ''}}
function Invoke-Id([string]$Id){$script:opened+=@($Id)}
function Control([string]$Name,[switch]$Arranged){if($Name -ne 'drawing-list' -or !$Arranged -or !$script:CapyPopups){throw 'Expected arranged owned drawing list'};$Name}
function Prefixed([string]$Pattern,$Within){
 if($Within -ne 'drawing-list' -or 'drawing-row-2' -notmatch $Pattern){throw 'Expected drawing rows'}
 Peer 'drawing-row-1' 'ItemContainer' 'Untitled 1'
 Peer 'drawing-row-2' 'ItemContainer' 'giga-panorama'
 Peer 'drawing-row-3' 'ItemContainer' 'giga-layers.capy'
}
$results=@{}
foreach($mode in 'strip','compact'){
 $script:opened=@();$script:CapyPopups=$false
 $selected=Drawing-Tab 'giga-panorama'
 $results[$mode]=@{id=$selected.Current.AutomationId;opened=$script:opened;popups=$script:CapyPopups}
}
$results|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'strip': {'id': 'drawing-tab-2', 'opened': [], 'popups': False},
            'compact': {'id': 'drawing-row-2', 'opened': ['drawing-selector'], 'popups': False},
        })

    def test_etw_session_parsing_and_headroom_guard(self):
        result = self.run_functions(('Parse-EtwSessions', 'Assert-EtwSessionHeadroom'), r'''
$sample=@(
 '',
 'Data Collector Set                      Type                          Status',
 '-------------------------------------------------------------------------------',
 'EventLog-System                         Trace                         Running',
 'CapyBench-1234                          Trace                         Running',
 '',
 'The command completed successfully.'
)
$parsed=@(Parse-EtwSessions $sample)
$ok=$true
$failed=$false
$lines=@('-------------------------------------------------------------------------------') + @(1..61 | ForEach-Object {"Session-$_                         Trace                         Running"}) + @('CapyBench-9999                     Trace                         Running', '')
function logman.exe { $global:LASTEXITCODE=0; $lines }
try { Assert-EtwSessionHeadroom 64 4 } catch { $failed = $_.Exception.Message -like '*62/64*' -and $_.Exception.Message -like '*CapyBench-9999*' }
@{parsed=$parsed;failed=$failed}|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {'parsed': ['EventLog-System', 'CapyBench-1234'], 'failed': True})

    def test_layers_list_uses_visible_native_route(self):
        result = self.run_functions(('Layers-List',), r'''
function Find([string]$Name,[switch]$Visible){
 if(!$Visible){throw "Expected visible peer: $Name"}
 if($Name -in $script:visible){[pscustomobject]@{Current=[pscustomobject]@{AutomationId=$Name}}}
}
function Invoke-Id([string]$Id){
 $script:activated+=@($Id)
 if($Id -in $script:visible){$script:visible+=@('layer-list')}
}
function Control([string]$Name,[switch]$Arranged){
 if(!$Arranged -or $Name -ne 'layer-list' -or $Name -notin $script:visible){throw "List was not arranged: $Name"}
 $Name
}
$results=@{}
foreach($scenario in 'visible','tab','column','unavailable'){
 $script:activated=@()
 $script:visible=@(switch($scenario){
  'visible' {'layer-list';'panel-tab-layers'}
  'tab' {'panel-tab-layers';'column-icon-layers'}
  'column' {'column-icon-layers'}
 })
 try {$list=Layers-List} catch {
  if($scenario -ne 'unavailable' -or $_.Exception.Message -ne 'The Layers panel has no visible tab or column control'){throw}
  $list=$null
 }
 $results[$scenario]=@{list=$list;activated=$script:activated}
}
$results|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'visible': {'list': 'layer-list', 'activated': []},
            'tab': {'list': 'layer-list', 'activated': ['panel-tab-layers']},
            'column': {'list': 'layer-list', 'activated': ['column-icon-layers']},
            'unavailable': {'list': None, 'activated': []},
        })

    def test_prepare_tap_clears_selections_and_prepares_unfilled_fill_target(self):
        result = self.run_functions(('Clear-Selection', 'Select-TopLayer', 'Prepare-Tap'), r'''
$script:events=@();$script:selected=$true;$script:rows=2;$script:topSelected=$false
function Find([string]$Name,[switch]$Visible,$Within){
 if($Name -eq 'canvas-bar-deselect' -and $script:selected){return [pscustomobject]@{Current=[pscustomobject]@{AutomationId=$Name}}}
 if($Name -eq 'layer-2-selection'){return [pscustomobject]@{Current=[pscustomobject]@{ItemStatus=$(if($script:topSelected){'Selected'}else{''})}}}
}
function Wait-Until([scriptblock]$Condition,[string]$Message){if(!(& $Condition)){throw $Message}}
function Wait-Idle{$script:events+=@('idle')}
function Layers-List{'layer-list'}
function Layer-Rows($List){$script:rows}
function Prefixed([string]$Pattern,$Within){
 @(
  [pscustomobject]@{Current=[pscustomobject]@{AutomationId='layer-row-1';BoundingRectangle=[Windows.Rect]::new(0,60,100,40)}}
  [pscustomobject]@{Current=[pscustomobject]@{AutomationId='layer-row-2';BoundingRectangle=[Windows.Rect]::new(0,20,100,40)}}
 )
}
function Control([string]$Name,[switch]$Arranged,$Within){[pscustomobject]@{Current=[pscustomobject]@{AutomationId=$Name;BoundingRectangle=[Windows.Rect]::new(10,30,80,20)}}}
function Center($Element){@(50,40)}
function Inject($Kind,$Contacts,$Path,$Pressure,$Name){$script:events+=@("inject:$Name");$script:topSelected=$true}
function Chord([uint16[]]$Modifiers,[uint16]$Key){
 $script:events+=@("chord:$($Modifiers -join '+'):$Key")
 if($Key -eq 0x44){$script:selected=$false}
 if($Key -eq 0x4E){$script:rows++}
}
function Navigation-Command([string]$Label){$script:events+=@("cmd:$Label")}
Prepare-Tap 'magic_wand' 1
$script:selected=$true
Prepare-Tap 'fill' 1
Prepare-Tap 'fill' 2
@{events=$script:events;selected=$script:selected;rows=$script:rows}|ConvertTo-Json -Compress
''')
        self.assertEqual(result, {
            'events': [
                'chord:17:68', 'idle',
                'chord:17:68', 'idle', 'inject:layer-top', 'chord:17+16:78', 'cmd:White', 'idle',
                'cmd:Clear Entire Layer', 'idle',
            ],
            'selected': False,
            'rows': 3,
        })

    def test_prepare_stroke_marks_reference_below_and_arms_clone_source(self):
        result = self.run_functions(('Invoke-OptionalCommand', 'Prepare-Stroke'), r'''
Add-Type -TypeDefinition @'
public static class CapyRowPointer {
 public static System.Collections.Generic.List<string> Calls = new System.Collections.Generic.List<string>();
 public static void Chord(uint pid, ushort[] modifiers, ushort key) { Calls.Add("chord:" + string.Join("+", modifiers) + ":" + key); }
 public static void Key(uint pid, ushort key) { Calls.Add("key:" + key); }
}
'@
$review=[pscustomobject]@{Id=1}
$script:events=@();$script:searchOpen=$false;$script:query='';$script:refEnabled=$true
function Navigation-Focus{$script:events+=@('focus')}
function Wait-Idle{$script:events+=@('idle')}
function Wait-Until([scriptblock]$Condition,[string]$Message){
 if([CapyRowPointer]::Calls.Contains('chord:17:75') -and !$script:searchOpen -and !$script:closed){$script:searchOpen=$true}
 if([CapyRowPointer]::Calls.Contains('key:27')){$script:searchOpen=$false;$script:closed=$true}
 if(!(& $Condition)){throw $Message}
}
function At([double]$X,[double]$Y){@([int]($X*1000),[int]($Y*1000))}
function Pen([int[]]$Path,[string]$Name){$script:events+=@("pen:$Name:$($Path[0]),$($Path[1]):$($Path.Length)");@{}}
function Navigation-Command([string]$Label){$script:events+=@("cmd:$Label")}
function Invoke-Id([string]$Id){
 $script:events+=@("invoke:$Id:$($script:query)")
 $script:searchOpen=$false;$script:closed=$true
}
function Find([string]$Name,[switch]$Visible){
 if($Name -eq 'command-search' -and $script:searchOpen){return [pscustomobject]@{Current=[pscustomobject]@{HasKeyboardFocus=$true}}}
 if($Name -eq 'command-result-0' -and $script:searchOpen -and $script:query){
  return [pscustomobject]@{Current=[pscustomobject]@{Name=$script:query;IsEnabled=$script:refEnabled}}
 }
}
function Control([string]$Name){
 $box=[pscustomobject]@{}
 $box|Add-Member ScriptMethod GetCurrentPattern {
  param($Pattern)
  $p=[pscustomobject]@{}
  $p|Add-Member ScriptMethod SetValue {param($v) $script:query=$v}
  $p
 }
 $box
}
function Run-Clone([bool]$RefEnabled){
 $script:events=@();$script:refEnabled=$RefEnabled;$script:searchOpen=$false;$script:closed=$false;$script:query=''
 [CapyRowPointer]::Calls.Clear()
 Prepare-Stroke 'Clone Stamp' 'draw.clone'
 @{events=$script:events;calls=@([CapyRowPointer]::Calls)}
}
$first=Run-Clone $true
$second=Run-Clone $false
$script:events=@()
Prepare-Stroke 'G-Pen' 'draw.gpen'
@{first=$first;second=$second;gpen=$script:events}|ConvertTo-Json -Compress -Depth 4
''')
        self.assertEqual(result, {
            'first': {
                'events': ['focus', 'invoke:command-result-0:Use layer below as reference', 'idle', 'cmd:Set Source', 'idle', 'focus', 'pen:draw.clone-source:250,500:12', 'idle'],
                'calls': ['chord:17:75'],
            },
            'second': {
                'events': ['focus', 'idle', 'cmd:Set Source', 'idle', 'focus', 'pen:draw.clone-source:250,500:12', 'idle'],
                'calls': ['chord:17:75', 'key:27'],
            },
            'gpen': [],
        })


class PalindromeTest(unittest.TestCase):
    def test_two_passes_run_a_b_b_a_with_each_first_pass_cold(self):
        self.assertEqual(bench.palindrome(['A', 'B'], 2, False), [('A', 1, True), ('B', 1, True), ('B', 2, False), ('A', 2, False)])

    def test_odd_pass_counts_keep_alternating_direction(self):
        self.assertEqual([version for version, _, _ in bench.palindrome(['A', 'B'], 3, False)], ['A', 'B', 'B', 'A', 'A', 'B'])

    def test_quick_runs_one_warm_pass_per_version(self):
        self.assertEqual(bench.palindrome(['A', 'B', 'C'], 4, True), [('A', 1, False), ('B', 1, False), ('C', 1, False)])


class CommandTest(unittest.TestCase):
    fixtures = {'photo': ROOT + '\\fixtures\\a\\photo.jpg', 'heavy': ROOT + '\\fixtures\\b\\heavy.capy', 'vector': ROOT + '\\fixtures\\c\\vector.capy'}

    def test_remote_paths_stay_under_the_private_agent_root(self):
        self.assertEqual(bench.remote('runs', 'r1', 'src/tools/performance/x.ps1'), ROOT + '\\runs\\r1\\src\\tools\\performance\\x.ps1')
        self.assertEqual(bench.transfer('versions', 'v1.0.15', 'pass-2'), 'AppData/Local/CapyCanvasAgent/bench/versions/v1.0.15/pass-2')

    def test_powershell_command_carries_the_whole_script_encoded(self):
        command = bench.powershell_command('surfacelaptop', "Write-Output 'it''s'")
        self.assertEqual(command[:3], ['ssh', 'surfacelaptop', 'powershell'])
        self.assertEqual(command[-2], '-EncodedCommand')
        self.assertTrue(decoded(command).startswith("$ErrorActionPreference='Stop'"))
        self.assertTrue(decoded(command).endswith("Write-Output 'it''s'"))

    def test_executables_need_unique_labels_and_exe_paths(self):
        self.assertEqual(bench.parse_executables(['v1.0.15=C:\\a\\CapyCanvas.exe']), {'v1.0.15': 'C:\\a\\CapyCanvas.exe'})
        for values in (['C:\\a\\CapyCanvas.exe'], ['v=C:\\a\\notes.txt'], ['v=C:\\a.exe', 'v=C:\\b.exe']):
            with self.subTest(values=values), self.assertRaises(ValueError):
                bench.parse_executables(values)

    def test_invocation_passes_cold_and_steps_only_when_asked(self):
        cold = bench.invocation('r1', 'surfacelaptop', 'v1.0.15', "C:\\o'neil\\CapyCanvas.exe", 1, True, self.fixtures, ['draw.pencil', 'undo'])
        self.assertIn("-Executable 'C:\\o''neil\\CapyCanvas.exe'", cold)
        self.assertIn(f"-Chain '{ROOT}\\runs\\r1\\chain.json' -Pass 1 -Cold -Device 'surfacelaptop' -Version 'v1.0.15'", cold)
        self.assertIn(f"-Documents @{{'photo'='{ROOT}\\fixtures\\a\\photo.jpg';'heavy'='{ROOT}\\fixtures\\b\\heavy.capy';"
                      f"'vector'='{ROOT}\\fixtures\\c\\vector.capy'}}", cold)
        self.assertIn(f"-OutputDirectory '{ROOT}\\versions\\v1.0.15' -Steps 'draw.pencil,undo'", cold)
        self.assertIn(f"& '{ROOT}\\runs\\r1\\src\\tools\\performance\\bench-chain-windows.ps1'", cold)
        self.assertIn(f"$log='{ROOT}\\runs\\r1\\v1.0.15-pass-1'", cold)
        warm = bench.invocation('r1', 'surfacelaptop', 'v1.0.15', 'C:\\b\\CapyCanvas.exe', 2, False, self.fixtures, [])
        self.assertNotIn('-Cold', warm)
        self.assertNotIn('-Steps', warm)

    def test_task_runs_in_the_interactive_session_limited_unless_elevated(self):
        limited, elevated = bench.task_script('CapyBench-r1', 'C:\\x\\a.ps1', False), bench.task_script('CapyBench-r1', 'C:\\x\\a.ps1', True)
        self.assertIn('-LogonType Interactive -RunLevel Limited', limited)
        self.assertIn('-RunLevel Highest', elevated)
        self.assertIn('''-Execute conhost.exe -Argument '"powershell.exe" -NoProfile -Sta -ExecutionPolicy Bypass -File "C:\\x\\a.ps1"\'''', limited)
        self.assertIn('LogonUI', limited)

    def test_upload_includes_input_ready_dependency(self):
        self.assertIn('apps/layer-windows/scripts/InputReady.ps1', bench.SOURCES)

    def test_wait_pass_ignores_empty_exit_code_while_running(self):
        states = [json.dumps({'state': 'Running', 'code': ''}), json.dumps({'state': 'Ready', 'code': '0'})]
        with patch.object(bench.time, 'sleep'), patch.object(bench, 'powershell', side_effect=states) as powershell:
            self.assertEqual(bench.wait_pass('surfacelaptop', 'CapyBench-r1', 'C:\\r\\p', 1), 0)
        self.assertEqual(powershell.call_count, 2)
        self.assertIn('code=[string]$code', powershell.call_args_list[0].args[1])

    def test_cleanup_stops_only_the_launched_executable(self):
        script = bench.cleanup_script('CapyBench-r1', 'C:\\b\\CapyCanvas.exe', 'C:\\r\\pass-1')
        self.assertIn("Unregister-ScheduledTask -TaskName 'CapyBench-r1'", script)
        self.assertIn("'C:\\r\\pass-1\\process-id.txt'", script)
        self.assertIn("$app.Path -eq 'C:\\b\\CapyCanvas.exe'", script)
        self.assertIn("$ownedTask.State -in 'Running','Queued'", script)
        self.assertIn('logman.exe stop "CapyBench-$appPid" -ets', script)
        self.assertTrue(script.endswith("Write-Output 'cleanup complete'"))

    def test_windows_runner_stops_etw_session_and_checks_headroom(self):
        text = (bench.REPO / 'tools/performance/bench-chain-windows.ps1').read_text()
        self.assertIn('function Stop-PresentMonSession', text)
        self.assertIn('function Assert-EtwSessionHeadroom', text)
        self.assertIn('logman.exe stop $Session -ets', text)
        self.assertIn('logman.exe query -ets', text)
        self.assertIn("'--stop_existing_session'", text)
        self.assertIn('if((Test-IsElevated) -and (Test-Path -LiteralPath $PresentMon)){Assert-EtwSessionHeadroom}', text)
        self.assertIn('Stop-PresentMonSession $script:presentMonSession', text)
        self.assertIn('Stop-PresentMonSession "CapyBench-$($review.Id)"', text)

    def test_windows_runner_settles_on_presentmon_canvas_presents(self):
        text = (bench.REPO / 'tools/performance/bench-chain-windows.ps1').read_text()
        self.assertIn('class CapyBenchPresentMon', text)
        self.assertIn("'--output_stdout'", text)
        self.assertNotIn("'--output_file'", text)
        self.assertIn('function Last-CanvasPresent', text)
        self.assertIn('function Set-CanvasChains', text)
        self.assertIn("else{{Canvas-Ready}}", text)
        self.assertNotIn('$oHash -ne $oLast', text)
        self.assertNotIn('if($Stable -or $null -ne $Changed){$oHash=Screen-Hash', text)

    def test_windows_runner_filters_dropped_presents(self):
        text = (bench.REPO / 'tools/performance/bench-chain-windows.ps1').read_text()
        self.assertIn('public static bool IsDisplayed(string dropped,double shownMs)', text)
        self.assertIn('name.Equals("Dropped",StringComparison.OrdinalIgnoreCase)', text)
        self.assertIn('if(!IsDisplayed(parts[droppedCol],shown))return true;', text)
        self.assertIn('[CapyBenchPresentMon]::IsDisplayed([string]$row.Dropped,$shown)', text)

    def test_windows_runner_restores_paint_layer_and_prepares_retouching_strokes(self):
        text = (bench.REPO / 'tools/performance/bench-chain-windows.ps1').read_text()
        self.assertIn('function Invoke-OptionalCommand([string]$Label)', text)
        self.assertIn('function Prepare-Stroke([string]$Label,[string]$StepId)', text)
        self.assertIn("Invoke-OptionalCommand 'Use layer below as reference'", text)
        self.assertIn("Navigation-Command 'Set Source'", text)
        self.assertIn('Pen (@(At .25 .5)*6) "$StepId-source"', text)
        stroke_block = text[text.index('stroke={param($s,$e)'):text.index('gesture={param($s,$e)')]
        self.assertIn("elseif($active -and $chainData.documents.$active.kind -eq 'photo'){Select-TopLayer}", stroke_block)
        self.assertIn('Prepare-Stroke $label $s.id', stroke_block)
        self.assertLess(stroke_block.index('Select-TopLayer'), stroke_block.index('Prepare-Stroke $label $s.id'))
        self.assertLess(stroke_block.index('Prepare-Stroke $label $s.id'), stroke_block.index('"$($s.id)-priming"'))

    def test_windows_runner_script_scope_variables_do_not_collide_case_insensitively(self):
        runner = bench.REPO / 'tools/performance/bench-chain-windows.ps1'
        text = runner.read_text()
        ps = re.sub(r"@'.*?\n'@", '', text, flags=re.S)
        param_match = re.match(r'\s*param\s*\((.*?)\n\)', ps, flags=re.S)
        self.assertIsNotNone(param_match)
        param_names = []
        for line in param_match.group(1).splitlines():
            lhs = line.split('=', 1)[0]
            param_names.extend(re.findall(r'\$([A-Za-z_][A-Za-z0-9_]*)', lhs))
        names_by_lower = {}
        for name in param_names:
            names_by_lower.setdefault(name.lower(), set()).add(name)
        in_sq = in_dq = False
        depth = 0
        for lineno, line in enumerate(ps.splitlines(), 1):
            for match in re.finditer(r'\$script:([A-Za-z_][A-Za-z0-9_]*)', line):
                name = match.group(1)
                names_by_lower.setdefault(name.lower(), set()).add(name)
            j = 0
            top = []
            while j < len(line):
                ch = line[j]
                if in_sq:
                    if ch == "'":
                        if j + 1 < len(line) and line[j + 1] == "'":
                            j += 2
                            continue
                        in_sq = False
                    j += 1
                    continue
                if in_dq:
                    if ch == '`' and j + 1 < len(line):
                        j += 2
                        continue
                    if ch == '"':
                        in_dq = False
                    j += 1
                    continue
                if ch == '#':
                    break
                if ch == "'":
                    in_sq = True
                elif ch == '"':
                    in_dq = True
                elif ch == '{':
                    depth += 1
                elif ch == '}':
                    depth -= 1
                elif depth == 0:
                    top.append(ch)
                j += 1
            if lineno > param_match.group(0).count('\n') + 1:
                for match in re.finditer(r'\$(?:script:)?([A-Za-z_][A-Za-z0-9_]*)\s*=', ''.join(top)):
                    name = match.group(1)
                    names_by_lower.setdefault(name.lower(), set()).add(name)
        collisions = {low: sorted(forms) for low, forms in names_by_lower.items() if len(forms) > 1}
        self.assertEqual(collisions, {}, f'Case-insensitive script-scope variable collisions: {collisions}')
        pwsh = shutil.which('pwsh') or (shutil.which('powershell') if sys.platform == 'win32' else None)
        if pwsh:
            setup_end = text.index('function Ns([long]$Ticks)')
            preamble = text[:setup_end]
            body = preamble[preamble.index('$review=$null'):]
            probe = (
                param_match.group(0) + '\n$chainData=[pscustomobject]@{steps=@()}\n' + body
                + '\n@{present_mon=$PresentMon;stream=$presentMonStream}|ConvertTo-Json -Compress\n'
            )
            with tempfile.NamedTemporaryFile('w', suffix='.ps1', delete=False) as handle:
                handle.write(probe)
                probe_path = Path(handle.name)
            self.addCleanup(probe_path.unlink, missing_ok=True)
            invoke = (
                f"& '{str(probe_path).replace(chr(39), chr(39) * 2)}' "
                "-Executable 'C:\\app.exe' -Chain 'C:\\chain.json' -Pass 1 "
                "-Device 'surfacepro' -Version 'v' -Documents @{} -OutputDirectory 'C:\\out' "
                "-PresentMon 'C:\\tools\\PresentMon.exe'"
            )
            result = subprocess.run(
                [pwsh, '-NoProfile', '-NonInteractive', '-EncodedCommand',
                 base64.b64encode(invoke.encode('utf-16-le')).decode()],
                capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), {'present_mon': 'C:\\tools\\PresentMon.exe', 'stream': None})


class RunTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix='capy-bench-windows-test-')
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.inputs = {name: self.folder / name for name in ('chain.json', 'photo.jpg', 'heavy.capy', 'vector.capy', 'giga-square.jpg', 'giga-panorama.png',
                                                             'giga-layers.capy')}
        for name, path in self.inputs.items():
            path.write_text(name)
        self.inputs['chain.json'].write_text((bench.REPO / 'tools/performance/bench-chain.json').read_text())
        self.calls, self.tasks, self.free = [], [], 1 << 40

    def remote_shell(self, command, timeout=600):
        self.calls.append(command)
        if command[0] == 'scp':
            source, target = command[-2], Path(command[-1])
            if source.startswith('surfacelaptop:AppData/Local/CapyCanvasAgent/bench/versions/'):
                (target / source.rsplit('/', 1)[1]).mkdir(parents=True)
                (target / source.rsplit('/', 1)[1] / 'pass.json').write_text('{}')
            elif source.startswith('surfacelaptop:'):
                target.write_text('log')
            return ''
        script = decoded(command)
        if 'AvailableFreeSpace' in script:
            return str(self.free)
        if 'Get-FileHash' in script:
            name = re.search(r"Test-Path -LiteralPath '([^']*)'", script)[1].rsplit('\\', 1)[1]
            return hashlib.sha256(self.inputs[name].read_bytes()).hexdigest().upper()
        if 'Register-ScheduledTask' in script:
            self.tasks.append(script.split('-File "')[1].split('"')[0])
        if 'ConvertTo-Json -Compress' in script:
            return json.dumps({'state': 'Ready', 'code': '0'})
        if script.endswith("\\pass-1'") or script.endswith("\\pass-2'"):
            return 'True'
        return ''

    def test_passes_run_in_order_and_land_in_the_run_layout(self):
        with patch.object(Path, 'home', return_value=self.folder), patch.object(bench, 'run', self.remote_shell), patch.object(bench.time, 'sleep'), \
                contextlib.redirect_stdout(io.StringIO()):
            code = bench.main(['--exe', 'v1.0.15=C:\\a\\CapyCanvas.exe', '--exe', 'g0123456789=C:\\b\\CapyCanvas.exe', '--devices', 'surfacelaptop',
                               '--photo', str(self.inputs['photo.jpg']), '--fixtures', str(self.folder),
                               '--chain', str(self.inputs['chain.json']), '--run-id', 'r1'])
        self.assertEqual(code, 0)
        self.assertEqual([path.rsplit('\\', 1)[1] for path in self.tasks],
                         ['v1.0.15-pass-1.ps1', 'g0123456789-pass-1.ps1', 'g0123456789-pass-2.ps1', 'v1.0.15-pass-2.ps1'])
        self.assertFalse([call for call in self.calls if call[0] == 'scp' and call[-2].endswith(('.jpg', '.capy'))])
        out = self.folder / 'capy-bench/runs/r1'
        record = json.loads((out / 'run.json').read_text())
        self.assertEqual(record['versions'], ['v1.0.15', 'g0123456789'])
        passes = record['devices']['surfacelaptop']['passes']
        self.assertEqual([(p['version'], p['pass'], p['cold'], p['exit_code']) for p in passes],
                         [('v1.0.15', 1, True, 0), ('g0123456789', 1, True, 0), ('g0123456789', 2, False, 0), ('v1.0.15', 2, False, 0)])
        for p in passes:
            self.assertTrue((out / p['directory'] / 'pass.json').is_file())
            self.assertTrue((out / p['directory'] / 'runner.log').is_file())

    def test_unknown_devices_and_missing_files_stop_before_any_command(self):
        common = ['--exe', 'v=C:\\a\\CapyCanvas.exe', '--photo', str(self.inputs['photo.jpg']), '--fixtures', str(self.folder)]
        for extra in (['--devices', 'desktop', '--chain', str(self.inputs['chain.json'])], ['--devices', 'surfacepro', '--chain', str(self.folder / 'none.json')],
                      ['--devices', 'surfacepro', '--chain', str(self.inputs['chain.json']), '--fixtures', str(self.folder / 'none')]):
            with self.subTest(extra=extra), patch.object(bench, 'run', self.remote_shell), patch('sys.stderr'), self.assertRaises(SystemExit):
                bench.main(common + extra)
        self.assertEqual(self.calls, [])

    def gigapixel(self):
        return bench.main(['--exe', 'g0123456789=C:\\b\\CapyCanvas.exe', '--devices', 'surfacelaptop', '--fixtures', str(self.folder),
                           '--chain', str(bench.REPO / 'tools/performance/bench-gigapixel.json'), '--run-id', 'g1'])

    def test_gigapixel_chain_runs_one_cold_pass_of_one_version_with_its_documents(self):
        with patch.object(Path, 'home', return_value=self.folder), patch.object(bench, 'run', self.remote_shell), patch.object(bench.time, 'sleep'), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(self.gigapixel(), 0)
        self.assertEqual([path.rsplit('\\', 1)[1] for path in self.tasks], ['g0123456789-pass-1.ps1'])
        self.assertIn('about 20 min', output.getvalue())
        device = json.loads((self.folder / 'capy-bench/runs/g1/run.json').read_text())['devices']['surfacelaptop']
        self.assertEqual(device['order'], [{'version': 'g0123456789', 'pass': 1, 'cold': True}])
        self.assertEqual(device['free_disk_kib'], {'before': 1 << 30, 'after': 1 << 30})
        probed = [re.search(r"Test-Path -LiteralPath '([^']*)'", decoded(call))[1].rsplit('\\', 1)[1]
                  for call in self.calls if call[0] == 'ssh' and 'Get-FileHash' in decoded(call)]
        self.assertEqual(probed, ['giga-square.jpg', 'giga-panorama.png', 'giga-layers.capy'])

    def test_gigapixel_chain_refuses_a_pc_without_room(self):
        self.free = 9 << 30
        with patch.object(Path, 'home', return_value=self.folder), patch.object(bench, 'run', self.remote_shell), patch.object(bench.time, 'sleep'), \
                contextlib.redirect_stdout(io.StringIO()), patch('sys.stderr', new_callable=io.StringIO) as errors:
            self.assertEqual(self.gigapixel(), 1)
        self.assertIn('surfacelaptop has 9.0 GiB free but this chain needs 10.0 GiB', errors.getvalue())
        self.assertEqual(self.tasks, [])


if __name__ == '__main__':
    unittest.main()
