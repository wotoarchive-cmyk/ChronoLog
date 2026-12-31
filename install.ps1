<#
.SYNOPSIS
Installs, updates or removes ChronoLog for the current user. No administrator rights are needed.

.DESCRIPTION
Copies chronolog.exe to %LOCALAPPDATA%\ChronoLog, adds it to the Start menu, makes it start with
Windows (hidden in the tray) and starts it. Run it again to update.
Settings, tracked time and reports in %APPDATA%\ChronoLog are never touched.

.PARAMETER NoBuild
Use the chronolog.exe that is already there instead of building it from source.

.PARAMETER NoStartup
Leave the "Start with Windows" setting as it is.

.PARAMETER Uninstall
Remove the program, its Start menu shortcut and its startup entry. Your data is kept.
#>
[CmdletBinding()]
param(
    [switch]$NoBuild,
    [switch]$NoStartup,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'

$installDir = Join-Path $env:LOCALAPPDATA 'ChronoLog'
$installedExe = Join-Path $installDir 'chronolog.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'ChronoLog.lnk'
$dataDir = Join-Path $env:APPDATA 'ChronoLog'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$approvedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$italian = (Get-UICulture).TwoLetterISOLanguageName -eq 'it'

# Plain ASCII only: Windows PowerShell misreads accented letters in files without a BOM.
function Get-Text([string]$English, [string]$Italian) {
    if ($script:italian) { $Italian } else { $English }
}

function Write-Step([string]$English, [string]$Italian) {
    Write-Host ('  ' + (Get-Text $English $Italian))
}

function Get-ChronoLogProcess {
    $session = (Get-Process -Id $PID).SessionId
    @(Get-Process -Name chronolog -ErrorAction SilentlyContinue |
        Where-Object { $_.SessionId -eq $session })
}

function Stop-ChronoLog {
    $running = Get-ChronoLogProcess
    if (-not $running) { return }
    Write-Step 'Closing the running ChronoLog...' 'Chiudo ChronoLog in esecuzione...'

    # Closing the window would only hide it, so ChronoLog listens for this event instead.
    # It saves everything before it exits.
    $quit = $null
    if ([Threading.EventWaitHandle]::TryOpenExisting('Local\ChronoLog.Quit', [ref]$quit)) {
        [void]$quit.Set()
        $quit.Dispose()
        $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    }
    # Older versions do not know the event; at most the last minute is lost.
    $running | Where-Object { -not $_.HasExited } | ForEach-Object {
        Stop-Process -InputObject $_ -Force
        [void]$_.WaitForExit(5000)
    }
}

function Build-ChronoLog {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
    if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
    if (-not (Test-Path -LiteralPath $cargo)) {
        throw (Get-Text 'Rust is not installed. Get it from https://rustup.rs and try again.' `
                'Rust non risulta installato. Scaricalo da https://rustup.rs e riprova.')
    }
    # A running program cannot be overwritten. If it runs from the usual build folder, build in
    # another one, so that tracking goes on until the new version is ready.
    $targetDir = Join-Path $PSScriptRoot 'target'
    $output = Join-Path $targetDir 'release\chronolog.exe'
    if (Get-ChronoLogProcess | Where-Object { $_.Path -eq $output }) {
        $targetDir = Join-Path $targetDir 'install'
        $output = Join-Path $targetDir 'release\chronolog.exe'
    }
    Write-Step 'Building ChronoLog. The first time takes a few minutes...' `
        'Compilo ChronoLog. La prima volta richiede qualche minuto...'
    & $cargo build --release --locked --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml') `
        --target-dir $targetDir | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw (Get-Text 'The build failed; the messages above say why. Nothing was changed.' `
                'Compilazione non riuscita: il motivo si trova nei messaggi qui sopra. Non ho cambiato nulla.')
    }
    $output
}

function Find-ChronoLog {
    $isSource = Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml')
    if ($isSource -and -not $NoBuild) { return Build-ChronoLog }
    $candidates = @(Join-Path $PSScriptRoot 'chronolog.exe')
    if ($isSource) { $candidates += Join-Path $PSScriptRoot 'target\release\chronolog.exe' }
    $found = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $found) {
        throw (Get-Text 'chronolog.exe was not found. Keep it in the same folder as this installer.' `
                'chronolog.exe non trovato. Tienilo nella stessa cartella di questo installer.')
    }
    $found
}

function Copy-Program([string]$Source) {
    [void](New-Item -ItemType Directory -Force -Path $installDir)
    for ($attempt = 1; ; $attempt++) {
        try {
            Copy-Item -LiteralPath $Source -Destination $installedExe -Force
            break
        } catch {
            # An antivirus may hold the file for a moment after the program has exited.
            if ($attempt -ge 5) { throw }
            Start-Sleep -Milliseconds 500
        }
    }
    Unblock-File -LiteralPath $installedExe
}

function Set-Shortcut {
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = $installedExe
    $link.Arguments = ''
    $link.WorkingDirectory = $installDir
    $link.IconLocation = "$installedExe,0"
    $link.Description = 'ChronoLog'
    $link.Save()
}

function Set-Startup {
    if (-not (Test-Path $runKey)) { [void](New-Item -Path $runKey) }
    Set-ItemProperty -Path $runKey -Name 'ChronoLog' -Value "`"$installedExe`" --minimized"

    # Task Manager marks an entry it has turned off with an odd first byte. Respect that choice.
    $approved = (Get-ItemProperty -Path $approvedKey -ErrorAction SilentlyContinue).ChronoLog
    if ($approved -and ($approved[0] -band 1)) {
        Write-Step 'Start with Windows stays off, as chosen in Task Manager.' `
            'Avvio con Windows resta disattivato, come scelto in Gestione attivita.'
    } else {
        Write-Step 'ChronoLog will start with Windows, hidden in the tray.' `
            'ChronoLog si avvia con Windows, nascosto accanto all''orologio.'
    }
}

function Install-ChronoLog {
    $source = Find-ChronoLog
    $isUpdate = Test-Path -LiteralPath $installedExe
    Stop-ChronoLog
    Copy-Program $source
    Write-Step "Installed in $installedExe" "Installato in $installedExe"
    Set-Shortcut
    Write-Step 'Added to the Start menu.' 'Aggiunto al menu Start.'
    if (-not $NoStartup) { Set-Startup }

    if ($isUpdate) {
        Start-Process -FilePath $installedExe -ArgumentList '--minimized' -WorkingDirectory $installDir
        Write-Step 'Updated and running again in the tray, next to the clock.' `
            'Aggiornato e di nuovo attivo, accanto all''orologio.'
    } else {
        Start-Process -FilePath $installedExe -WorkingDirectory $installDir
        Write-Step 'ChronoLog is open. Closing its window keeps it running next to the clock.' `
            'ChronoLog si apre ora. Se chiudi la finestra resta attivo accanto all''orologio.'
    }
}

function Uninstall-ChronoLog {
    Stop-ChronoLog
    foreach ($key in $runKey, $approvedKey) {
        Remove-ItemProperty -Path $key -Name 'ChronoLog' -ErrorAction SilentlyContinue
    }
    foreach ($file in $shortcut, $installedExe) {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file -Force }
    }
    # Only the program lives here. Anything else in the folder is not ours to delete.
    if ((Test-Path -LiteralPath $installDir) -and -not (Get-ChildItem -LiteralPath $installDir -Force)) {
        Remove-Item -LiteralPath $installDir
    }
    Write-Step 'ChronoLog was removed.' 'ChronoLog rimosso.'
    Write-Step "Your settings and reports are still in $dataDir" `
        "Impostazioni e report restano in $dataDir"
}

Write-Host ''
Write-Host 'ChronoLog' -ForegroundColor Cyan
try {
    if ($Uninstall) { Uninstall-ChronoLog } else { Install-ChronoLog }
    Write-Host ''
    Write-Host (Get-Text 'Done.' 'Fatto.') -ForegroundColor Green
} catch {
    Write-Host ''
    Write-Host ((Get-Text 'Something went wrong: ' 'Qualcosa non ha funzionato: ') + $_.Exception.Message) -ForegroundColor Red
    exit 1
}
