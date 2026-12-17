Add-Type -AssemblyName System.Drawing, System.Windows.Forms, UIAutomationClient, UIAutomationTypes
if (!('CtkInput' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class CtkInput {
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int x, y; }
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int left, top, right, bottom; }
    [StructLayout(LayoutKind.Sequential)] struct POINTER_INFO {
        public int pointerType; public uint pointerId; public uint frameId; public uint pointerFlags;
        public IntPtr sourceDevice; public IntPtr hwndTarget; public POINT ptPixelLocation; public POINT ptHimetricLocation;
        public POINT ptPixelLocationRaw; public POINT ptHimetricLocationRaw; public uint dwTime; public uint historyCount;
        public int InputData; public uint dwKeyStates; public ulong PerformanceCount; public int ButtonChangeType;
    }
    [StructLayout(LayoutKind.Sequential)] struct POINTER_PEN_INFO {
        public POINTER_INFO pointerInfo; public uint penFlags; public uint penMask; public uint pressure; public uint rotation; public int tiltX; public int tiltY;
    }
    [StructLayout(LayoutKind.Explicit)] struct POINTER_TYPE_INFO { [FieldOffset(0)] public int type; [FieldOffset(8)] public POINTER_PEN_INFO penInfo; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)] struct INPUT { [FieldOffset(0)] public uint type; [FieldOffset(8)] public KEYBDINPUT ki; [FieldOffset(8)] public ulong pad0; [FieldOffset(16)] public ulong pad1; [FieldOffset(24)] public ulong pad2; [FieldOffset(32)] public ulong pad3; }
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr CreateSyntheticPointerDevice(int pointerType, uint maxCount, int mode);
    [DllImport("user32.dll", SetLastError = true)] static extern bool InjectSyntheticPointerInput(IntPtr device, [In] POINTER_TYPE_INFO[] info, uint count);
    [DllImport("user32.dll")] static extern void DestroySyntheticPointerDevice(IntPtr device);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref POINT point);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window, uint flags);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint attach, uint to, bool connect);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr window);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr window, int command);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out RECT rect);
    delegate bool EnumProc(IntPtr window, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr parameter);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    public static IntPtr MainWindow(int processId) {
        IntPtr best = IntPtr.Zero; long area = 0;
        EnumWindows((window, parameter) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            RECT rect;
            if (owner == processId && IsWindowVisible(window) && GetWindowRect(window, out rect)) {
                long size = (long)(rect.right - rect.left) * (rect.bottom - rect.top);
                if (size > area) { area = size; best = window; }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }
    public static bool Foreground(IntPtr window) {
        if (GetAncestor(GetForegroundWindow(), 3) == window) return true;
        uint ignored;
        uint holder = GetWindowThreadProcessId(GetForegroundWindow(), out ignored);
        uint self = GetCurrentThreadId();
        bool attached = holder != 0 && holder != self && AttachThreadInput(self, holder, true);
        try {
            if (IsIconic(window)) ShowWindow(window, 9);
            BringWindowToTop(window);
            SetForegroundWindow(window);
        } finally { if (attached) AttachThreadInput(self, holder, false); }
        return GetAncestor(GetForegroundWindow(), 3) == window;
    }
    public static bool Close(IntPtr window) { return PostMessage(window, 0x0010, IntPtr.Zero, IntPtr.Zero); }
    public static int[] Bounds(IntPtr window) {
        RECT rect;
        if (!GetWindowRect(window, out rect)) return new int[0];
        return new[] { rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top };
    }
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint count, INPUT[] inputs, int size);
    const uint InRange = 0x2, InContact = 0x4, Primary = 0x2000, Down = 0x10000, Update = 0x20000, Up = 0x40000;
    static POINTER_TYPE_INFO Pen(uint flags, int x, int y, uint frame, uint pressure) {
        var info = new POINTER_TYPE_INFO();
        info.type = 3;
        info.penInfo.pointerInfo.pointerType = 3;
        info.penInfo.pointerInfo.frameId = frame;
        info.penInfo.pointerInfo.pointerFlags = flags;
        info.penInfo.pointerInfo.ptPixelLocation.x = x;
        info.penInfo.pointerInfo.ptPixelLocation.y = y;
        info.penInfo.penMask = 0x1;
        info.penInfo.pressure = pressure;
        return info;
    }
    static void Inject(IntPtr device, POINTER_TYPE_INFO info) {
        if (!InjectSyntheticPointerInput(device, new[] { info }, 1)) throw new InvalidOperationException("Pen injection failed: " + Marshal.GetLastWin32Error());
        Thread.Sleep(8);
    }
    public static string Stroke(IntPtr window) {
        RECT client;
        if (!GetClientRect(window, out client)) throw new InvalidOperationException("No client area");
        var origin = new POINT();
        ClientToScreen(window, ref origin);
        int width = client.right - client.left, height = client.bottom - client.top;
        int x0 = origin.x + width * 2 / 5, x1 = origin.x + width * 3 / 5, y0 = origin.y + height * 2 / 5, y1 = origin.y + height * 3 / 5;
        var device = CreateSyntheticPointerDevice(3, 1, 1);
        if (device == IntPtr.Zero) throw new InvalidOperationException("No synthetic pen: " + Marshal.GetLastWin32Error());
        try {
            uint frame = 1;
            for (int i = 0; i < 6; i++) Inject(device, Pen(InRange | Update | Primary, x0, y0, frame++, 0));
            Inject(device, Pen(InRange | InContact | Down | Primary, x0, y0, frame++, 512));
            for (int i = 1; i <= 60; i++) Inject(device, Pen(InRange | InContact | Update | Primary, x0 + (x1 - x0) * i / 60, y0 + (y1 - y0) * i / 60, frame++, 512));
            Inject(device, Pen(InRange | Up | Primary, x1, y1, frame++, 0));
            Inject(device, Pen(Update | Primary, x1, y1, frame++, 0));
        } finally { DestroySyntheticPointerDevice(device); }
        return x0 + "," + y0 + " -> " + x1 + "," + y1;
    }
    public static void Type(string text) {
        var inputs = new INPUT[text.Length * 2];
        for (int i = 0; i < text.Length; i++) {
            inputs[2 * i].type = 1; inputs[2 * i].ki.wScan = text[i]; inputs[2 * i].ki.dwFlags = 4;
            inputs[2 * i + 1].type = 1; inputs[2 * i + 1].ki.wScan = text[i]; inputs[2 * i + 1].ki.dwFlags = 6;
        }
        if (SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(INPUT))) != inputs.Length) throw new InvalidOperationException("Text injection failed: " + Marshal.GetLastWin32Error());
    }
    public static void Keys(ushort[] down) {
        var inputs = new INPUT[down.Length * 2];
        for (int i = 0; i < down.Length; i++) {
            inputs[i].type = 1; inputs[i].ki.wVk = down[i];
            var up = inputs.Length - 1 - i;
            inputs[up].type = 1; inputs[up].ki.wVk = down[i]; inputs[up].ki.dwFlags = 2;
        }
        if (SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(INPUT))) != inputs.Length) throw new InvalidOperationException("Key injection failed: " + Marshal.GetLastWin32Error());
    }
}
'@
}
$CtkWaitScale = if ($env:CAPY_WAIT_SCALE) { [int]$env:CAPY_WAIT_SCALE } else { 1 }

function Wait-CtkUntil([scriptblock]$Condition, [string]$Message, [int]$Seconds = 30) {
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds * $CtkWaitScale)
    while (!(& $Condition)) {
        if ([DateTime]::UtcNow -ge $deadline) { throw $Message }
        Start-Sleep -Milliseconds 200
    }
}

function Write-CtkContext($Review, [string]$Run) {
    if (!$env:CAPY_FIXTURE_CONTEXT) { return }
    [ordered]@{run = $Run; trace_directory = $Run; process_id = $Review.Id; process_start_utc = $Review.StartTime.ToUniversalTime().ToString('o'); windows = @(); closes = @()} |
        ConvertTo-Json | Set-Content -LiteralPath $env:CAPY_FIXTURE_CONTEXT -Encoding UTF8
}

function Start-CtkReview([string]$Executable, [string]$Run, [string[]]$Files) {
    $env:CAPY_LATENCY_TRACE = '1'
    $arguments = @($Files | ForEach-Object { '"' + $_ + '"' })
    $review = if ($arguments.Count) { Start-Process -FilePath $Executable -ArgumentList $arguments -WorkingDirectory $Run -PassThru } else { Start-Process -FilePath $Executable -WorkingDirectory $Run -PassThru }
    $null = $review.Handle
    Write-CtkContext $review $Run
    $review
}

function Wait-CtkReady($Review, [string]$Storage, [string]$Label) {
    Wait-CtkUntil { $Review.Refresh(); $Review.HasExited -or [CtkInput]::MainWindow($Review.Id) -ne [IntPtr]::Zero } "The $Label did not open its window." 60
    if ($Review.HasExited) { throw "The $Label exited with code $($Review.ExitCode)." }
    Wait-CtkUntil { @(Get-ChildItem -LiteralPath $Storage -Recurse -File -Filter 'workspaces.sqlite3' -ErrorAction SilentlyContinue).Count } "The $Label did not open its workspace store." 60
    $run = Split-Path $env:CAPY_STORAGE_DIR
    try { Wait-CtkUntil { $Review.Refresh(); @(Get-ChildItem -LiteralPath $run -File -Filter "presentation-probe-$($Review.Id)-*.json" -ErrorAction SilentlyContinue).Count } "The $Label was not ready to paint." 180 }
    catch { Save-CtkScreen (Join-Path $run "launch-$($Review.Id).png"); throw }
}

function Get-CtkCentreBrightness($Review) {
    $bounds = [CtkInput]::Bounds([CtkInput]::MainWindow($Review.Id))
    if ($bounds.Count -ne 4 -or $bounds[2] -le 0 -or $bounds[3] -le 0) { return -1 }
    $bitmap = [System.Drawing.Bitmap]::new(16, 16)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen([int]($bounds[0] + $bounds[2] / 2 - 8), [int]($bounds[1] + $bounds[3] / 2 - 8), 0, 0, $bitmap.Size)
        $total = 0
        for ($x = 0; $x -lt 16; $x++) { for ($y = 0; $y -lt 16; $y++) { $color = $bitmap.GetPixel($x, $y); $total += ($color.R + $color.G + $color.B) / 3 } }
        $total / 256
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
}

function Save-CtkScreen([string]$Path) {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = [System.Drawing.Bitmap]::new($bounds.Width, $bounds.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try { $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size); $bitmap.Save($Path) } finally { $graphics.Dispose(); $bitmap.Dispose() }
}

function Get-CtkWindows($Review) {
    $owned = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ProcessIdProperty, $Review.Id)
    @([System.Windows.Automation.AutomationElement]::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, $owned))
}

function Find-CtkNamed($Review, [string]$Name) {
    $named = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    foreach ($window in Get-CtkWindows $Review) {
        if ($window.Current.Name -ceq $Name) { return $window }
        $found = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $named)
        if ($found) { return $found }
    }
}

function Find-CtkDialog($Review) {
    $dialog = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ClassNameProperty, '#32770')
    foreach ($window in Get-CtkWindows $Review) {
        if ($window.Current.ClassName -eq '#32770') { return $window }
        $found = $window.FindFirst([System.Windows.Automation.TreeScope]::Children, $dialog)
        if ($found) { return $found }
    }
}

function Write-CtkWindows($Review, [string]$Path) {
    $all = [System.Windows.Automation.Condition]::TrueCondition
    @(Get-CtkWindows $Review | ForEach-Object {
        [ordered]@{class = $_.Current.ClassName; name = $_.Current.Name; focused = [System.Windows.Automation.AutomationElement]::FocusedElement.Current.Name
            children = @($_.FindAll([System.Windows.Automation.TreeScope]::Children, $all) | ForEach-Object { "$($_.Current.ControlType.ProgrammaticName) $($_.Current.Name)" })}
    }) | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $Path
}

function Focus-CtkWindow($Review) {
    $Review.Refresh()
    $window = [CtkInput]::MainWindow($Review.Id)
    Wait-CtkUntil { [CtkInput]::Foreground($window) } 'The app window did not become the foreground window.'
}

function Send-CtkKeys($Review, [uint16[]]$Keys) {
    Focus-CtkWindow $Review
    [CtkInput]::Keys($Keys)
}

function Get-CtkToggle($Review, [string]$Name) {
    Wait-CtkUntil { $script:toggle = Find-CtkNamed $Review $Name; $null -ne $script:toggle } "Preferences has no '$Name' switch."
    $script:toggle.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
}

function Invoke-CtkPreferences($Review, [string]$Setting, [switch]$Change) {
    Send-CtkKeys $Review @(0x11, 0xBC)
    Wait-CtkUntil { $null -ne (Find-CtkNamed $Review 'Preferences') } 'Ctrl+, did not open Preferences.'
    $pattern = Get-CtkToggle $Review $Setting
    if ($Change) {
        $before = $pattern.Current.ToggleState
        $pattern.Toggle()
        Wait-CtkUntil { (Get-CtkToggle $Review $Setting).Current.ToggleState -ne $before } "'$Setting' did not change."
    }
    $state = (Get-CtkToggle $Review $Setting).Current.ToggleState
    Save-CtkScreen (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) "preferences-$($Review.Id).png")
    Send-CtkKeys $Review @(0x1B)
    Wait-CtkUntil { $null -eq (Find-CtkNamed $Review 'Preferences') } 'Escape did not close Preferences.'
    $state
}

function New-CtkDrawing($Review) {
    Send-CtkKeys $Review @(0x11, 0x4E)
    Wait-CtkUntil { $null -ne (Find-CtkNamed $Review 'Create') } 'Ctrl+N did not open New Drawing.'
    Send-CtkKeys $Review @(0x0D)
    Wait-CtkUntil { $null -eq (Find-CtkNamed $Review 'Create') -and $null -eq (Find-CtkNamed $Review 'New drawing') } 'New Drawing did not open a canvas.'
}

function Invoke-CtkPenStroke($Review) {
    Focus-CtkWindow $Review
    Wait-CtkUntil { $script:paper = Get-CtkCentreBrightness $Review; $script:paper -gt 128 } 'The window centre is not paper, so the pen has nothing to paint on.'
    [CtkInput]::Stroke([CtkInput]::MainWindow($Review.Id)) | Set-Content (Join-Path (Split-Path $env:CAPY_STORAGE_DIR) 'stroke.txt')
    Wait-CtkUntil { (Get-CtkCentreBrightness $Review) -lt $script:paper - 4 } 'The pen stroke did not reach the paper.'
}

function Save-CtkDrawing($Review, [string]$Path) {
    Send-CtkKeys $Review @(0x11, 0x53)
    try { Wait-CtkUntil { $script:dialog = Find-CtkDialog $Review; $null -ne $script:dialog } 'Ctrl+S did not open the save dialog.' }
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

function Close-CtkReview($Review) {
    $Review.Refresh()
    if (![CtkInput]::Close([CtkInput]::MainWindow($Review.Id))) { throw 'The app did not accept Close.' }
    if (!$Review.WaitForExit(30000 * $CtkWaitScale)) { throw 'The app did not close within 30 seconds; an unsaved-changes prompt may be open.' }
    if ($Review.ExitCode -ne 0) { throw "The app closed with exit code $($Review.ExitCode)." }
}

function Wait-CtkTitle($Review, [string]$Name) {
    Wait-CtkUntil { @(Get-CtkWindows $Review | Where-Object { $_.Current.Name -like "*$Name*" }).Count } "The reopened window title does not name $Name."
}
