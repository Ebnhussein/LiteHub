# Signs a release so installed copies accept it as an update.
#   powershell -ExecutionPolicy Bypass -File sign.ps1 -Version 2.2.0
# Then add the .sig file it writes to that release on GitHub.
# The private key stays on this PC (keep a copy on a USB stick): never commit or send it.
param(
    [string]$Version,
    [string]$File,                 # sign this file instead of downloading the release's setup
    [switch]$NewKey                # create the key once; prints the public key for src/update.rs
)
$ErrorActionPreference = 'Stop'
$keyFile = $env:LITEHUB_SIGNING_KEY
if (-not $keyFile) { $keyFile = 'D:\Claude\data\litehub-signing\private.key' }

if ($NewKey) {
    if (Test-Path $keyFile) { throw "a key already exists: $keyFile" }
    $p = New-Object System.Security.Cryptography.CngKeyCreationParameters
    $p.ExportPolicy = [System.Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
    $key = [System.Security.Cryptography.CngKey]::Create([System.Security.Cryptography.CngAlgorithm]::ECDsaP256, $null, $p)
    New-Item -ItemType Directory -Force (Split-Path $keyFile) | Out-Null
    [IO.File]::WriteAllText($keyFile, [Convert]::ToBase64String($key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)))
    "public key: " + [Convert]::ToBase64String($key.Export([System.Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob))
    return
}

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw 'give -Version like 2.2.0' }
$name = "LiteHub-$Version-Setup.exe"
if (-not $File) {
    # Sign only a release whose tag is the commit this PC pushed.
    $here = git -C $PSScriptRoot rev-parse "v$Version"
    $there = (git -C $PSScriptRoot ls-remote origin "refs/tags/v$Version") -split '\s' | Select-Object -First 1
    if ($here -ne $there) { throw "tag v$Version on GitHub is not the one on this PC" }
    $File = Join-Path $env:TEMP $name
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Invoke-WebRequest "https://github.com/Ebnhussein/LiteHub/releases/download/v$Version/$name" -OutFile $File -UseBasicParsing
}
$sha = (Get-FileHash $File -Algorithm SHA256).Hash.ToLower()
$key = [System.Security.Cryptography.CngKey]::Import([Convert]::FromBase64String([IO.File]::ReadAllText($keyFile)), [System.Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
$ec = New-Object System.Security.Cryptography.ECDsaCng($key)
$ec.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
# The version is signed too, so an old setup cannot be passed off as a newer one.
$signature = $ec.SignData([Text.Encoding]::UTF8.GetBytes("LiteHub $Version`n$sha"))
$out = Join-Path $PSScriptRoot "dist\$name.sig"
New-Item -ItemType Directory -Force (Split-Path $out) | Out-Null
[IO.File]::WriteAllText($out, [Convert]::ToBase64String($signature))
"signed: $out"
