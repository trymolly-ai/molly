# Checks Molly's Windows installer the way a person gets it: installs, opens the app, loads a page in
# its browser, installs over a running copy as an update does, then uninstalls. It uses this Windows
# account's own Molly folder and settings, so it stops on a computer that already has Molly.
#
# usage: pwsh scripts/verify-windows.ps1 <Molly-<ver>-windows-x64-setup.exe> [-Shots <folder>]
param([Parameter(Mandatory)][string]$Setup, [string]$Shots)
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path $Setup).Path
if ((Split-Path -Leaf $Setup) -notmatch '^Molly-(\d+\.\d+\.\d+)-windows-x64-setup\.exe$') { throw 'give the setup.exe from package-windows.sh' }
$version = $Matches[1]
$app = Join-Path $env:LOCALAPPDATA 'Programs\Molly'
$exe = Join-Path $app 'molly.exe'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Molly.lnk'
$apps = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.chloevpin.molly'
if (Test-Path $app) { throw "Molly is already installed in $app. Run this on a computer without it." }

$script:failures = 0
function Check([string]$what, [bool]$ok, [string]$why = '') {
  if ($ok) { Write-Host "  ok    $what" } else { Write-Host "  FAIL  $what $why"; $script:failures++ }
}
function Run([string]$program, [string[]]$arguments, [int]$seconds) {
  $p = Start-Process $program -ArgumentList $arguments -PassThru
  $null = $p.Handle # Without it, ExitCode stays empty.
  if (-not $p.WaitForExit($seconds * 1000)) { $p.Kill($true); return 'timeout' }
  return $p.ExitCode
}
# Molly and its browser, wherever they run from in the app's folder.
function Running { @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($app, 'OrdinalIgnoreCase') }) }
function Wait-Until([int]$seconds, [scriptblock]$done) {
  $end = (Get-Date).AddSeconds($seconds)
  while (-not (& $done)) { if ((Get-Date) -gt $end) { return $false }; Start-Sleep -Milliseconds 250 }
  return $true
}
function Window { Running | Where-Object { $_.ProcessName -eq 'molly' -and $_.MainWindowHandle -ne 0 } | Select-Object -First 1 }
function Shoot([string]$name) {
  if (-not $Shots) { return }
  New-Item -ItemType Directory -Force $Shots | Out-Null
  Add-Type -AssemblyName System.Drawing, System.Windows.Forms
  $b = [Windows.Forms.SystemInformation]::VirtualScreen
  $picture = [Drawing.Bitmap]::new($b.Width, $b.Height)
  $g = [Drawing.Graphics]::FromImage($picture)
  try { $g.CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size); $picture.Save((Join-Path (Resolve-Path $Shots) "$name.png")) }
  catch { Write-Host "  (no picture of ${name}: $_)" }
  finally { $g.Dispose(); $picture.Dispose() }
}

Write-Host "==> Installing Molly $version"
$code = Run $Setup @('/S') 180
Check "the installer finishes (exit $code)" ($code -eq 0)
Check 'the app is installed' (Test-Path $exe)
Check 'the Start menu has Molly' (Test-Path $menu)
Check 'Settings > Apps lists this version' ((Get-ItemProperty $apps -ErrorAction SilentlyContinue).DisplayVersion -eq $version)
Check 'molly.exe says its version' ((Get-Item $exe).VersionInfo.ProductVersion -eq $version)
$notices = Get-Content -Raw (Join-Path $app 'THIRD-PARTY-NOTICES.txt')
foreach ($needle in 'GNU GENERAL PUBLIC LICENSE', 'LICENSE-opencode-rune', 'Inter-LICENSE.txt', 'GeistMono-LICENSE.txt') {
  Check "the notices have $needle" ($notices.Contains($needle))
}

Write-Host '==> Opening it'
Start-Process $menu
Check 'its window opened' (Wait-Until 45 { Window })
Start-Sleep 5
Shoot 'molly'
$w = Window
Check 'it is still running' ($null -ne $w)
if ($w) {
  $null = $w.CloseMainWindow()
  Check 'it quits when its window closes' (Wait-Until 20 { -not (Running) })
}

Write-Host '==> Loading a page in its browser'
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$serve = Start-ThreadJob {
  $listener = $using:listener
  $body = '<title>Molly offline browser smoke</title><p>Local page</p>'
  $answer = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Type: text/html`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n$body")
  while ($true) {
    $client = $listener.AcceptTcpClient()
    try { $s = $client.GetStream(); $null = $s.Read([byte[]]::new(8192), 0, 8192); $s.Write($answer, 0, $answer.Length) } catch {} finally { $client.Close() }
  }
}
$log = New-TemporaryFile; $errors = New-TemporaryFile
$env:RUNE_DIRS_ROOT = Join-Path ([IO.Path]::GetTempPath()) "molly-browser-$PID"
$p = Start-Process $exe -ArgumentList '--verify-bundled-browser', $port -PassThru -RedirectStandardOutput $log -RedirectStandardError $errors
$null = $p.Handle
if (-not $p.WaitForExit(120000)) { $p.Kill($true) }
Remove-Item Env:RUNE_DIRS_ROOT
Check 'the page loaded' ((Get-Content -Raw $log) -match 'bundled browser loaded the offline smoke page') "(exit $($p.ExitCode)): $(Get-Content -Raw $errors)"
Check 'nothing it started is left running' (Wait-Until 10 { -not (Running) })
$listener.Stop(); Stop-Job $serve

Write-Host '==> Updating a running copy'
Start-Process $exe
Check 'Molly opened' (Wait-Until 45 { Window })
$code = Run $Setup @('/S') 180
Check "an install leaves a running Molly alone (exit $code)" ($code -eq 2 -and (Window) -and (Test-Path $exe))
$old = Window
$update = Start-Process $Setup -ArgumentList '/S', '/UPDATE' -PassThru
$null = $update.Handle
Start-Sleep 3
$null = $old.CloseMainWindow()
Check 'the update waits for Molly to quit, then finishes' ($update.WaitForExit(180000) -and $update.ExitCode -eq 0)
Check 'the update opens Molly again' (Wait-Until 45 { $n = Window; $n -and $n.Id -ne $old.Id })
Shoot 'molly-after-update'
$w = Window
if ($w) { $null = $w.CloseMainWindow() }
$null = Wait-Until 20 { -not (Running) }

Write-Host '==> Uninstalling'
$null = Run (Join-Path $app 'uninstall.exe') @('/S') 60
Check 'the app is gone' (Wait-Until 30 { -not (Test-Path $app) })
Check 'the Start menu and Settings > Apps no longer have it' (Wait-Until 10 { -not (Test-Path $menu) -and -not (Test-Path $apps) })

if ($script:failures) { Write-Host "==> $script:failures checks failed"; exit 1 }
Write-Host '==> Every check passed'
