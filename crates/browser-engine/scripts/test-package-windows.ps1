param(
  [Parameter(Mandatory)][string]$TargetDir,
  [Parameter(Mandatory)][string]$Out,
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'package-windows.ps1') -Arch $Arch -Component Cef -StageOnly -TargetDir $TargetDir -Out $Out
$bundle = Join-Path $Out "stage-cef-$Arch\Molly Browser Engine"
foreach ($file in 'vk_swiftshader.dll', 'vk_swiftshader_icd.json', 'vulkan-1.dll') {
  if (-not (Test-Path -LiteralPath (Join-Path $bundle $file) -PathType Leaf)) {
    throw "Windows CEF stage missing: $file"
  }
}
Write-Output 'Windows CEF stage includes all three software Vulkan runtime files'
