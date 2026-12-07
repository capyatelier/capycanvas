param([Parameter(Mandatory)][string]$Executable,[switch]$WithoutGpu)
$ErrorActionPreference='Stop'
. (Join-Path $PSScriptRoot 'PortablePackage.ps1')
. (Join-Path $PSScriptRoot '../../../tools/windows-vm/fixtures/CtkFixture.ps1')
$Executable=(Resolve-Path -LiteralPath $Executable).Path
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$run=Join-Path $repo ('artifacts/windows/launch-review/'+[Guid]::NewGuid().ToString('N'))
$storage=Join-Path $run 'storage'
[IO.Directory]::CreateDirectory($storage)|Out-Null
function Get-GpuNotice {
    $catalog=[IO.File]::ReadAllText((Join-Path $repo 'assets/locales/en/common.ftl'))
    $name=[regex]::Match($catalog,'(?m)^common-app-name = (.+)$').Groups[1].Value
    $notice=[regex]::Match($catalog,'(?m)^common-gpu-unsupported = (.+)$').Groups[1].Value
    if(!$name -or !$notice){throw 'The shared GPU notice is missing from the English catalog.'}
    $notice.Replace('{ common-app-name }',$name)
}
$review=$null
try{
    Enter-CapyEnvironment
    $env:CAPY_STORAGE_DIR=$storage
    $review=Start-Process -FilePath $Executable -WorkingDirectory $run -PassThru
    $null=$review.Handle
    if($WithoutGpu){
        $notice=Get-GpuNotice
        Wait-CtkUntil {$review.Refresh();$review.HasExited -or $null -ne (Find-CtkDialog $review)} 'The app did not show its GPU notice.' 60
        if($review.HasExited){throw "The app exited without its GPU notice, with code $($review.ExitCode)."}
        $dialog=Find-CtkDialog $review
        $text=@($dialog.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Text))|ForEach-Object {$_.Current.Name}) -join "`n"
        if(!$text.StartsWith($notice)){throw "The GPU notice differs from the shared catalog: $text"}
        Save-CtkScreen (Join-Path $run 'gpu-notice.png')
        $button=$dialog.FindFirst([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button))
        $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        if(!$review.WaitForExit(15000)){throw 'The app did not exit after its GPU notice.'}
        if($review.ExitCode -ne 3){throw "The app closed its GPU notice with exit code $($review.ExitCode)."}
        $result=[ordered]@{executable=$Executable;notice=$text;exit_code=$review.ExitCode;scope='Launch without a hardware GPU: the app loads its resources and shows the shared GPU notice. ctk-smoke covers painting on a hardware GPU.'}
    }else{
        Wait-CtkReady $review $storage 'app'
        Close-CtkReview $review
        $result=[ordered]@{executable=$Executable;exit_code=$review.ExitCode;scope='Launch, open the workspace store, present the canvas and close.'}
    }
    $result|ConvertTo-Json|Tee-Object -FilePath (Join-Path $run 'result.json')
}finally{
    if($review -and !$review.HasExited){Stop-Process -Id $review.Id -Force;$review.WaitForExit()}
    Exit-CapyEnvironment
}
