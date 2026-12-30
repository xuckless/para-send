# Puts the newest Para Send on this PC, for this user only, and checks what it downloaded. Run it again to update.
# $env:PARA_SEND_ARCHIVE = <file> installs an archive that is already here.
# $env:PARA_SEND_UNINSTALL = '1' takes it away again; what you received, your settings and pairings stay.
& {
    $ErrorActionPreference = 'Stop'
    # The progress bar makes a download many times slower in Windows PowerShell.
    $ProgressPreference = 'SilentlyContinue'
    # One that was just stopped can still be listed for a while.
    if (Get-Process para-send-app, para-send -ErrorAction SilentlyContinue | Where-Object { -not $_.HasExited }) {
        throw 'Para Send is running. Quit it from its icon by the clock, then run this again.'
    }

    $home_ = Join-Path $env:LOCALAPPDATA 'Programs\Para Send'
    $link = Join-Path ([Environment]::GetFolderPath('Programs')) 'Para Send.lnk'
    # PATH is read and written as it is stored: the usual way would replace every %name% in it with what it stands for today.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = @(([string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')).Split(';') | Where-Object { $_ -and $_ -ne $home_ })
    $setPath = {
        param($folders)
        $key.SetValue('Path', ($folders -join ';'), 'ExpandString')
        # Setting any variable this way tells open programs to read them again.
        [Environment]::SetEnvironmentVariable('PARA_SEND_INSTALLED', $null, 'User')
    }
    if ($env:PARA_SEND_UNINSTALL) {
        Remove-Item $home_, $link -Recurse -Force -ErrorAction SilentlyContinue
        # What "start at login" leaves.
        Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' 'Para Send' -ErrorAction SilentlyContinue
        & $setPath $path
        Write-Host 'Para Send is gone. What you received is still there, and so are its settings.'
        return
    }

    $temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
    New-Item -ItemType Directory $temp | Out-Null
    try {
        $archive = $env:PARA_SEND_ARCHIVE
        if (-not $archive) {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            $name = 'para-send-x86_64-pc-windows-msvc.zip'
            $from = 'https://github.com/xuckless/para-send/releases/latest/download'
            $archive = Join-Path $temp $name
            Write-Host 'Downloading Para Send...'
            Invoke-WebRequest -UseBasicParsing "$from/$name" -OutFile $archive
            Invoke-WebRequest -UseBasicParsing "$from/SHA256SUMS" -OutFile "$temp\sums"
            $line = Get-Content "$temp\sums" | Where-Object { $_.EndsWith("  $name") }
            if (-not $line -or $line.Split(' ')[0] -ne (Get-FileHash $archive -Algorithm SHA256).Hash) {
                throw 'The download is damaged. Nothing was installed. Try again.'
            }
        }
        Expand-Archive $archive $temp

        New-Item -ItemType Directory -Force $home_ | Out-Null
        Copy-Item "$temp\para-send\*" $home_ -Recurse -Force

        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($link)
        $shortcut.TargetPath = "$home_\para-send-app.exe"
        $shortcut.Save()

        & $setPath ($path + $home_)

        $version = & "$home_\para-send.exe" --version
        Write-Host "Installed $version. Open Para Send from the Start menu."
        Write-Host 'The para-send command works in a new terminal.'
    } finally {
        Remove-Item $temp -Recurse -Force
    }
}
