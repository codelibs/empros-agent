# Clicks through the setup and the uninstaller as a user does, and takes screenshots into
# target\screenshots. Run like test.ps1, before it, on a machine without the program.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')

Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Collections -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class Win {
    delegate bool Proc(IntPtr window, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumWindows(Proc proc, IntPtr parameter);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Proc proc, IntPtr parameter);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr window, StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, StringBuilder l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, string l);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr window);
    [DllImport("user32.dll")] public static extern IntPtr GetParent(IntPtr window);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    public struct Rect { public int Left, Top, Right, Bottom; }

    // The visible top-level windows of a process.
    public static IntPtr[] Windows(int process) {
        var found = new List<IntPtr>();
        EnumWindows((window, p) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner == process && IsWindowVisible(window)) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    public static IntPtr[] Controls(IntPtr parent) {
        var found = new List<IntPtr>();
        EnumChildWindows(parent, (window, p) => {
            if (IsWindowVisible(window)) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    public static string Class(IntPtr window) {
        var text = new StringBuilder(256);
        GetClassName(window, text, text.Capacity);
        return text.ToString();
    }
    public static string Text(IntPtr window) {
        var text = new StringBuilder(2048);
        SendMessage(window, 0x000D /* WM_GETTEXT */, (IntPtr)text.Capacity, text);
        return text.ToString();
    }
}
'@

$setup = (Get-Item target\dist\*-setup.exe).FullName
$data = "$env:ProgramData\empros-agent"
$program = "$env:ProgramFiles\empros-agent"
$share = Join-Path $env:RUNNER_TEMP "Alice's 共有 folder"
New-Item -ItemType Directory -Force $share, target\screenshots | Out-Null

function Assert($condition, [string]$message) {
    if (-not $condition) { throw $message }
}
function Wait-For([string]$what, [scriptblock]$probe) {
    foreach ($try in 1..600) {
        $found = & $probe
        if ($found) { return $found }
        Start-Sleep -Milliseconds 200
    }
    foreach ($window in [Win]::Windows($script:process.Id)) {
        Shot $window "timeout-$window"
        Write-Host "open: $([Win]::Text($window)): $([Win]::Controls($window) | ForEach-Object { [Win]::Text($_) })"
    }
    throw "timed out waiting for $what"
}
function Shot([IntPtr]$window, [string]$name) {
    $rect = New-Object Win+Rect
    [void][Win]::GetWindowRect($window, [ref]$rect)
    $bitmap = [System.Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $dc = $graphics.GetHdc()
    [void][Win]::PrintWindow($window, $dc, 2)
    $graphics.ReleaseHdc($dc)
    $graphics.Dispose()
    $bitmap.Save((Join-Path $PWD "target\screenshots\$name.png"))
    $bitmap.Dispose()
}
# Starts a program and returns its window.
function Open-Window([string]$path, [string[]]$arguments = @()) {
    $options = @{ FilePath = $path; PassThru = $true }
    if ($arguments) { $options.ArgumentList = $arguments }
    $script:process = Start-Process @options
    $null = $script:process.Handle   # or the exit code cannot be read later
    Wait-For "the window of $path" { [Win]::Windows($script:process.Id) | Select-Object -First 1 }
}
function Controls([IntPtr]$window, [string]$class) {
    [Win]::Controls($window) | Where-Object { [Win]::Class($_) -eq $class }
}
# The buttons of the wizard: 1 is Next, Install or Close, 2 is Cancel.
function Button([IntPtr]$window, [int]$id) {
    Controls $window 'Button' | Where-Object { [Win]::GetDlgCtrlID($_) -eq $id }
}
function Click([IntPtr]$button) {
    $id = [IntPtr][Win]::GetDlgCtrlID($button)
    [void][Win]::PostMessage([Win]::GetParent($button), 0x111, $id, $button)   # WM_COMMAND
}
function Close-When-Done([IntPtr]$window, [string]$name) {
    $close = Wait-For 'the Close button' {
        $other = [Win]::Windows($process.Id) | Where-Object { $_ -ne $window }
        if ($other) { throw "unexpected dialog: $([Win]::Controls(@($other)[0]) | ForEach-Object { [Win]::Text($_) })" }
        Button $window 1 | Where-Object { [Win]::Text($_) -match 'Close' -and [Win]::IsWindowEnabled($_) }
    }
    Shot $window $name
    Click $close
    Assert ($process.WaitForExit(60000)) 'the window did not close'
    Assert ($process.ExitCode -eq 0) "exit code $($process.ExitCode)"
}

# Cancel leaves nothing behind.
$window = Open-Window $setup
$cancel = Wait-For 'the Cancel button' { Button $window 2 }
Click $cancel
Assert ($process.WaitForExit(60000)) 'Cancel did not end the setup'
Assert (-not (Test-Path $program)) 'a cancelled setup installed something'
Assert (-not (Test-Path $data)) 'a cancelled setup left the data folder'

# The first page asks for the folder.
$window = Open-Window $setup
$field = Wait-For 'the folder field' { Controls $window 'Edit' }
Shot $window '1-folder'

# "Browse..." opens a folder dialog; closing it changes nothing.
[void][Win]::SendMessage($field, 0x000C, [IntPtr]::Zero, 'C:\Windows')   # WM_SETTEXT
Click (Controls $window 'Button' | Where-Object { [Win]::Text($_) -eq 'Browse...' })
$dialog = Wait-For 'the folder dialog' { [Win]::Windows($process.Id) | Where-Object { $_ -ne $window } }
Shot @($dialog)[0] '2-browse'
[void][Win]::PostMessage(@($dialog)[0], 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)   # WM_CLOSE
Wait-For 'the folder dialog to close' { @([Win]::Windows($process.Id)).Count -eq 1 } | Out-Null
Assert ([Win]::Text($field) -eq 'C:\Windows') "the field changed to $([Win]::Text($field))"

# Something that is not a folder is refused, and the page stays.
[void][Win]::SendMessage($field, 0x000C, [IntPtr]::Zero, 'relative')
Click (Button $window 1)
$message = Wait-For 'the refusal' { [Win]::Windows($process.Id) | Where-Object { $_ -ne $window } }
$message = @($message)[0]
Shot $message '3-refused'
$said = (Controls $message 'Static' | ForEach-Object { [Win]::Text($_) }) -join ' '
Assert ($said -match 'Not a folder') "the message was: $said"
Click @(Controls $message 'Button')[0]
Wait-For 'the message to close' { @([Win]::Windows($process.Id)).Count -eq 1 } | Out-Null
Assert (-not (Test-Path $program)) 'installed although the folder was refused'

# A real folder installs and starts the service.
[void][Win]::SendMessage($field, 0x000C, [IntPtr]::Zero, $share)
Assert ([Win]::Text($field) -eq $share) "the field holds $([Win]::Text($field))"
Shot $window '4-entered'
Click (Button $window 1)
Close-When-Done $window '5-installed'
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service is not running'
$config = Get-Content -Raw -Encoding utf8 "$data\agent.toml"
Assert ($config.Contains("path = '''$share'''")) "the folder is not in the configuration: $config"

# Run again, it upgrades without asking and keeps the configuration.
$window = Open-Window $setup
Close-When-Done $window '6-upgraded'
Assert ((Get-Service empros-agent).Status -eq 'Running') 'the service is not running after the upgrade'
Assert ((Get-Content -Raw -Encoding utf8 "$data\agent.toml") -eq $config) 'the upgrade changed the configuration'

# The uninstaller asks first. _?= keeps it in this process.
$window = Open-Window "$program\uninstall.exe" "_?=$program"
$uninstall = Wait-For 'the Uninstall button' { Button $window 1 }
Shot $window '7-uninstall'
Click $uninstall
Close-When-Done $window '8-uninstalled'
Assert (-not (Get-Service empros-agent -ErrorAction SilentlyContinue)) 'the service is still registered'
Assert (-not (Test-Path "$program\empros-agent.exe")) 'the program is still there'

# Run in place, the uninstaller cannot remove itself, and Windows may hold it a moment longer.
foreach ($try in 1..30) {
    Remove-Item -Recurse -Force $program -ErrorAction SilentlyContinue
    if (-not (Test-Path $program)) { break }
    Start-Sleep 1
}
Assert (-not (Test-Path $program)) "cannot remove $program"
Remove-Item -Recurse -Force $data
