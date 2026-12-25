# Counter-Strike 2 discovery and GSI configuration.
function Get-CounterStrikeInstallRoot {
    # Follow steamlocate-rs: locate Steam, enumerate its libraries, then
    # resolve app 730 from appmanifest_730.acf instead of guessing a localized
    # or user-selected game folder name. If registry data is missing, try only
    # safe Steam roots: standard install folders and a running steam.exe.
    $steamRoots = New-Object System.Collections.Generic.List[string]
    foreach ($registryPath in @(
        "HKLM:\Software\WOW6432Node\Valve\Steam",
        "HKLM:\Software\Valve\Steam",
        "HKCU:\Software\Valve\Steam"
    )) {
        try {
            $steam = Get-ItemProperty -Path $registryPath -ErrorAction Stop
            foreach ($property in @("InstallPath", "SteamPath")) {
                $candidate = $steam.$property
                if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Container)) {
                    $fullPath = [System.IO.Path]::GetFullPath(($candidate -replace "/", "\"))
                    if (-not $steamRoots.Contains($fullPath)) {
                        $steamRoots.Add($fullPath)
                    }
                }
            }
        }
        catch {
        }
    }

    foreach ($candidate in @(
        $(if (${env:ProgramFiles(x86)}) { Join-Path ${env:ProgramFiles(x86)} "Steam" }),
        $(if ($env:ProgramFiles) { Join-Path $env:ProgramFiles "Steam" }),
        $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA "Programs\Steam" })
    )) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Container)) {
            $fullPath = [System.IO.Path]::GetFullPath($candidate)
            if (-not $steamRoots.Contains($fullPath)) {
                $steamRoots.Add($fullPath)
            }
        }
    }

    try {
        $runningSteam = Get-Process -Name steam -ErrorAction Stop | Select-Object -First 1
        if ($runningSteam.Path) {
            $candidate = Split-Path -Parent $runningSteam.Path
            $fullPath = [System.IO.Path]::GetFullPath($candidate)
            if ((Test-Path -LiteralPath $fullPath -PathType Container) -and -not $steamRoots.Contains($fullPath)) {
                $steamRoots.Add($fullPath)
                Write-InstallLog "Running steam.exe fallback root: $fullPath"
            }
        }
    }
    catch {
    }

    if ($steamRoots.Count -eq 0) {
        Write-InstallLog "Steam was not found in the registry, standard folders, or a running steam.exe process."
        return $null
    }

    $libraries = New-Object System.Collections.Generic.List[string]
    foreach ($steamRoot in $steamRoots) {
        if (-not $libraries.Contains($steamRoot)) {
            $libraries.Add($steamRoot)
        }
        $libraryFolders = Join-Path $steamRoot "steamapps\libraryfolders.vdf"
        if (Test-Path -LiteralPath $libraryFolders -PathType Leaf) {
            foreach ($line in Get-Content -LiteralPath $libraryFolders -ErrorAction SilentlyContinue) {
                if ($line -match '^\s*"path"\s+"([^"]+)"') {
                    $candidate = $matches[1] -replace "\\\\", "\"
                    if (Test-Path -LiteralPath $candidate -PathType Container) {
                        $fullPath = [System.IO.Path]::GetFullPath($candidate)
                        if (-not $libraries.Contains($fullPath)) {
                            $libraries.Add($fullPath)
                        }
                    }
                }
            }
        }
    }

    foreach ($library in $libraries) {
        $manifestPath = Join-Path $library "steamapps\appmanifest_730.acf"
        if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
            continue
        }

        $manifestText = Get-Content -LiteralPath $manifestPath -Raw -ErrorAction SilentlyContinue
        if ($manifestText -and $manifestText -match '(?im)^\s*"installdir"\s+"([^"]+)"') {
            $installRoot = Join-Path $library ("steamapps\common\{0}" -f $matches[1])
            if (Test-Path -LiteralPath $installRoot -PathType Container) {
                $resolved = [System.IO.Path]::GetFullPath($installRoot)
                Write-InstallLog "steamlocate-style app 730 root: $resolved"
                return $resolved
            }
        }
    }

    Write-InstallLog "steamlocate-style lookup did not find appmanifest_730.acf in any Steam library."
    return $null
}

function Get-CounterStrikeInstallRoots {
    $roots = New-Object System.Collections.Generic.List[string]
    $steamRoots = New-Object System.Collections.Generic.List[string]
    foreach ($registryPath in @(
        "HKLM:\Software\WOW6432Node\Valve\Steam",
        "HKLM:\Software\Valve\Steam",
        "HKCU:\Software\Valve\Steam"
    )) {
        try {
            $steam = Get-ItemProperty -Path $registryPath -ErrorAction Stop
            foreach ($property in @("InstallPath", "SteamPath")) {
                $candidate = $steam.$property
                if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Container)) {
                    $full = [System.IO.Path]::GetFullPath(($candidate -replace "/", "\"))
                    if (-not $steamRoots.Contains($full)) { $steamRoots.Add($full) }
                }
            }
        }
        catch { }
    }

    $libraries = New-Object System.Collections.Generic.List[string]
    foreach ($steamRoot in $steamRoots) {
        if (-not $libraries.Contains($steamRoot)) { $libraries.Add($steamRoot) }
        $vdf = Join-Path $steamRoot "steamapps\libraryfolders.vdf"
        if (Test-Path -LiteralPath $vdf -PathType Leaf) {
            foreach ($line in Get-Content -LiteralPath $vdf -ErrorAction SilentlyContinue) {
                if ($line -match '^\s*(?:"\d+"|"path")\s+"([^"]+)"') {
                    $candidate = $matches[1] -replace "\\\\", "\"
                    if (Test-Path -LiteralPath $candidate -PathType Container) {
                        $full = [System.IO.Path]::GetFullPath($candidate)
                        if (-not $libraries.Contains($full)) { $libraries.Add($full) }
                    }
                }
            }
        }
    }

    foreach ($library in $libraries) {
        $common = Join-Path $library "steamapps\common"
        if (-not (Test-Path -LiteralPath $common -PathType Container)) { continue }
        foreach ($folder in Get-ChildItem -LiteralPath $common -Directory -ErrorAction SilentlyContinue) {
            $root = $folder.FullName
            $hasCs2 = Test-Path -LiteralPath (Join-Path $root "game\csgo\cfg") -PathType Container
            $hasLegacy = (Test-Path -LiteralPath (Join-Path $root "csgo.exe") -PathType Leaf) -and
                (Test-Path -LiteralPath (Join-Path $root "csgo\cfg") -PathType Container)
            if (($hasCs2 -or $hasLegacy) -and -not $roots.Contains($root)) { $roots.Add($root) }
        }
    }

    $primary = Get-CounterStrikeInstallRoot
    if ($primary -and -not $roots.Contains($primary)) { $roots.Add($primary) }
    return $roots
}

function New-Cs2GsiConfigText {
    param(
        [ValidateRange(1024, 65535)]
        [int]$ServicePort = 10087
    )

    $configLines = @(
        '"KillConfirmGameBar"',
        '{',
        (' "uri" "http://127.0.0.1:{0}/"' -f $ServicePort),
        ' "timeout" "0.5"',
        ' "buffer"  "0.01"',
        ' "throttle" "0.0"',
        ' "heartbeat" "15.0"',
        ' "auth"',
        ' {',
        '   "token" "killconfirm"',
        ' }',
        ' "data"',
        ' {',
        '   "provider"           "1"',
        '   "map"                "1"',
        '   "round"              "1"',
        '   "bomb"               "1"',
        '   "player_id"          "1"',
        '   "player_state"       "1"',
        '   "player_weapons"     "1"',
        '   "player_match_stats" "1"',
        '   "player_position"    "1"',
        '   "allplayers_id"          "1"',
        '   "allplayers_state"       "1"',
        '   "allplayers_weapons"     "1"',
        '   "allplayers_match_stats" "1"',
        ' }',
        '}'
    )

    return ($configLines -join "`r`n") + "`r`n"
}

function Get-Cs2GsiServicePort {
    param(
        [string]$CfgPath = "",
        [string]$AppPackageFamilyName = ""
    )

    # The widget's persisted selection is the source of truth. This also covers
    # an upgrade where the CFG is missing but the user's custom port survives.
    if ($env:LOCALAPPDATA -and -not [string]::IsNullOrWhiteSpace($AppPackageFamilyName)) {
        $widgetPortPath = Join-Path $env:LOCALAPPDATA ("Packages\{0}\LocalState\widget_port.txt" -f $AppPackageFamilyName)
        if (Test-Path -LiteralPath $widgetPortPath -PathType Leaf) {
            try {
                $widgetPortText = (Get-Content -LiteralPath $widgetPortPath -Raw -ErrorAction Stop).Trim()
                $widgetPort = 0
                if ([int]::TryParse($widgetPortText, [ref]$widgetPort) -and
                    $widgetPort -ge 1024 -and $widgetPort -le 65535) {
                    return $widgetPort
                }
            }
            catch {
            }
        }
    }

    # Older releases did not always create widget_port.txt. Preserve a valid
    # localhost port from their CFG rather than resetting it during an upgrade.
    if (-not [string]::IsNullOrWhiteSpace($CfgPath) -and
        (Test-Path -LiteralPath $CfgPath -PathType Leaf)) {
        try {
            $existingConfig = Get-Content -LiteralPath $CfgPath -Raw -ErrorAction Stop
            if ($existingConfig -match '(?im)^\s*"uri"\s+"http://127\.0\.0\.1:(\d{1,5})/"\s*$') {
                $existingPort = 0
                if ([int]::TryParse($matches[1], [ref]$existingPort) -and
                    $existingPort -ge 1024 -and $existingPort -le 65535) {
                    return $existingPort
                }
            }
        }
        catch {
        }
    }

    return 10087
}

function Install-Cs2GsiConfig {
    param([switch]$GsiOnly)

    $localServerLogText = @(
        '// KillConfirm CS2 local listen-server logging.',
        '// Local practice/listen servers only; remote online servers require server-side support.',
        'sv_logsdir "killconfirm_logs"',
        'sv_logfile 1',
        'sv_logflush 1',
        'log off',
        'log on',
        'echo "KillConfirm local server logging enabled"'
    ) -join "`r`n"

    $targets = foreach ($installRoot in Get-CounterStrikeInstallRoots) {
        foreach ($layout in @(
            @{ Version = "CS2"; Path = (Join-Path $installRoot "game\csgo\cfg"); IsCs2 = $true },
            @{ Version = "CS:GO Legacy"; Path = (Join-Path $installRoot "csgo\cfg"); IsCs2 = $false }
        )) {
            $cfgRoot = $layout.Path
            if (-not (Test-Path -LiteralPath $cfgRoot -PathType Container)) { continue }
            if (-not $layout.IsCs2 -and -not (Test-Path -LiteralPath (Join-Path $installRoot "csgo.exe") -PathType Leaf)) { continue }
            $cfgPath = Join-Path $cfgRoot "gamestate_integration_killconfirm.cfg"
            [pscustomobject]@{ Layout = $layout; File = $cfgPath }
        }
    }
    $existing = $targets | Where-Object { Test-Path -LiteralPath $_.File -PathType Leaf } | Select-Object -First 1
    $fallback = if ($existing) { $existing.File } else { "" }
    $servicePort = Get-Cs2GsiServicePort -CfgPath $fallback -AppPackageFamilyName $PackageFamilyName
    $configText = New-Cs2GsiConfigText -ServicePort $servicePort
    foreach ($target in $targets) {
        $cfgPath = $target.File
        $layout = $target.Layout
        $cfgRoot = $layout.Path
        try {
            if ($layout.IsCs2 -and -not $GsiOnly) {
                $localServerCfg = Join-Path $cfgRoot "killconfirm_local_server.cfg"
                if (-not (Test-Path -LiteralPath $localServerCfg)) {
                    [System.IO.File]::WriteAllText($localServerCfg, $localServerLogText + [Environment]::NewLine, [System.Text.Encoding]::ASCII)
                }
            }
            $original = $null
            if (Test-Path -LiteralPath $cfgPath) {
                $original = [System.IO.File]::ReadAllText($cfgPath)
                $originalPort = Get-Cs2GsiServicePort -CfgPath $cfgPath
                $standard = New-Cs2GsiConfigText -ServicePort $originalPort
                if (($original -replace '\r\n', "\n") -cne ($standard -replace '\r\n', "\n")) {
                    Add-InstallResult -Status Warning -Item "$($layout.Version) GSI" -Detail "Custom CFG preserved: $cfgPath"
                    continue
                }
            }
            if ($original -cne $configText) {
                [System.IO.File]::WriteAllText($cfgPath, $configText, [System.Text.Encoding]::ASCII)
            }
            Write-InstallLog "$($layout.Version) GSI config installed: $cfgPath (port=$servicePort)"
            Add-InstallResult -Status Success -Item "$($layout.Version) GSI 配置" -Detail "已写入：$cfgPath（端口 $servicePort）"
        }
        catch {
            Add-InstallResult -Status Warning -Item "$($layout.Version) GSI" -Detail "$cfgPath : $($_.Exception.Message)"
        }
    }

    if (-not $targets) {
        Write-Warning "No CS2 or CS:GO Legacy cfg folder was found. Install the GSI cfg manually or use the CFG page later."
        Add-InstallResult -Status Warning -Item "Counter-Strike GSI 配置" -Detail "没有找到 CS2/Legacy CFG 目录；可在插件内稍后配置"
    }

    $runningCs2 = @(Get-Process -Name "cs2", "csgo" -ErrorAction SilentlyContinue)
    if ($runningCs2.Count -gt 0) {
        $message = "CS2 is currently running. Close and reopen CS2 so it reloads gamestate_integration_killconfirm.cfg."
        Write-InstallLog $message
        Write-Warning $message
    }
}

function Install-LegacyControlledBotBridge {
    $installedPackage = Get-InstalledOverlayPackage
    $bridgeRoot = Join-Path $installedPackage.InstallLocation "KillConfirmService\legacy_bridge"
    $smxSource = Join-Path $bridgeRoot "killconfirm_bridge.smx"
    $spSource = Join-Path $bridgeRoot "killconfirm_bridge.sp"
    if (-not (Test-Path -LiteralPath $smxSource -PathType Leaf)) {
        Write-InstallLog "Legacy bridge payload is not present; skipping SourceMod bridge installation."
        return
    }

    $roots = New-Object System.Collections.Generic.List[string]
    foreach ($root in Get-CounterStrikeInstallRoots) {
        if (-not $roots.Contains($root)) { $roots.Add($root) }
    }
    if ($PackageFamilyName -and $env:LOCALAPPDATA) {
        $configuredServers = Join-Path $env:LOCALAPPDATA "Packages\$PackageFamilyName\LocalState\legacy-bridge-servers.txt"
        if (Test-Path -LiteralPath $configuredServers -PathType Leaf) {
            foreach ($line in Get-Content -LiteralPath $configuredServers -ErrorAction SilentlyContinue) {
                $candidate = $line.Trim().Trim('"')
                if (-not $candidate -or $candidate.StartsWith('#')) { continue }
                foreach ($resolved in @($candidate, (Join-Path $candidate "server"))) {
                    if ((Test-Path -LiteralPath (Join-Path $resolved "srcds.exe") -PathType Leaf) -and
                        -not $roots.Contains($resolved)) {
                        $roots.Add([System.IO.Path]::GetFullPath($resolved))
                    }
                }
            }
        }
    }

    foreach ($root in $roots) {
        $sourcemod = Join-Path $root "csgo\addons\sourcemod"
        if (-not (Test-Path -LiteralPath $sourcemod -PathType Container)) { continue }
        $plugins = Join-Path $sourcemod "plugins"
        New-Item -ItemType Directory -Force -Path $plugins | Out-Null
        Copy-Item -LiteralPath $smxSource -Destination (Join-Path $plugins "killconfirm_bridge.smx") -Force
        $scripting = Join-Path $sourcemod "scripting"
        if ((Test-Path -LiteralPath $spSource -PathType Leaf) -and
            (Test-Path -LiteralPath $scripting -PathType Container)) {
            Copy-Item -LiteralPath $spSource -Destination (Join-Path $scripting "killconfirm_bridge.sp") -Force
        }
        Write-InstallLog "Legacy SourceMod controlled-bot bridge installed: $root"
        Add-InstallResult -Status Success -Item "Legacy 接管机器人桥" -Detail "已安装到：$root"
    }
}
