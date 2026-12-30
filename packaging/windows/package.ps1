# Builds the zip and the setup program into target\dist.
# Usage: package.ps1 <rust target> <arch: x86_64|arm64>
# Needs NSIS, cargo-about, and the program built with:
# cargo build --release --target <rust target>
param(
    [Parameter(Mandatory)][string]$Target,
    [Parameter(Mandatory)][ValidateSet('x86_64', 'arm64')][string]$Arch
)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')

$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
$dist = Join-Path $PWD 'target\dist'
$name = "empros-agent-$version-windows-$Arch"
$stage = Join-Path $dist $name
Remove-Item -Recurse -Force $dist -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "target\$Target\release\empros-agent.exe", README.md, LICENSE, dist\agent-fess.toml -Destination $stage
# The notices of what is linked into the program.
cargo about generate --fail --locked -c packaging\about.toml --target $Target `
    -o "$stage\THIRD-PARTY-LICENSES.txt" packaging\licenses.hbs
if ($LASTEXITCODE -ne 0) { throw 'cargo about failed' }
Copy-Item (Join-Path (rustc --print sysroot) 'share\doc\rust\COPYRIGHT-library.html') `
    -Destination (Join-Path $stage 'COPYRIGHT-rust-std.html')
# Not "agent.toml": a newer zip or setup must not replace the configuration of a user.
Copy-Item dist\agent.toml -Destination (Join-Path $stage 'agent-sample.toml')
Compress-Archive -Path $stage -DestinationPath "$dist\$name.zip"

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) { $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe" }
$nsisArch = if ($Arch -eq 'arm64') { 'arm64' } else { 'x64' }
& $makensis /V2 /WX "/DVERSION=$version" "/DARCH=$nsisArch" "/DSTAGE=$stage" "/DOUTFILE=$dist\$name-setup.exe" packaging\windows\installer.nsi
if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }
Remove-Item -Recurse -Force $stage
