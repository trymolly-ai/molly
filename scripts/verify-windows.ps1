# Checks Molly's Windows installer the way a person gets it: installs, opens the app, loads a page in
# its browser, installs over a running copy as an update does, then uninstalls. Then it does that update
# from the published Molly, downloaded from its release, with a chat and a cookie that one saved. It uses
# this Windows account's own Molly folder and settings, so it stops on a computer that already has Molly.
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

# The published release people update from, and its file's digest on its download page.
$published = '0.2.2'
$publishedSha = 'f382dca6c73cc00b990b760ce9032db8658aa26b5ddb59048e6926b7933b5dce'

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

# Serves the page the browser check loads. The page gives a cookie to a browser without one, and $asked
# has the cookies each visit came with.
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$port = $listener.LocalEndpoint.Port
$asked = [Collections.Concurrent.ConcurrentQueue[string]]::new()
$serve = Start-ThreadJob {
  $listener = $using:listener
  $asked = $using:asked
  $ErrorActionPreference = 'Stop' # Ends this job once the listener stops.
  $body = '<title>Molly offline browser smoke</title><p>Local page</p>'
  while ($true) {
    $client = $listener.AcceptTcpClient()
    $client.ReceiveTimeout = 5000 # A browser can open a connection and ask nothing.
    try {
      $s = $client.GetStream()
      $bytes = [byte[]]::new(8192)
      $request = [Text.Encoding]::ASCII.GetString($bytes, 0, $s.Read($bytes, 0, $bytes.Length))
      $set = ''
      if ($request.StartsWith('GET / ')) {
        $cookie = if ($request -match '(?im)^Cookie: (.*)$') { $Matches[1].Trim() } else { '' }
        $asked.Enqueue($cookie)
        if (-not $cookie) { $set = "Set-Cookie: kiln=warm; Max-Age=86400`r`n" }
      }
      $answer = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 200 OK`r`nContent-Type: text/html`r`nContent-Length: $($body.Length)`r`n${set}Connection: close`r`n`r`n$body")
      $s.Write($answer, 0, $answer.Length)
    } catch {} finally { $client.Close() }
  }
}
# PowerShell only ends once that job has, and the job waits for the next visit until the listener stops.
function Stop-Serving { $listener.Stop(); Stop-Job $serve }
trap {
  if (-not $serve) { break } # Nothing was installed or started yet, and a Molly that's here isn't this check's.
  Write-Host "  FAIL  it stopped: $_"
  Write-Host $_.ScriptStackTrace
  Stop-Serving
  Shoot 'stopped'
  Running | Stop-Process -Force -ErrorAction SilentlyContinue
  exit 1
}
# Loads that page in the installed Molly's browser, which keeps its things in $root.
function Load-Page([string]$what, [string]$root) {
  $log = New-TemporaryFile; $errors = New-TemporaryFile
  $env:RUNE_DIRS_ROOT = $root
  $p = Start-Process $exe -ArgumentList '--verify-bundled-browser', $port -PassThru -RedirectStandardOutput $log -RedirectStandardError $errors
  $null = $p.Handle
  if (-not $p.WaitForExit(120000)) { $p.Kill($true) }
  Remove-Item Env:RUNE_DIRS_ROOT
  Check $what ((Get-Content -Raw $log) -match 'bundled browser loaded the offline smoke page') "(exit $($p.ExitCode)): $(Get-Content -Raw $errors)"
  Check 'nothing it started is left running' (Wait-Until 10 { -not (Running) })
}
# The last visit came with the page's cookie.
function Has-Cookie { $all = $asked.ToArray(); $all.Count -gt 0 -and $all[-1] -match 'kiln=warm' }
# A file can be gone for a moment while Molly writes it again, which .NET takes for an old one.
function Set-Old([string]$file) { [IO.File]::SetLastWriteTime($file, [datetime]::new(2000, 1, 1)) }
function Is-New([string]$file) { [IO.File]::GetLastWriteTime($file).Year -gt 2000 }
# Updates the open Molly as it does itself: starts the installer, then quits. Leaves the new one open.
# Dates $list back once the old one is gone, to see that the new one saves it.
function Update-Open([string]$picture, [string]$list) {
  $old = Window
  $update = Start-Process $Setup -ArgumentList '/S', '/UPDATE' -PassThru
  $null = $update.Handle
  Start-Sleep 3
  $null = $old.CloseMainWindow()
  if ($list -and $old.WaitForExit(20000)) { Set-Old $list }
  Check 'the update waits for Molly to quit, then finishes' ($update.WaitForExit(180000) -and $update.ExitCode -eq 0)
  Check 'the update opens Molly again' (Wait-Until 45 { $n = Window; $n -and $n.Id -ne $old.Id })
  Start-Sleep 3
  Shoot $picture
}
function Quit-Molly {
  $w = Window
  if ($w) { $null = $w.CloseMainWindow() }
  Wait-Until 20 { -not (Running) }
}
function Programs { (Get-FileHash $exe, (Join-Path $app 'Molly Browser Engine\molly-browser-engine.exe')).Hash -join ' ' }

Write-Host "==> Installing Molly $version"
$code = Run $Setup @('/S') 180
Check "the installer finishes (exit $code)" ($code -eq 0)
Check 'the app is installed' (Test-Path $exe)
Check 'the Start menu has Molly' (Test-Path $menu)
Check 'Settings > Apps lists this version' ((Get-ItemProperty $apps -ErrorAction SilentlyContinue).DisplayVersion -eq $version)
Check 'molly.exe says its version' ((Get-Item $exe).VersionInfo.ProductVersion -eq $version)
$notices = Get-Content -Raw (Join-Path $app 'THIRD-PARTY-NOTICES.txt')
foreach ($needle in 'GNU GENERAL PUBLIC LICENSE', 'Inter-LICENSE.txt', 'GeistMono-LICENSE.txt') {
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
Load-Page 'the page loaded' (Join-Path ([IO.Path]::GetTempPath()) "molly-browser-$PID")

Write-Host '==> Updating a running copy'
Start-Process $exe
Check 'Molly opened' (Wait-Until 45 { Window })
$code = Run $Setup @('/S') 180
Check "an install leaves a running Molly alone (exit $code)" ($code -eq 2 -and (Window) -and (Test-Path $exe))
Update-Open 'molly-after-update'
$null = Quit-Molly
$built = Programs

Write-Host '==> Uninstalling'
$null = Run (Join-Path $app 'uninstall.exe') @('/S') 60
Check 'the app is gone' (Wait-Until 30 { -not (Test-Path $app) })
Check 'the Start menu and Settings > Apps no longer have it' (Wait-Until 10 { -not (Test-Path $menu) -and -not (Test-Path $apps) })

Write-Host "==> Updating the published Molly $published"
$name = "Molly-$published-windows-x64-setup.exe"
$first = Join-Path ([IO.Path]::GetTempPath()) $name
$ProgressPreference = 'SilentlyContinue' # Its progress bar makes a download many times slower.
try { Invoke-WebRequest "https://github.com/trymolly-ai/molly/releases/download/v$published/$name" -OutFile $first -MaximumRetryCount 3 -RetryIntervalSec 5 -TimeoutSec 400 }
catch { Write-Host "  $_" }
$itself = (Test-Path $first) -and (Get-FileHash $first).Hash -eq $publishedSha
Check 'the published installer is the one that was released' $itself
if ($itself) {
  $code = Run $first @('/S') 180
  Check "it installs (exit $code)" ($code -eq 0)
  $root = Join-Path ([IO.Path]::GetTempPath()) "molly-update-$PID"
  $data = Join-Path $root 'data\com.chloevpin.molly'
  $chat = '[{"kind":"user","text":"Rename the helper that heats the kiln."},{"kind":"assistant","text":"It is called warm_kiln now."}]'
  $talk = Join-Path $data 'threads\1.json'
  $list = Join-Path $data 'workspace.json'
  $null = [IO.Directory]::CreateDirectory((Split-Path $talk))
  [IO.File]::WriteAllText($talk, $chat)
  [IO.File]::WriteAllText($list, '{"settings":{"download_updates":false},"threads":[{"id":1,"title":"Rename the kiln helper","project":null,"provider":"claude","created_at":1766700000,"updated_at":1766700000}],"next_thread_id":2,"active_thread":1}')
  Load-Page 'its browser loaded the page' $root
  Load-Page 'its browser loaded the page again' $root
  Check 'its browser saves a cookie' (Has-Cookie)

  # Molly saves its list of chats whenever it opens, so an old date means that it used another folder.
  Set-Old $list
  $env:RUNE_DIRS_ROOT = $root # The installer hands it on to the Molly it opens.
  Start-Process $exe
  $open = Wait-Until 45 { Window }
  Check 'it opened' $open
  Check 'it opened the chat' (Wait-Until 10 { Is-New $list })
  if ($open) { Update-Open 'published-after-update' $list }
  Remove-Item Env:RUNE_DIRS_ROOT
  Check 'the new Molly is still running' ([bool](Window))
  Check 'the new Molly opened the chat' (Is-New $list)
  Check 'the new Molly quits when its window closes' (Quit-Molly)
  Check 'all of it is this build' ((Programs) -eq $built)
  Load-Page 'the new browser loaded the page' $root
  Check 'the cookie is kept' (Has-Cookie)
  Check 'the chat is kept' ([IO.File]::ReadAllText($talk) -eq $chat -and [IO.File]::ReadAllText($list).Contains('"Rename the kiln helper"'))
  $null = Run (Join-Path $app 'uninstall.exe') @('/S') 60
}
Stop-Serving

if ($script:failures) { Write-Host "==> $script:failures checks failed"; exit 1 }
Write-Host '==> Every check passed'
