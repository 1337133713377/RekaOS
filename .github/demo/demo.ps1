# Uses Reka with real applications on a real desktop, and takes pictures along the way:
#   demo.ps1 <directory of the programs> <output directory>
param([string]$Programs, [string]$Output)

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace Demo -Name Native -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindowW(string c, string title);
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
[DllImport("user32.dll")]
public static extern bool SetCursorPos(int x, int y);
[DllImport("user32.dll")]
public static extern void mouse_event(uint flags, int x, int y, uint data, IntPtr extra);
[DllImport("user32.dll")]
public static extern void keybd_event(byte key, byte scan, uint flags, IntPtr extra);
'@
$Programs = (Resolve-Path $Programs).Path
$Output = (New-Item -ItemType Directory -Force $Output).FullName
$work = (New-Item -ItemType Directory -Force "$env:TEMP\reka-demo").FullName
$env:REKA_CONFIG = "$work\config.toml"
$env:LOCALAPPDATA_SAVED = $env:LOCALAPPDATA
$env:REKA_LOG = 'debug'

try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { Write-Host "resolution: $_" }
Start-Sleep 2

function Shot([string]$name, [double]$wait = 1.2) {
    Start-Sleep $wait
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save("$Output\$name.png")
    $graphics.Dispose(); $image.Dispose()
    Write-Host "picture: $name $($area.Width)x$($area.Height)"
}

function Ctl { & "$Programs\rekactl.exe" @args }

function Open([string]$program, [string[]]$arguments, [double]$wait = 2) {
    try {
        if ($arguments) { Start-Process $program -ArgumentList $arguments } else { Start-Process $program }
    } catch { Write-Host "${program}: $_" }
    Start-Sleep $wait
}

function Keys([string]$keys) { [System.Windows.Forms.SendKeys]::SendWait($keys) }

# In several steps, like a hand.
function Move-Mouse([int]$x, [int]$y) {
    $from = [System.Windows.Forms.Cursor]::Position
    foreach ($step in 1..12) {
        $along = { param($a, $b) [int]($a + ($b - $a) * $step / 12) }
        [void][Demo.Native]::SetCursorPos((& $along $from.X $x), (& $along $from.Y $y))
        Start-Sleep -Milliseconds 16
    }
}

function Click([int]$x, [int]$y, [switch]$Right) {
    Move-Mouse $x $y
    $down, $up = if ($Right) { 0x8, 0x10 } else { 0x2, 0x4 }
    [Demo.Native]::mouse_event($down, 0, 0, 0, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 60
    [Demo.Native]::mouse_event($up, 0, 0, 0, [IntPtr]::Zero)
}

# The middle of a part of the interface, given by its place.
function Middle($rect) { ($rect.x + [int]($rect.w / 2)), ($rect.y + [int]($rect.h / 2)) }

function Cell([string]$module, [int]$index = 0) {
    $bar = (Ctl get bar | ConvertFrom-Json)[0]
    Middle (@($bar.cells | Where-Object { $_.module -eq $module })[$index]).rect
}

function Tile([string]$name) {
    $dock = Ctl get dock | ConvertFrom-Json
    Middle (@($dock.tiles | Where-Object { $_.name -like $name })[0]).rect
}

function Tray-Click {
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $at = ($area.Width - 180) -bor (($area.Height - 12) -shl 16)
    $window = [Demo.Native]::FindWindowW('RekaTray', 'Reka')
    [void][Demo.Native]::PostMessageW($window, 0x8002, [IntPtr]$at, [IntPtr]0x7B)
}

# ----- First launch, without a configuration -----
Ctl start
Shot 'first-launch' 2.5
Keys '{ESC}'

# What was already there goes away for the pictures.
foreach ($window in (Ctl get windows | ConvertFrom-Json)) {
    Ctl focus-window $window.id
    Ctl move-to-workspace-silent 9
}
Ctl focus-workspace 1

# ----- Everyday applications -----
$browser = @(
    "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
$page = 'file:///' + ("$PSScriptRoot\song.html" -replace '\\', '/')
$options = @("--app=$page", '--autoplay-policy=no-user-gesture-required', '--no-first-run',
    '--no-default-browser-check', "--user-data-dir=$work\browser")
Open $browser $options 6
Open 'explorer.exe' @("$env:SystemDrive\Windows") 3
Open 'notepad.exe' @("$env:REKA_CONFIG") 2
Shot 'tiles'
Ctl get bar | Out-File "$Output\bar.json"
Ctl get dock | Out-File "$Output\dock.json"
Ctl get windows | Out-File "$Output\windows.json"

# ----- The menus and the Dock, with the mouse -----
$x, $y = Cell 'menus' 1
Click $x $y
Shot 'menu-file' 0.8
$x, $y = Cell 'menus' 4
Move-Mouse $x $y
Shot 'menu-window' 0.8
$x, $y = Cell 'logo'
Move-Mouse $x $y
Shot 'menu-system' 0.8
Keys '{ESC}'
Start-Sleep 0.5
$x, $y = Tile 'Launchpad'
Move-Mouse $x $y
Shot 'dock' 0.8
$x, $y = Tile 'Finder'
Click $x $y -Right
Shot 'dock-menu' 0.8
Keys '{ESC}'
Move-Mouse 960 540
Start-Sleep 0.5
$x, $y = Cell 'controls'
Click $x $y
Shot 'controls' 1.5
Ctl get panel | Out-File "$Output\controls.json"
Keys '{ESC}'
Move-Mouse 960 540
Start-Sleep 0.5
Ctl volume-up
Shot 'volume' 0.4
# The switcher of applications, for as long as Alt is held.
[Demo.Native]::keybd_event(0x12, 0, 0, [IntPtr]::Zero)
Start-Sleep -Milliseconds 80
foreach ($flags in 0, 2) { [Demo.Native]::keybd_event(0x09, 0, $flags, [IntPtr]::Zero) }
Shot 'switcher' 0.8
Ctl get panel | Out-File "$Output\switcher.json"
foreach ($flags in 0, 2) { [Demo.Native]::keybd_event(0x1B, 0, $flags, [IntPtr]::Zero) }
[Demo.Native]::keybd_event(0x12, 0, 2, [IntPtr]::Zero)
Start-Sleep 0.5
Ctl show-launchpad
Shot 'launchpad' 5
Ctl get panel | Out-File "$Output\launchpad.json"
Keys '{PGDN}'
Shot 'launchpad-next' 1
Keys '{ESC}'
Start-Sleep 0.6

# ----- The whole screen, and what comes back at its edges -----
Ctl toggle-fullscreen
Shot 'whole' 1.2
Move-Mouse 960 0
Shot 'whole-top' 1
Move-Mouse 960 540
Start-Sleep 0.8
Ctl toggle-fullscreen
Start-Sleep 0.8

Ctl set-layout dwindle
Open 'powershell.exe' @('-NoLogo', '-NoExit', '-Command', "& '$Programs\rekactl.exe' actions") 4
Shot 'dwindle'
Tray-Click
Shot 'menu'
Keys '{ESC}'
Start-Sleep 0.5
Ctl show-player
Shot 'player'
Ctl get panel | Out-File "$Output\player.json"
Keys '{ESC}'
Start-Sleep 0.5
Ctl show-mixer
Shot 'mixer' 1.5
Ctl get panel | Out-File "$Output\mixer.json"
Ctl show-calendar
Shot 'calendar' 1
Ctl toggle-awake
Ctl show-power-menu
Shot 'power' 1
Ctl show-power-menu
Ctl toggle-awake
Start-Sleep 0.5

Ctl show-launcher
Shot 'launcher' 1
Ctl get panel | Out-File "$Output\launcher.json"
Keys 'pa'
Shot 'launcher-text' 3
Keys '{ESC}'
Start-Sleep 0.5

# ----- Several workspaces, seen from further away -----
Ctl move-to-workspace-silent 2
Ctl focus-workspace 2
Open 'explorer.exe' @("$env:SystemDrive\Users") 3
Open 'charmap.exe' @() 2
Ctl focus-workspace 1
Ctl show-overview
Shot 'overview' 2
Ctl get panel | Out-File "$Output\overview.json"
Keys '{DOWN}'
Shot 'overview-down' 1
Keys '{ENTER}'
Shot 'overview-done' 1
Ctl focus-workspace 1
Start-Sleep 0.5

# ----- The scratchpad, over the rest -----
Ctl move-to-scratchpad
Ctl toggle-scratchpad
Shot 'scratchpad' 1.5
Ctl toggle-scratchpad
Start-Sleep 0.5
Ctl toggle-scratchpad
Ctl move-to-scratchpad
Start-Sleep 0.5

# ----- Another theme, from the wallpaper -----
Ctl show-themes
Start-Sleep 0.5
Keys '{END}{LEFT}'
Shot 'themes' 1.5
Keys '{ENTER}'
Shot 'theme-wallpaper' 1.2
Ctl get theme | Out-File "$Output\theme.json"
Ctl set-theme macos-dark
Shot 'dark' 1.2
Ctl set-theme macos-light
Shot 'light' 1.2
Start-Sleep 0.5

if (Test-Path "$PSScriptRoot\scenes.ps1") { . "$PSScriptRoot\scenes.ps1" }

Ctl quit
Start-Sleep 1
Shot 'after'
Copy-Item "$env:LOCALAPPDATA\reka\reka.log" "$Output\reka.log" -ErrorAction SilentlyContinue
