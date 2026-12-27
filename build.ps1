# Release build: dist\LiteHub-<v>-portable.zip and dist\LiteHub-<v>-Setup.exe, each with a .sha256.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
if (Test-Path 'D:\Claude\data\cargo') { $env:RUSTUP_HOME = 'D:\Claude\data\rustup'; $env:CARGO_HOME = 'D:\Claude\data\cargo'; $env:PATH = "$env:CARGO_HOME\bin;$env:PATH" }
$ver = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$ErrorActionPreference = 'Continue'; cargo build --release 2>&1 | ForEach-Object { "$_" }; $code = $LASTEXITCODE; $ErrorActionPreference = 'Stop'
if ($code -ne 0) { throw 'cargo build failed' }
$stage = 'target\stage'
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$stage\assets", dist | Out-Null
Copy-Item target\release\litehub.exe "$stage\LiteHub.exe"
# GNU builds load WebView2Loader.dll; MSVC builds (CI) link it into the exe
$loader = Get-ChildItem target\release\build -Recurse -Filter WebView2Loader.dll | Where-Object FullName -like '*\x64\*' | Select-Object -First 1
$gnu = (rustc -vV | Out-String) -match 'host: .*-gnu'
if ($gnu) { Copy-Item $loader.FullName $stage }
& .\tools\icon.ps1 "$stage\LiteHub.exe"
Copy-Item assets\* "$stage\assets" -Recurse -Exclude logo.ico

Add-Type -AssemblyName System.IO.Compression.FileSystem
$payload = "$PWD\target\payload.zip"; $portable = "$PWD\dist\LiteHub-$ver-portable.zip"
Remove-Item $payload, $portable -ErrorAction SilentlyContinue
[IO.Compression.ZipFile]::CreateFromDirectory("$PWD\$stage", $payload)
Set-Content "$stage\portable.txt" 'Data is kept in the data folder beside LiteHub.exe.' -Encoding ascii
[IO.Compression.ZipFile]::CreateFromDirectory("$PWD\$stage", $portable)

Set-Content target\SetupInfo.cs "[assembly: System.Reflection.AssemblyVersion(""$ver.0"")][assembly: System.Reflection.AssemblyFileVersion(""$ver.0"")][assembly: System.Reflection.AssemblyTitle(""LiteHub Setup"")]" -Encoding ascii
$setup = "dist\LiteHub-$ver-Setup.exe"
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /win32icon:assets\logo.ico "/out:$setup" "/resource:$payload,payload.zip" /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:System.IO.Compression.dll installer\Setup.cs target\SetupInfo.cs
if ($LASTEXITCODE -ne 0) { throw 'csc failed' }
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /main:SetupTest /out:target\setup-test.exe /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:System.IO.Compression.dll installer\Setup.cs installer\SetupTest.cs
if ($LASTEXITCODE -ne 0) { throw 'csc failed (setup test)' }
& target\setup-test.exe
if ($LASTEXITCODE -ne 0) { throw 'setup test failed' }
Copy-Item $setup dist\LiteHub-Setup.exe -Force   # fixed name for releases/latest/download/LiteHub-Setup.exe
foreach ($f in $setup, "dist\LiteHub-$ver-portable.zip") {
    "$((Get-FileHash $f -Algorithm SHA256).Hash.ToLower())  $(Split-Path $f -Leaf)" | Set-Content "$f.sha256" -Encoding ascii
    "{0}  {1:N0} KB" -f $f, ((Get-Item $f).Length / 1KB)
}
