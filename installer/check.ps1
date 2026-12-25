param([Parameter(Mandatory)][string]$Setup)

$ErrorActionPreference = 'Stop'

function Assert($Condition, $Text) {
    if (-not $Condition) { throw "failed: $Text" }
    Write-Output "ok: $Text"
}

$folder = Join-Path $env:LOCALAPPDATA 'Programs\Inlet'
$program = Join-Path $folder 'inlet.exe'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Inlet.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Inlet.lnk'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

$install = Start-Process $Setup '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TASKS=desktopicon' -Wait -PassThru
Assert ($install.ExitCode -eq 0) 'setup finishes'
Assert ((Test-Path $program) -and (Test-Path $menu) -and (Test-Path $desktop)) 'program and shortcuts are in place'

$app = Start-Process $program -PassThru
$null = $app.Handle
Start-Sleep 6
Assert (-not $app.HasExited) 'program keeps running'
taskkill /PID $app.Id | Out-Null
Assert ($app.WaitForExit(5000) -and $app.ExitCode -eq 0) 'program closes without an error'

$claude = Join-Path $env:USERPROFILE '.claude'
$settings = Join-Path $claude 'settings.json'
if (-not (Test-Path $settings)) {
    New-Item -ItemType Directory -Force $claude | Out-Null
    $hook = @{ type = 'command'; command = $program; args = @('--report', 'claude') }
    $json = @{ model = 'kept'; hooks = @{ Stop = @(@{ hooks = @($hook) }) } } | ConvertTo-Json -Depth 9
    [IO.File]::WriteAllText($settings, $json)
    $written = $true
}

Set-ItemProperty $run 'Inlet' "`"$program`""
$remove = Start-Process (Join-Path $folder 'unins000.exe') '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
Assert ($remove.ExitCode -eq 0) 'uninstall finishes'
Assert (-not ((Test-Path $program) -or (Test-Path $menu) -or (Test-Path $desktop))) 'program and shortcuts are gone'
Assert ($null -eq (Get-ItemProperty $run).Inlet) 'start with Windows is gone'
if ($written) {
    $left = Get-Content $settings -Raw
    Assert (($left -match 'kept') -and ($left -notmatch 'report')) 'hooks are gone and other settings stay'
}
