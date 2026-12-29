param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Out,
    [Parameter(Mandatory)][string]$PresentMon,
    [int]$Strokes = 3,
    [int]$StrokeSeconds = 5
)
$ErrorActionPreference = 'Stop'
Add-Type -Namespace Win -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
[void][Win.Dpi]::SetProcessDPIAware()
. (Join-Path $PSScriptRoot 'CtkFixture.ps1')
if (!('CtkMotion' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class CtkMotion {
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
    [DllImport("user32.dll", SetLastError = true)] static extern IntPtr CreateSyntheticPointerDevice(int pointerType, uint maxCount, int mode);
    [DllImport("user32.dll", SetLastError = true)] static extern bool InjectSyntheticPointerInput(IntPtr device, [In] POINTER_TYPE_INFO[] info, uint count);
    [DllImport("user32.dll")] static extern void DestroySyntheticPointerDevice(IntPtr device);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref POINT point);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr window, int command);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("kernel32.dll")] static extern bool QueryPerformanceCounter(out long value);
    [DllImport("kernel32.dll")] static extern bool QueryPerformanceFrequency(out long value);
    [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);
    const uint InRange = 0x2, InContact = 0x4, Primary = 0x2000, Down = 0x10000, Update = 0x20000, Up = 0x40000;
    static long freq;
    public static void Init() { QueryPerformanceFrequency(out freq); timeBeginPeriod(1); }
    public static long Qpc() { long v; QueryPerformanceCounter(out v); return v; }
    public static long Freq() { return freq; }
    public static void WaitUntil(long target) {
        for (;;) {
            long now = Qpc();
            if (now >= target) return;
            double ms = (target - now) * 1000.0 / freq;
            if (ms > 2.5) Thread.Sleep(1);
        }
    }
    public static void Maximize(IntPtr window) { ShowWindow(window, 3); }
    public static void Restore(IntPtr window) { ShowWindow(window, 9); }
    public static void Place(IntPtr window, int x, int y, int w, int h) { SetWindowPos(window, IntPtr.Zero, x, y, w, h, 0x0004 | 0x0010); }
    public static int[] Client(IntPtr window) {
        RECT r; GetClientRect(window, out r);
        POINT o = new POINT(); ClientToScreen(window, ref o);
        return new[] { o.x, o.y, r.right - r.left, r.bottom - r.top };
    }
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
    public static int Failures;
    public static string FirstFailure = "";
    static void Inject(IntPtr device, POINTER_TYPE_INFO info) {
        if (InjectSyntheticPointerInput(device, new[] { info }, 1)) return;
        Failures++;
        if (FirstFailure.Length == 0) FirstFailure = "error " + Marshal.GetLastWin32Error() + " flags=0x" + info.penInfo.pointerInfo.pointerFlags.ToString("x") + " at " + info.penInfo.pointerInfo.ptPixelLocation.x + "," + info.penInfo.pointerInfo.ptPixelLocation.y;
    }
    public static long[] PenCircle(IntPtr window, double seconds, double hz, double revolutionSeconds, double radiusFraction) {
        int[] c = Client(window);
        double cx = c[0] + c[2] * 0.5, cy = c[1] + c[3] * 0.5, radius = Math.Min(c[2], c[3]) * radiusFraction;
        var device = CreateSyntheticPointerDevice(3, 1, 1);
        if (device == IntPtr.Zero) throw new InvalidOperationException("No synthetic pen: " + Marshal.GetLastWin32Error());
        long begin, end, count = 0;
        try {
            uint frame = 1;
            long step = (long)(freq / hz);
            Func<double, int[]> at = delegate(double t) {
                double a = 2 * Math.PI * t / revolutionSeconds;
                return new[] { (int)Math.Round(cx + radius * Math.Cos(a)), (int)Math.Round(cy + radius * Math.Sin(a)) };
            };
            int[] p = at(0);
            long next = Qpc();
            for (int i = 0; i < 8; i++) { Inject(device, Pen(InRange | Update | Primary, p[0], p[1], frame++, 0)); next += step; WaitUntil(next); }
            begin = Qpc();
            Inject(device, Pen(InRange | InContact | Down | Primary, p[0], p[1], frame++, 512));
            count++;
            long total = (long)(seconds * hz);
            for (long i = 1; i <= total; i++) {
                next += step; WaitUntil(next);
                p = at(i / hz);
                Inject(device, Pen(InRange | InContact | Update | Primary, p[0], p[1], frame++, 400 + (uint)(300 * (0.5 + 0.5 * Math.Sin(i / hz * 3)))));
                count++;
            }
            end = Qpc();
            Inject(device, Pen(InRange | Up | Primary, p[0], p[1], frame++, 0));
            Inject(device, Pen(Update | Primary, p[0], p[1], frame++, 0));
        } finally { DestroySyntheticPointerDevice(device); }
        return new[] { begin, end, count };
    }
    static IntPtr Pack(int lo, int hi) { return (IntPtr)(((hi & 0xffff) << 16) | (lo & 0xffff)); }
    public static long[] MouseSweep(IntPtr window, int x0, int y0, int x1, int y1, double seconds, double hz) {
        long step = (long)(freq / hz), next = Qpc(), begin = next; long total = (long)(seconds * hz), count = 0;
        for (long i = 0; i <= total; i++) {
            double t = (double)i / total; double ph = t * 6 % 2; if (ph > 1) ph = 2 - ph;
            int x = (int)(x0 + (x1 - x0) * ph), y = (int)(y0 + (y1 - y0) * ph);
            PostMessage(window, 0x0200, IntPtr.Zero, Pack(x, y)); count++;
            next += step; WaitUntil(next);
        }
        return new[] { begin, Qpc(), count };
    }
    public static void Key(IntPtr window, int vk, int scan) {
        PostMessage(window, 0x0100, (IntPtr)vk, (IntPtr)(1 | (scan << 16)));
        Thread.Sleep(30);
        PostMessage(window, 0x0101, (IntPtr)vk, (IntPtr)(unchecked((int)0xC0000001) | (scan << 16)));
    }
    public static void MouseTo(IntPtr window, int x, int y) { PostMessage(window, 0x0200, IntPtr.Zero, Pack(x, y)); }
    public static void Click(IntPtr window, int x, int y, bool right) {
        PostMessage(window, 0x0200, IntPtr.Zero, Pack(x, y));
        Thread.Sleep(30);
        PostMessage(window, right ? 0x0204u : 0x0201u, (IntPtr)(right ? 2 : 1), Pack(x, y));
        Thread.Sleep(40);
        PostMessage(window, right ? 0x0205u : 0x0202u, IntPtr.Zero, Pack(x, y));
    }
    public static long[] Wheel(IntPtr window, double seconds, double hz, int delta, bool ctrl) {
        int[] c = Client(window);
        int sx = c[0] + c[2] / 2, sy = c[1] + c[3] / 2;
        long step = (long)(freq / hz), next = Qpc(), begin = next; long total = (long)(seconds * hz), count = 0;
        for (long i = 0; i < total; i++) {
            int d = ((i / (long)(hz / 2)) % 2 == 0) ? delta : -delta;
            long w = ((long)(d & 0xffff) << 16) | (ctrl ? 8u : 0u);
            PostMessage(window, 0x020A, (IntPtr)w, Pack(sx, sy)); count++;
            next += step; WaitUntil(next);
        }
        return new[] { begin, Qpc(), count };
    }
}
'@
}
[CtkMotion]::Init()

function Save-Window([string]$Path, $Window) {
    $b = [CtkInput]::Bounds($Window)
    $bitmap = [System.Drawing.Bitmap]::new($b[2], $b[3])
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try { $graphics.CopyFromScreen($b[0], $b[1], 0, 0, $bitmap.Size); $bitmap.Save($Path) } finally { $graphics.Dispose(); $bitmap.Dispose() }
}

function Get-EdgeBlack($Window) {
    $c = [CtkMotion]::Client($Window)
    $result = [ordered]@{}
    foreach ($edge in 'right', 'bottom') {
        $black = 0; $total = 0
        $bitmap = [System.Drawing.Bitmap]::new(1, 1)
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            for ($i = 0; $i -lt 40; $i++) {
                $x = if ($edge -eq 'right') { $c[0] + $c[2] - 6 } else { $c[0] + [int]($c[2] * ($i + 0.5) / 40) }
                $y = if ($edge -eq 'right') { $c[1] + [int]($c[3] * ($i + 0.5) / 40) } else { $c[1] + $c[3] - 6 }
                $graphics.CopyFromScreen($x, $y, 0, 0, $bitmap.Size)
                $px = $bitmap.GetPixel(0, 0)
                $total++
                if ($px.R -lt 4 -and $px.G -lt 4 -and $px.B -lt 4) { $black++ }
            }
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
        $result[$edge] = "$black/$total"
    }
    $result
}

[IO.Directory]::CreateDirectory($Out) | Out-Null
$storage = Join-Path $Out 'storage'
[IO.Directory]::CreateDirectory($storage) | Out-Null
$env:CAPY_STORAGE_DIR = $storage
$env:CAPY_LATENCY_TRACE = '1'
$exeName = [IO.Path]::GetFileName($Executable)
$pmCsv = Join-Path $Out 'presentmon.csv'
$phases = [ordered]@{}
$mark = { param($name, $begin, $end, $count) $phases[$name] = [ordered]@{begin_qpc = $begin; end_qpc = $end; count = $count} }

$pm = Start-Process -FilePath $PresentMon -ArgumentList @('--process_name', $exeName, '--output_file', $pmCsv, '--qpc_time', '--no_console_stats', '--stop_existing_session', '--session_name', 'capy-bench-windows', '--terminate_on_proc_exit') -PassThru -WindowStyle Hidden
Start-Sleep -Seconds 3
$launchQpc = [CtkMotion]::Qpc()
$app = Start-Process -FilePath $Executable -WorkingDirectory $Out -PassThru -RedirectStandardError (Join-Path $Out 'app-stderr.txt') -RedirectStandardOutput (Join-Path $Out 'app-stdout.txt')
$null = $app.Handle
try {
    Wait-CtkUntil { $app.Refresh(); $app.HasExited -or [CtkInput]::MainWindow($app.Id) -ne [IntPtr]::Zero } 'No window.' 90
    if ($app.HasExited) { throw "The app exited with code $($app.ExitCode)." }
    $windowQpc = [CtkMotion]::Qpc()
    Wait-CtkUntil { @(Get-ChildItem -LiteralPath $storage -Recurse -File -Filter 'workspaces.sqlite3' -ErrorAction SilentlyContinue).Count } 'No workspace store.' 90
    Wait-CtkUntil { @(Get-ChildItem -LiteralPath $Out -File -Filter 'presentation-probe-*.json' -ErrorAction SilentlyContinue).Count } 'No first canvas frame.' 180
    Start-Sleep -Seconds 3
    $readyQpc = [CtkMotion]::Qpc()
    $phases['startup'] = [ordered]@{launch_qpc = $launchQpc; window_qpc = $windowQpc; ready_qpc = $readyQpc}
    $window = [CtkInput]::MainWindow($app.Id)
    Save-CtkScreen (Join-Path $Out 'launched.png')
    Start-Sleep -Seconds 2

    [CtkMotion]::Maximize($window)
    Focus-CtkWindow $app
    New-CtkDrawing $app
    Start-Sleep -Seconds 3
    Save-CtkScreen (Join-Path $Out 'maximized.png')
    $client = [CtkMotion]::Client($window)
    $screenBounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $phases['screen'] = "$($screenBounds.Width)x$($screenBounds.Height) client=$($client -join ',')"
    $phases['client'] = [ordered]@{x = $client[0]; y = $client[1]; width = $client[2]; height = $client[3]}

    $t = [CtkMotion]::Qpc(); Start-Sleep -Seconds 3; & $mark 'idle' $t ([CtkMotion]::Qpc()) 0

    for ($i = 1; $i -le $Strokes; $i++) {
        $r = [CtkMotion]::PenCircle($window, $StrokeSeconds, 125, 1.25, 0.22)
        & $mark "pen$i" $r[0] $r[1] $r[2]
        if ($i -eq 1) { Save-CtkScreen (Join-Path $Out 'pen1.png') }
        Start-Sleep -Milliseconds 1000
    }

    $pan = [CtkMotion]::Wheel($window, 5, 120, 60, $false)
    & $mark 'pan' $pan[0] $pan[1] $pan[2]
    Start-Sleep -Milliseconds 1000

    $hoverX = [int]($client[2] * 0.012 + 22); $y0 = [int]($client[3] * 0.18); $y1 = [int]($client[3] * 0.62)
    $hv = [CtkMotion]::MouseSweep($window, $hoverX, $y0, $hoverX, $y1, 4, 120)
    & $mark 'hover' $hv[0] $hv[1] $hv[2]
    Save-CtkScreen (Join-Path $Out 'hover.png')
    [CtkMotion]::MouseTo($window, [int]($client[2] / 2), [int]($client[3] / 2))
    Start-Sleep -Milliseconds 1000

    $menuLog = @()
    $file = Find-CtkNamed $app 'File'
    if (!$file) { throw 'No File menu button.' }
    $rect = $file.Current.BoundingRectangle
    $mx = [int]($rect.X + $rect.Width / 2 - $client[0]); $my = [int]($rect.Y + $rect.Height / 2 - $client[1])
    for ($i = 1; $i -le 6; $i++) {
        $t0 = [CtkMotion]::Qpc()
        [CtkMotion]::Click($window, $mx, $my, $false)
        Start-Sleep -Milliseconds 600
        $t1 = [CtkMotion]::Qpc()
        if ($i -eq 1) { Save-CtkScreen (Join-Path $Out 'menu.png') }
        $menuLog += [ordered]@{click_qpc = $t0; settled_qpc = $t1}
        [CtkMotion]::Key($window, 0x1B, 1)
        Start-Sleep -Milliseconds 700
    }
    $phases['menu'] = $menuLog

    $sizes = @(@(1280, 800), @(1600, 1000), @(1000, 700), @(1500, 900))
    [CtkMotion]::Restore($window)
    Start-Sleep -Milliseconds 800
    $resize = @()
    foreach ($s in $sizes) {
        $t0 = [CtkMotion]::Qpc()
        [CtkMotion]::Place($window, 60, 60, $s[0], $s[1])
        Start-Sleep -Milliseconds 900
        $edges = Get-EdgeBlack $window
        $resize += [ordered]@{size = "$($s[0])x$($s[1])"; begin_qpc = $t0; client = ([CtkMotion]::Client($window) -join ','); right_black = $edges['right']; bottom_black = $edges['bottom']}
        Save-Window (Join-Path $Out ("resize-$($s[0])x$($s[1]).png")) $window
    }
    $phases['resize'] = $resize
    $phases['qpc_freq'] = [CtkMotion]::Freq()
    $phases['injection_failures'] = "$([CtkMotion]::Failures) first: $([CtkMotion]::FirstFailure)"
} finally {
    $phases | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $Out 'phases.json')
    $app.Refresh()
    if (!$app.HasExited) {
        [void][CtkInput]::Close([CtkInput]::MainWindow($app.Id))
        if (!$app.WaitForExit(30000)) { Stop-Process -Id $app.Id -Force; $app.WaitForExit() }
    }
    if (!$pm.HasExited) { [void]$pm.WaitForExit(15000); if (!$pm.HasExited) { Stop-Process -Id $pm.Id -Force } }
}
