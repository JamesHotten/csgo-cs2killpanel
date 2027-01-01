#requires -Version 7.2
# One opt-in local pilot. Individual steps let the operator check usage between them.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Prepare','Record','Launch','Status','Rotate','Stop','Cleanup')][string]$Step,
    [Parameter(Mandatory)][ValidatePattern('^[0-9]{8}-[0-9]{6}$')][string]$Run,
    [Parameter(Mandatory)][string]$GameRoot,
    [switch]$Worldwide
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath $GameRoot).Path
$exe=Join-Path (Split-Path $root) 'bin\win64\cs2.exe'
$steam=(Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath
$uid=(Get-ItemProperty 'HKCU:\Software\Valve\Steam\ActiveProcess').ActiveUser
$prefs=Join-Path $steam "userdata\$uid\730\local\cfg"
$folder=Join-Path $PSScriptRoot "../../Output/LiveR17/$Run"
$diag=Join-Path $env:LOCALAPPDATA 'Packages\KillConfirmGameBar.Overlay_5jgcw66eyez0m\LocalState\Diagnostics'
$flag=Join-Path $diag 'record-gsi.txt'
$cfg=Join-Path $root 'cfg\kc_r17_observe.cfg'
$template=Join-Path $PSScriptRoot 'kc_r17_observe.cfg'
$ticketPath=Join-Path $folder 'ticket.txt'
$launchPath=Join-Path $folder 'launch.json'
$manifest=Join-Path $folder 'baseline.json'
$logRoot=Join-Path $root 'killconfirm_logs'
function Hash([string]$p) { (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash }
function CheckIdle {
    if(Get-Process -Name cs2,csgo,srcds -ErrorAction SilentlyContinue){throw 'Game/server already running'}
}
function ConfigFiles {
    Get-ChildItem -LiteralPath $prefs -File | Where-Object Name -match '\.vcfg$|^cs2_video\.txt$|^config\.cfg$'
    Get-ChildItem -LiteralPath "$root\cfg" -File -Filter '*.cfg' | Where-Object FullName -ne $cfg
}
if($Step -eq 'Prepare'){
    CheckIdle
    foreach($required in @($exe,"$root\maps\de_dust2.vpk","$root\cfg\gamestate_integration_killconfirm.cfg","$root\cfg\killconfirm_local_server.cfg",$flag,$template)){
        if(!(Test-Path -LiteralPath $required -PathType Leaf)){throw "Missing $required"}
    }
    if(!$uid -or (Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $cfg) -or
        (Get-Content $flag -Raw).Trim() -ne '0'){throw 'Existing test, recording or CFG. Aborting.'}
    $null=New-Item -ItemType Directory -Path $folder
    $backup=Join-Path $env:LOCALAPPDATA "KillConfirmBackups\pilot-$Run"
    if(Test-Path -LiteralPath $backup){throw 'Existing backup'}
    $null=New-Item -ItemType Directory -Path $backup
    $baseline=@(foreach($file in ConfigFiles){
        $group=if($file.DirectoryName -eq (Resolve-Path $prefs).Path){'prefs'}else{'cfg'}
        $copy=Join-Path $backup "$group-$($file.Name)"
        [IO.File]::Copy($file.FullName,$copy,$false)
        $sha=Hash $file.FullName
        if((Hash $copy) -ne $sha){throw 'Backup verification failed'}
        [pscustomobject]@{name=$file.Name;group=$group;sha=$sha}
    })
    if(!($baseline | Where-Object group -eq 'prefs')){throw 'Preferences not found'}
    [pscustomobject]@{root=$root;template=(Hash $template);files=$baseline;logs=@(Get-ChildItem -LiteralPath $logRoot -File -Filter '*.log' | ForEach-Object Name)} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifest
    [IO.File]::Copy($template,$cfg,$false)
    "Verified $($baseline.Count) original files. Test CFG staged; backup: $backup"
    return
}
$base=Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json
if($base.root -ne $root){throw 'Different game installation'}
$ticket=if(Test-Path $ticketPath){[long](Get-Content $ticketPath -Raw)}else{0}
$active=(Get-Content $flag -Raw).Trim()
switch($Step){
    Record {
        CheckIdle
        if($active -ne '0' -or $ticket){throw 'Recording marker in use'}
        & "$PSScriptRoot/Recording.ps1" -Action Start
        (Get-Content $flag -Raw).Trim() | Set-Content -LiteralPath $ticketPath
    }
    Rotate {
        if(!$ticket -or $active -ne "$ticket" -or !(Test-Path $launchPath)){throw 'Not our recording'}
        Add-Content -LiteralPath "$folder/prior-tickets.txt" -Value "$ticket"
        & "$PSScriptRoot/Recording.ps1" -Action Start
        (Get-Content $flag -Raw).Trim() | Set-Content -LiteralPath $ticketPath
    }
    Launch {
        CheckIdle
        if(!$ticket -or $active -ne "$ticket" -or (Hash $cfg) -ne $base.template){throw 'Pilot not ready'}
        if(Test-Path $launchPath){
            if(!$Worldwide -or (Test-Path "$folder/first-launch.json")){throw 'Pilot already launched'}
            [IO.File]::Copy($launchPath,"$folder/first-launch.json",$false)
        }
        if(!(Get-Process -Name cskillconfirm -ErrorAction SilentlyContinue)){throw 'Service is not active'}
        $start=[DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        if($start -lt $ticket -or ($start-$ticket) -gt 600000){throw 'Stale recording ticket'}
        [pscustomobject]@{start=$start;map='de_dust2'} | ConvertTo-Json | Set-Content -LiteralPath $launchPath
        $region=if($Worldwide){'-worldwide'}else{''}
        Start-Process -FilePath "$steam\steam.exe" -ArgumentList "-applaunch 730 $region -insecure -ip 127.0.0.1 +sv_lan 1 +game_type 0 +game_mode 1 +map de_dust2 +exec kc_r17_observe" -WindowStyle Hidden
        'Requested local practice on Dust II via Steam.'
    }
    Status {
        Get-Process -Name cs2,GameBar,KillConfirmGameBar,cskillconfirm -ErrorAction SilentlyContinue | Select-Object Name,Id,Responding,StartTime | Format-Table
        if($ticket) {
            Get-ChildItem -LiteralPath $diag -File -Filter '*.jsonl' | Where-Object {
                $_.BaseName -match '-(\d{13})$' -and [long]$Matches[1] -ge $ticket
            } | Select-Object Name,Length,LastWriteTime | Format-Table
        }
        Get-ChildItem -LiteralPath $logRoot -File -Filter '*.log' | Where-Object Name -notin $base.logs | Select-Object Name,Length,LastWriteTime | Format-Table
    }
    Stop {
        if($ticket -and $active -eq "$ticket"){ & "$PSScriptRoot/Recording.ps1" -Action Stop }
        if(Test-Path $launchPath) {
            $start=(Get-Content $launchPath -Raw | ConvertFrom-Json).start
            foreach($p in Get-Process -Name cs2 -ErrorAction SilentlyContinue){
                if($p.Path -eq $exe -and $p.StartTime.ToUniversalTime() -ge [DateTimeOffset]::FromUnixTimeMilliseconds($start).UtcDateTime){
                    $cmd=(Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)").CommandLine
                    if($cmd -match '\+exec\s+kc_r17_observe\b' -and $cmd -match '-insecure\b'){
                        "Close requested for pilot PID $($p.Id): $($p.CloseMainWindow())"
                    }
                }
            }
        }
    }
    Cleanup {
        CheckIdle
        if($ticket -and $active -eq "$ticket"){throw 'Stop recording first'}
        if(Test-Path -LiteralPath $cfg){
            $temp=Get-Item -LiteralPath $cfg
            if ($temp.LinkType -or (Hash $cfg) -ne $base.template){throw 'Test CFG changed; not removing'}
            Remove-Item -LiteralPath $temp.FullName
        }
        $diff=@(foreach($item in $base.files){
            $parent=if($item.group -eq 'prefs'){$prefs}else{"$root\cfg"}
            $p=Join-Path $parent $item.name
            if(!(Test-Path -LiteralPath $p) -or (Hash $p) -ne $item.sha){$item.name}
        })
        "Compared $($base.files.Count) original files. Differences: $($diff.Count)"
        $diff
    }
}
