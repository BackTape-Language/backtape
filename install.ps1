# Installs bt on Windows:
#   irm https://raw.githubusercontent.com/BackTape-Language/backtape/main/install.ps1 | iex
# $env:BT_VERSION picks a release (default: latest). $env:BT_INSTALL_DIR picks the folder.
& {
    $ErrorActionPreference = 'Stop'
    $repo = 'BackTape-Language/backtape'
    $dir = if ($env:BT_INSTALL_DIR) { $env:BT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\bt' }
    $name = 'bt-windows-x64.zip'
    $base = if ($env:BT_VERSION) {
        "https://github.com/$repo/releases/download/v$($env:BT_VERSION.TrimStart('v'))"
    } else {
        "https://github.com/$repo/releases/latest/download"
    }
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("bt-install-" + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "Downloading $name"
        Invoke-WebRequest -UseBasicParsing "$base/$name" -OutFile (Join-Path $tmp $name)
        Invoke-WebRequest -UseBasicParsing "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS')

        $line = Get-Content (Join-Path $tmp 'SHA256SUMS') | Where-Object { ($_ -split '\s+')[1] -eq $name }
        $want = if ($line) { ($line -split '\s+')[0] }
        $got = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $name)).Hash
        if (-not $want -or $want -ne $got) { throw "checksum of $name does not match; nothing was installed" }

        Expand-Archive -Path (Join-Path $tmp $name) -DestinationPath $tmp -Force
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        Copy-Item (Join-Path $tmp 'bt.exe') (Join-Path $dir 'bt.exe') -Force
    } finally {
        Remove-Item -Recurse -Force $tmp
    }

    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($path -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', (($path.TrimEnd(';'), $dir) -join ';').TrimStart(';'), 'User')
        $env:Path = "$env:Path;$dir"
        Write-Host "Added $dir to your PATH (new terminals will see it)."
    }
    Write-Host "Installed $(& (Join-Path $dir 'bt.exe') --version) to $dir"
}
