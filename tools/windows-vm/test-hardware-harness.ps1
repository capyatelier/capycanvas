$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'test-hardware-traces.ps1')
$directory = Join-Path ([IO.Path]::GetTempPath()) ('capy-hardware-harness-'+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory $directory | Out-Null
function Get-CimInstance { $script:adapters | ForEach-Object { [pscustomobject]@{Name=$_} } }
try {
    foreach ($set in @{names=@('NVIDIA RTX PRO 6000 Blackwell')}, @{names=@('Microsoft Basic Display Adapter', 'Intel(R) Graphics')}) {
        $script:adapters = $set.names
        Assert-HardwareTraces $directory (Join-Path $directory 'adapters.json')
    }
    foreach ($set in @{names=@('Microsoft Basic Render Driver')}, @{names=@('Microsoft Remote Display Adapter')}, @{names=@()}) {
        $script:adapters = $set.names
        $rejected = $false
        try { Assert-HardwareTraces $directory (Join-Path $directory 'adapters.json') } catch { $rejected = $true }
        if (!$rejected) { throw "Invalid adapter evidence accepted: $($script:adapters -join ', ')" }
    }
    'Hardware fixture evidence checks passed (2 accepted, 3 rejected).'
} finally {
    Remove-Item -LiteralPath $directory -Recurse -Force
}
