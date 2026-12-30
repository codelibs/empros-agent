# Installs, upgrades and removes the setup of target\dist. Run with PowerShell 7 as an
# administrator on a disposable machine (a CI runner).
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')

$setup = (Get-ChildItem target\dist\*-setup.exe).FullName
$data = "$env:ProgramData\empros-agent"
$program = "$env:ProgramFiles\empros-agent"
# A space, an apostrophe and non-ASCII characters have to reach the configuration intact.
$share = Join-Path $env:RUNNER_TEMP "Bob's 共有 folder"
New-Item -ItemType Directory -Force $share | Out-Null

function Assert($condition, [string]$message) {
    if (-not $condition) { throw $message }
}
function Setup([string[]]$arguments) {
    (Start-Process $setup -ArgumentList $arguments -PassThru -Wait).ExitCode
}
function Uninstall {
    # _?= makes the uninstaller run in place, so that -Wait waits for it. It goes last, unquoted.
    $manual = Test-Path "$program\agent.toml"
    Start-Process "$program\uninstall.exe" -ArgumentList '/S', "_?=$program" -Wait
    Assert ((Test-Path "$program\agent.toml") -eq $manual) 'the uninstaller removed a configuration it did not install'
    Assert (-not (Get-Service empros-agent -ErrorAction SilentlyContinue)) 'the service is still registered'
    $left = Get-ChildItem $program -Exclude uninstall.exe, agent.toml
    Assert (-not $left) "left behind: $left"
    Assert (Test-Path "$data\agent.toml") 'the configuration was removed'
    # Run in place, the uninstaller cannot remove itself, and Windows may hold it a moment longer.
    foreach ($try in 1..30) {
        Remove-Item -Recurse -Force $program -ErrorAction SilentlyContinue
        if (-not (Test-Path $program)) { break }
        Start-Sleep 1
    }
    Assert (-not (Test-Path $program)) "cannot remove $program"
}
$watch = "/WATCH=`"$share`""

# The program needs no Visual C++ redistributable.
Assert (-not (Select-String -Path "target\*\release\empros-agent.exe" -Pattern 'VCRUNTIME140' -Quiet)) 'the C runtime is linked dynamically'

# The notices of what is linked into the program come with both packages.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$entries = [System.IO.Compression.ZipFile]::OpenRead((Get-Item target\dist\*.zip).FullName).Entries.Name
Assert ($entries -contains 'THIRD-PARTY-LICENSES.txt') 'the zip has no third-party notices'
Assert ($entries -contains 'COPYRIGHT-rust-std.html') 'the zip has no notices of the standard library'

# A data folder that someone else may have made is not trusted.
New-Item -ItemType Directory $data | Out-Null
Assert ((Setup '/S', $watch) -ne 0) 'installed over a data folder of unknown origin'
Assert (-not (Test-Path $program)) 'something was installed'
Remove-Item $data

# A first unattended install needs a folder to watch.
Assert ((Setup '/S') -ne 0) 'installed without a folder to watch'
Assert ((Setup '/S', '/WATCH=relative') -ne 0) 'accepted a relative folder'
Assert (-not (Test-Path $data)) 'a refused setup left the data folder'

# A configuration beside the program, from a manual install of the zip, is left alone.
New-Item -ItemType Directory $program | Out-Null
Set-Content "$program\agent.toml" 'mine'

Assert ((Setup '/S', $watch) -eq 0) 'the install failed'
Assert ((Get-Content "$program\agent.toml") -eq 'mine') 'the setup replaced a configuration beside the program'
Assert (Select-String -Path "$program\THIRD-PARTY-LICENSES.txt" -SimpleMatch '  windows-service ' -Quiet) 'no third-party notices were installed'
# cargo-about makes up a text with this when it cannot read the license file of a crate.
Assert (-not (Select-String -Path "$program\THIRD-PARTY-LICENSES.txt" -SimpleMatch '<copyright holders>' -Quiet)) 'a notice has no copyright holder'
Assert (Select-String -Path "$program\THIRD-PARTY-LICENSES.txt" -SimpleMatch '1991-2018 Unicode' -Quiet) 'no notice for the tables inside regex-syntax'
Assert (Test-Path "$program\COPYRIGHT-rust-std.html") 'no notices of the standard library were installed'
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service is not running'
$command = (Get-CimInstance Win32_Service -Filter "Name='empros-agent'").PathName
Assert ($command.StartsWith("`"$program\empros-agent.exe`"")) "the program path is not quoted: $command"
$who = (Get-Acl $data).Access.IdentityReference.Value | Sort-Object -Unique
Assert (($who -join ',') -eq 'BUILTIN\Administrators,NT AUTHORITY\SYSTEM') "the data folder is open to $who"
Assert ((Get-Acl $data).Owner -eq 'BUILTIN\Administrators') 'the data folder is not owned by the administrators'

New-Item -ItemType File (Join-Path $share 'first.txt') | Out-Null
Start-Sleep 2
# A stop writes what is pending.
Stop-Service empros-agent
$row = "create,$($share.Replace('\', '/'))/first.txt,"
Assert (Select-String -Path "$data\output\*.csv" -SimpleMatch $row -Quiet) "no row: $row"

# An upgrade keeps the configuration and starts the service again.
Add-Content "$data\agent.toml" '# changed'
Start-Service empros-agent
Assert ((Setup '/S') -eq 0) 'the upgrade failed'
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service is not running after the upgrade'
Assert (Select-String -Path "$data\agent.toml" -SimpleMatch '# changed' -Quiet) 'the configuration was replaced'

# A program that cannot be replaced: the upgrade fails, and the old service runs on.
$hold = [System.IO.File]::Open("$program\empros-agent.exe", 'Open', 'Read', 'Read')
try {
    Assert ((Setup '/S') -ne 0) 'an upgrade that could not replace the program succeeded'
} finally {
    $hold.Close()
}
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service was left stopped'

Uninstall

# A new install after that trusts the data folder that is left.
Assert ((Setup '/S') -eq 0) 'the reinstall failed'
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service is not running after the reinstall'
Uninstall

# A folder that took the place of ours is not trusted, even after an install here.
$onlyAdmins = '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F'
function Refused([string]$why) {
    Assert ((Setup '/S', $watch) -ne 0) "installed over $why"
    Assert (-not (Test-Path $program)) "something was installed over $why"
}

Remove-Item -Recurse -Force $data
New-Item -ItemType Directory $data | Out-Null
icacls $data /inheritance:r /grant:r $onlyAdmins | Out-Null
icacls $data /setowner '*S-1-5-32-545' | Out-Null   # as if an ordinary user had made it
Refused 'a folder that no administrator owns'
Remove-Item $data

$elsewhere = Join-Path $env:RUNNER_TEMP 'elsewhere'
New-Item -ItemType Directory $elsewhere | Out-Null
icacls $elsewhere /inheritance:r /grant:r $onlyAdmins | Out-Null
icacls $elsewhere /setowner '*S-1-5-32-544' | Out-Null
New-Item -ItemType Junction -Path $data -Target $elsewhere | Out-Null
Refused 'a link to another folder'
