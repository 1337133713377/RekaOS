# Uses Reka with real applications on a real desktop, and takes pictures along the way:
#   demo.ps1 <directory of the programs> <output directory>
param([string]$Programs, [string]$Output)

Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -Namespace Demo -Name Native -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindowW(string c, string title);
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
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
Shot 'launcher' 4
Ctl get panel | Out-File "$Output\launcher.json"
Keys 'pa'
Shot 'launcher-text' 1.5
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
Ctl set-theme catppuccin-mocha
Start-Sleep 0.5

if (Test-Path "$PSScriptRoot\scenes.ps1") { . "$PSScriptRoot\scenes.ps1" }

Ctl quit
Start-Sleep 1
Shot 'after'
Copy-Item "$env:LOCALAPPDATA\reka\reka.log" "$Output\reka.log" -ErrorAction SilentlyContinue
