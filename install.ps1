# Installs bt on Windows:
#   irm https://raw.githubusercontent.com/BackTape-Language/backtape/main/install.ps1 | iex
# $env:BT_VERSION picks a release (default: latest). $env:BT_INSTALL_DIR picks the folder.
& {
    $ErrorActionPreference = 'Stop'
    $repo = 'BackTape-Language/backtape'
    $dir = if ($env:BT_INSTALL_DIR) { $env:BT_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\bt' }
    $base = if ($env:BT_VERSION) {
        "https://github.com/$repo/releases/download/v$($env:BT_VERSION.TrimStart('v'))"
    } else {
        "https://github.com/$repo/releases/latest/download"
    }
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("bt-install-" + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Invoke-WebRequest -UseBasicParsing "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS')
        # The registry names the machine's processor even to a shell that is being emulated.
        # Releases before 2.0 have no arm64 build; the x64 one runs there too.
        $cpu = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
        $name = 'bt-windows-x64.zip'
        if ($cpu -eq 'ARM64' -and (Select-String -Quiet -Pattern 'bt-windows-arm64\.zip$' -Path (Join-Path $tmp 'SHA256SUMS'))) {
            $name = 'bt-windows-arm64.zip'
        }
        Write-Host "Downloading $name"
        Invoke-WebRequest -UseBasicParsing "$base/$name" -OutFile (Join-Path $tmp $name)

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
    Write-Host "For the Rust, C and C++ translators run:  bt setup toolchain"
}
