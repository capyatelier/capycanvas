param([ValidateSet('native','x64','arm64')][string]$Architecture='native',[string]$OutputRoot,[switch]$SkipRestore,[switch]$AllowDirty,[string[]]$SignArguments)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$repo=(Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
. (Join-Path $PSScriptRoot '../../../tools/windows-vm/WindowsArchitecture.ps1')
. (Join-Path $PSScriptRoot 'PortablePackage.ps1')
$buildArchitecture=Resolve-WindowsArchitecture $Architecture
$Architecture=$buildArchitecture.architecture
if(!$OutputRoot){$OutputRoot=Join-Path $repo 'artifacts/windows/distribution'}
$OutputRoot=[IO.Path]::GetFullPath($OutputRoot)
$artifactRoot=[IO.Path]::GetFullPath((Join-Path $repo 'artifacts/windows'))+[IO.Path]::DirectorySeparatorChar
if(!$OutputRoot.StartsWith($artifactRoot,[StringComparison]::OrdinalIgnoreCase)){throw 'Package output must stay under this checkout artifacts/windows directory.'}
Push-Location $repo
try {
    $commit=(& git rev-parse HEAD).Trim()
    if($LASTEXITCODE -ne 0){throw 'A Git checkout is required to identify the package source.'}
    $version=([regex]'(?m)^version = "(\d+\.\d+\.\d+)"').Match((Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw)).Groups[1].Value
    if(!$version){throw 'Cannot read the workspace version from Cargo.toml.'}
    function Source-IsDirty {
        & git diff --quiet HEAD --
        if($LASTEXITCODE -gt 1){throw 'Cannot inspect tracked package sources.'}
        $tracked=$LASTEXITCODE -eq 1
        $untracked=@(& git ls-files --others --exclude-standard)
        if($LASTEXITCODE -ne 0){throw 'Cannot inspect untracked package sources.'}
        return $tracked -or $untracked.Count -gt 0
    }
    $dirty=Source-IsDirty
    if($dirty -and !$AllowDirty){throw 'Commit or preserve source changes first. -AllowDirty creates an explicitly marked development package.'}
    $run=Join-Path $OutputRoot ([Guid]::NewGuid().ToString('N'))
    $payload=Join-Path $run 'CapyCanvas'
    [IO.Directory]::CreateDirectory($payload)|Out-Null
    $installation=Enter-WindowsDeveloperShell $buildArchitecture
    $packages=Join-Path $repo 'artifacts/windows/packages'
    if(!$SkipRestore){
        $nuget=Get-Command nuget -ErrorAction SilentlyContinue
        $nugetPath=if($nuget){$nuget.Source}else{Join-Path $env:USERPROFILE '.local/tools/nuget/nuget.exe'}
        if(!(Test-Path -LiteralPath $nugetPath)){throw 'nuget.exe is required; install the official CLI under ~/.local/tools/nuget or on PATH.'}
        & $nugetPath restore (Join-Path $PSScriptRoot 'packages.config') -PackagesDirectory $packages -NonInteractive *> (Join-Path $run 'restore.log')
        if($LASTEXITCODE -ne 0){throw "NuGet restore failed; inspect $run/restore.log"}
    }
    & cargo build --locked --release --target $buildArchitecture.target -p layer-windows-gpu -p layer-windows-common --bins --features layer-windows-gpu/release-identity *> (Join-Path $run 'build.log')
    if($LASTEXITCODE -ne 0){throw "Package build failed; inspect $run/build.log"}
    $metadata=& cargo metadata --locked --no-deps --format-version 1|ConvertFrom-Json
    $rust=Join-Path $metadata.target_directory "$($buildArchitecture.target)/release"
    Copy-Item -LiteralPath (Join-Path $rust 'layer-windows-gpu.exe') -Destination (Join-Path $payload 'CapyCanvas.exe')
    Copy-Item -LiteralPath (Join-Path $rust 'capy-photo-reader.exe') -Destination $payload
    [xml]$config=Get-Content (Join-Path $PSScriptRoot 'packages.config') -Raw
    $dxc=@($config.packages.package|Where-Object id -eq 'Microsoft.Direct3D.DXC')[0]
    Copy-Item -LiteralPath (Join-Path $packages "$($dxc.id).$($dxc.version)/build/native/bin/$Architecture/dxcompiler.dll") -Destination $payload
    $redistRoot=$env:VCToolsRedistDir
    if(!$redistRoot){throw 'The selected build toolchain did not identify its redistributable runtime.'}
    $crt=@(Get-ChildItem -LiteralPath (Join-Path $redistRoot $Architecture) -Directory|Where-Object Name -Match '^Microsoft\.VC\d+\.CRT$')
    if($crt.Count -ne 1){throw "Cannot identify one $Architecture Visual C++ CRT directory."}
    $crtFiles=@(Get-ChildItem -LiteralPath $crt[0].FullName -Filter '*.dll' -File | Where-Object { Test-WindowsBinaryArchitecture $_.FullName $Architecture })
    if(!($crtFiles.Name -contains 'vcruntime140.dll') -or !($crtFiles.Name -contains 'msvcp140.dll')){throw 'Required redistributable CRT binaries are missing.'}
    foreach($file in $crtFiles){
        if($file.Length -lt 1024){throw "Invalid redistributable binary: $($file.Name)"}
        Copy-Item -LiteralPath $file.FullName -Destination (Join-Path $payload $file.Name)
    }
    $signed=[bool]$SignArguments
    Assert-WindowsDistributionRuntime $payload $Architecture
    if($signed){
        & signtool sign @SignArguments (Join-Path $payload 'CapyCanvas.exe') (Join-Path $payload 'capy-photo-reader.exe')
        if($LASTEXITCODE -ne 0){throw 'Signing the application executables failed.'}
    }
    & (Join-Path $PSScriptRoot 'collect-package-notices.ps1') -Architecture $Architecture -Destination (Join-Path $payload 'Notices') -PackagesDirectory $packages -VisualStudio $installation.installationPath
    $utf8=[Text.UTF8Encoding]::new($false);$lf=[string][char]10
    $readme=@'
Capy Canvas for Windows

Extract the entire ZIP to a folder, then run CapyCanvas.exe.
Keep the files and subfolders together. Windows 11 ARCHITECTURE is required.
The Visual C++ runtime and shader compiler are included beside the app.
Preferences and app data are kept in AppData\Roaming\CapyAtelier\CapyCanvas
and AppData\Local\CapyAtelier\CapyCanvas; deleting the app folder keeps them.

Its manifest identifies the source commit, whether uncommitted development
changes were included and whether the executables are signed. See Notices for
project, branding, dependency and runtime terms. See package-manifest.json for
all file sizes and SHA-256 hashes.
'@
    [IO.File]::WriteAllText((Join-Path $payload 'README.txt'),$readme.Replace('ARCHITECTURE',$Architecture).Replace(([string][char]13+[char]10),$lf)+$lf,$utf8)
    [string[]]$paths=@(Get-ChildItem -LiteralPath $payload -File -Recurse|ForEach-Object {$_.FullName.Substring($payload.Length+1).Replace('\','/')})
    [Array]::Sort($paths,[StringComparer]::Ordinal)
    $files=@(foreach($path in $paths){
        $file=Get-Item -LiteralPath (Join-Path $payload $path)
        [ordered]@{path=$path;bytes=$file.Length;sha256=(Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()}
    })
        $nuget=@($config.packages.package|ForEach-Object {[ordered]@{name=$_.id;version=$_.version}})
    if((& git rev-parse HEAD).Trim() -ne $commit -or (!$dirty -and (Source-IsDirty))){throw 'Package sources changed during the build; retry from a stable checkout.'}
    $manifest=[ordered]@{
        schema=1;application='Capy Canvas';version=$version;source_commit=$commit;development=$dirty;signed=$signed;release_identity=$true;architecture=$Architecture;minimum_windows='11';
        rust=(& rustc --version).Trim();visual_cpp_tools=$env:VCToolsVersion;windows_sdk=$env:WindowsSDKVersion.TrimEnd('\');
        cargo_lock_sha256=(Get-FileHash -LiteralPath (Join-Path $repo 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant();
        nuget=$nuget;files=$files
    }
    [IO.File]::WriteAllText((Join-Path $payload 'package-manifest.json'),($manifest|ConvertTo-Json -Depth 8)+$lf,$utf8)
    # Reproducible archive assembly for identical payload bytes, independent of
    # directory enumeration order and source file modification timestamps.
    # This does not claim bit-identical rebuilds across toolchain installations.
    function Write-Archive([string]$Path) {
        $stream=[IO.File]::Open($Path,[IO.FileMode]::CreateNew)
        $zip=[IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Create,$false)
        try{
            [string[]]$entries=@(Get-ChildItem -LiteralPath $payload -File -Recurse|ForEach-Object {$_.FullName.Substring($payload.Length+1).Replace('\','/')})
            [Array]::Sort($entries,[StringComparer]::Ordinal)
            foreach($relative in $entries){
                $entry=$zip.CreateEntry('CapyCanvas/'+$relative,[IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime=[DateTimeOffset]::new(2000,1,1,0,0,0,[TimeSpan]::Zero)
                $entry.ExternalAttributes=0
                $source=[IO.File]::OpenRead((Join-Path $payload $relative));$target=$entry.Open()
                try{$source.CopyTo($target)}finally{$target.Dispose();$source.Dispose()}
            }
        }finally{$zip.Dispose();$stream.Dispose()}
    }
    $label='capycanvas-'+$version+'-windows-'+$Architecture+$(if($dirty){'-development'}else{''})
    $archive=Join-Path $run ($label+'.zip')
    Write-Archive $archive
    $repeat=Join-Path $run 'reproducibility-check.zip';Write-Archive $repeat
    $hash=(Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    if((Get-FileHash -LiteralPath $repeat -Algorithm SHA256).Hash.ToLowerInvariant() -ne $hash){throw 'Repeated archive assembly produced different bytes.'}
    [IO.File]::WriteAllText(($archive+'.sha256'),$hash+'  '+[IO.Path]::GetFileName($archive)+$lf,$utf8)
    $result=[ordered]@{archive=$archive;sha256=$hash;payload=$payload;architecture=$Architecture;development=$dirty;source_commit=$commit;file_count=$files.Count+1;repeat_archive='passed'}
    [IO.File]::WriteAllText((Join-Path $run 'result.json'),($result|ConvertTo-Json)+$lf,$utf8)
    $result|ConvertTo-Json
}finally{Pop-Location}
