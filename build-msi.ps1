param([string]$Wix = 'wix')
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$buildId = (& git rev-parse --short=8 HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $buildId -notmatch '^[0-9a-fA-F]+$') { throw 'MSI build must be run from a Git checkout.' }
$version = (Select-String -LiteralPath 'Cargo.toml' -Pattern '^version = "([^"]+)"$' | Select-Object -First 1).Matches.Groups[1].Value
$bridgeFile = "transparentbar_bridge-$version-$buildId.dll"
if (-not (Test-Path -LiteralPath "dist\TransparentBar\$bridgeFile" -PathType Leaf)) {
    throw "Missing dist bridge DLL: $bridgeFile. Run .\build.ps1 first."
}
$sha = [Security.Cryptography.SHA256]::Create()
try { $hash = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($bridgeFile)) } finally { $sha.Dispose() }
$bytes = [byte[]]::new(16)
[Array]::Copy($hash, $bytes, 16)
$bytes[6] = ($bytes[6] -band 0x0F) -bor 0x40
$bytes[8] = ($bytes[8] -band 0x3F) -bor 0x80
$bridgeGuid = ([guid]::new($bytes)).ToString().ToUpperInvariant()
$msiOut = "dist\TransparentBar-setup-v$version.msi"
& $Wix build setup.wxs -arch x64 -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext -d "Version=$version" -d "BridgeGuid=$bridgeGuid" -d "BridgeFile=$bridgeFile" -out $msiOut
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Get-Item -LiteralPath $msiOut | Select-Object Name, Length
