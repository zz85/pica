# Installs Pica on Windows, or brings it up to date. In PowerShell:
#
#   irm https://raw.githubusercontent.com/zz85/pica/main/scripts/install.ps1 | iex
#
# It goes to %LOCALAPPDATA%\Programs\Pica, with an entry in the Start menu, and doesn't
# need an administrator. $env:PICA_FOLDER chooses another folder.

# All of it is read before any of it runs, and what it sets is gone afterwards.
function Install-Pica {
    $ErrorActionPreference = 'Stop'
    # Drawing it takes longer than the download.
    $ProgressPreference = 'SilentlyContinue'
    $zip = 'https://github.com/zz85/pica/releases/latest/download/Pica-windows-x86_64.zip'

    if (-not [Environment]::Is64BitOperatingSystem -or [Environment]::OSVersion.Version.Major -lt 10) {
        throw 'Pica needs a 64-bit Windows 10 or later.'
    }
    $folder = $env:PICA_FOLDER
    if (-not $folder) { $folder = Join-Path $env:LOCALAPPDATA 'Programs' }
    New-Item -ItemType Directory -Force $folder | Out-Null
    $folder = (Resolve-Path -LiteralPath $folder).ProviderPath
    $pica = Join-Path $folder 'Pica'
    $program = Join-Path $pica 'pica.exe'
    if ((Test-Path -LiteralPath $pica) -and -not (Test-Path -LiteralPath $program)) {
        throw "There's something else called Pica in $folder. Choose a folder with `$env:PICA_FOLDER."
    }
    # Windows doesn't let go of a program that's running.
    if (Get-Process pica -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $program }) {
        throw 'Pica is open. Close it, and try again.'
    }

    # On the same disk, so that the new one takes the place of the old one at once.
    $work = Join-Path $folder ('.pica-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory $work | Out-Null
    try {
        Write-Host ('Downloading Pica' + [char]0x2026)
        # Older ones don't offer this by themselves, and GitHub takes nothing less.
        [Net.ServicePointManager]::SecurityProtocol =
            [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing $zip -OutFile "$work\pica.zip"
        Expand-Archive -LiteralPath "$work\pica.zip" -DestinationPath "$work\new"
        foreach ($file in 'pica.exe', 'Licenses.txt') {
            if (-not (Test-Path -LiteralPath "$work\new\Pica\$file")) { throw "That's not Pica." }
        }

        if (Test-Path -LiteralPath $pica) { Move-Item -LiteralPath $pica "$work\old" }
        try {
            Move-Item -LiteralPath "$work\new\Pica" $pica
        } catch {
            if (Test-Path -LiteralPath "$work\old") { Move-Item -LiteralPath "$work\old" $pica }
            throw
        }
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }

    $menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Pica.lnk'
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
    $link.TargetPath = $program
    $link.WorkingDirectory = $pica
    $link.Save()
    Write-Host "Pica is in $pica. Open it from the Start menu."
}

Install-Pica
