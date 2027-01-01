#requires -Version 7.2
# No desktop capture, global hooks, process injection or persistent settings.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9]{8}-[0-9]{6}$')][string]$Run,
    [ValidateRange(1,12)][int]$Seconds=5,
    [switch]$EnterObserver,
    [ValidatePattern('^kc[a-z]{1,10}$')][string[]]$Stage,
    [switch]$ConsoleOpen,
    [switch]$LeaveOpen,
    [switch]$StopAfterRound,
    [switch]$AutoRotate
)
$ErrorActionPreference='Stop'
$folder=Join-Path $PSScriptRoot "../../Output/LiveR17/$Run"
$base=Get-Content -LiteralPath "$folder/baseline.json" -Raw | ConvertFrom-Json
$launch=Get-Content -LiteralPath "$folder/launch.json" -Raw | ConvertFrom-Json
$diag=Join-Path $env:LOCALAPPDATA 'Packages\KillConfirmGameBar.Overlay_5jgcw66eyez0m\LocalState\Diagnostics'
$ticket=(Get-Content -LiteralPath "$folder/ticket.txt" -Raw).Trim()
$game=Get-Process cs2
$client=Get-Process cskillconfirm
$program=Join-Path (Split-Path $base.root) 'bin\win64\cs2.exe'
$cmd=(Get-CimInstance Win32_Process -Filter "ProcessId=$($game.Id)").CommandLine
if(@($game).Count -ne 1 -or @($client).Count -ne 1 -or $game.Path -ne $program -or
   $game.StartTime.ToUniversalTime() -lt [DateTimeOffset]::FromUnixTimeMilliseconds($launch.start).UtcDateTime -or
   $cmd -notmatch '\+exec\s+kc_r17_observe\b' -or $cmd -notmatch '-insecure\b' -or
   $cmd -notmatch '-ip\s+127\.0\.0\.1\b' -or $cmd -notmatch '\+sv_lan\s+1\b' -or
   $cmd -notmatch '\+map\s+de_dust2\b' -or $ticket -notmatch '^\d{13}$'){
    throw 'Not a single, local CS2 pilot'
}
function CheckRecording {
    if($game.HasExited -or $client.HasExited -or (Get-Content -LiteralPath "$diag/record-gsi.txt" -Raw).Trim() -ne $ticket){
        throw 'Pilot, service or recording stopped'
    }
}
function ObserverConfirmed {
    return [bool]($logs | Select-String 'switched from team <(TERRORIST|CT)> to <Spectator>' |
        Where-Object {$_.Line -notmatch '<BOT>'})
}
CheckRecording
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PilotWindow {
    delegate bool Callback(IntPtr h,IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback c,IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr root,Callback c,IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out Rect r);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h,StringBuilder s,int n);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h,int a,out int v,int n);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code,uint type);
    [DllImport("user32.dll")] static extern void keybd_event(byte key,byte scan,uint flags,UIntPtr extra);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern bool PostMessage(IntPtr w,uint msg,IntPtr wp,IntPtr lp);
    struct Rect { public int left,top,right,bottom; }
    public static string[] Snapshot(int[] owners) {
        var result=new List<string>();
        Callback inspect=(h,l)=>{
            GetWindowThreadProcessId(h,out var p);
            if(Array.IndexOf(owners,(int)p)<0 || !GetWindowRect(h,out var rect)) return true;
            var name=new StringBuilder(100);
            GetClassName(h,name,name.Capacity);
            if(name.ToString()!="Windows.UI.Core.CoreWindow" && !IsWindowVisible(h))return true;
            if(DwmGetWindowAttribute(h,14,out var cloak,4)!=0) cloak=-1;
            result.Add($"{name}:{h}:{rect.left},{rect.top},{rect.right},{rect.bottom}:visible={IsWindowVisible(h)}:min={IsIconic(h)}:cloak={cloak}");
            return true;
        };
        EnumWindows((root,l)=>{
            inspect(root,l);
            EnumChildWindows(root,inspect,l);
            return true;
        },IntPtr.Zero);
        return result.ToArray();
    }
    // The only supported input is the alias in the verified pilot CFG.
    public static void RunStage(IntPtr target,int pid,string alias,bool open,bool close) {
        // The first Enter may only commit the IME composition; on a direct
        // keyboard the second just submits an empty console line.
        var keys=new List<byte>();
        if(open)keys.Add(192);
        foreach(char c in alias.ToLowerInvariant()) {
            if(c<'a'||c>'z')throw new Exception("Invalid alias");
            keys.Add((byte)c);
        }
        // Escape also closes the console when the IME interprets a second
        // backtick as literal text.
        keys.AddRange(new byte[]{13,13});
        if(close)keys.Add(27);
        foreach(byte key in keys) {
            foreach(var mod in new[]{16,17,18,91,92}) if(GetAsyncKeyState(mod)<0) throw new Exception("Modifier held");
            GetWindowThreadProcessId(target,out var owner);
            if(target==IntPtr.Zero || owner!=pid || GetForegroundWindow()!=target)
                throw new Exception("Pilot not focused; input cancelled");
            if(key>='a' && key<='z'){
                if(!PostMessage(target,258,(IntPtr)key,(IntPtr)1)) throw new Exception("Console input failed");
                System.Threading.Thread.Sleep(16);
                continue;
            }
            var scan=(byte)MapVirtualKey(key,0);
            keybd_event(key,scan,0,UIntPtr.Zero);
            System.Threading.Thread.Sleep(32);
            keybd_event(key,scan,2,UIntPtr.Zero);
            System.Threading.Thread.Sleep(key==192?480:250);
        }
    }
}
'@
$replay=Get-ChildItem -LiteralPath $diag -Filter "replay-$($client.Id)-*.jsonl" |
    Where-Object {$_.BaseName -match '-(\d{13})$' -and [long]$Matches[1] -ge [long]$ticket} |
    Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
if(!$replay){throw 'No current replay'}
function LastFrame {
    $rows=@(Get-Content -LiteralPath $replay.FullName -Tail 12)
    for($i=$rows.Count-1;$i -ge 0;$i--){
        if($rows[$i] -match '"gsi":' -and $rows[$i].EndsWith('}')){
            return ($rows[$i]|ConvertFrom-Json).gsi
        }
    }
}
$logs=@(Get-ChildItem -LiteralPath "$($base.root)/killconfirm_logs" -Filter '*.log' |
    Where-Object {$_.Name -notin $base.logs -and $_.CreationTimeUtc -ge [DateTimeOffset]::FromUnixTimeMilliseconds($launch.start).UtcDateTime})
if(!$logs){throw 'Local logs missing'}
if($EnterObserver -or $Stage){
    if($EnterObserver -and $Stage){throw 'Use a single stage'}
    if($EnterObserver){$Stage='kcobserve'}
    if($Stage -eq 'kcobserve' -and (ObserverConfirmed)){
        throw 'Observer switch already recorded; not repeating the round restart'
    }
    $frame=LastFrame
    $replay.Refresh()
    $cfg=Join-Path $base.root 'cfg/kc_r17_observe.cfg'
    if($Stage.Count -gt 10){throw 'Too many stages'}
    foreach($aliasName in $Stage){
        if(!$game.MainWindowHandle -or !(Select-String -LiteralPath $cfg -Pattern "^alias $aliasName " -Quiet)){
            throw 'No verified pilot alias'
        }
    }
    if((Get-FileHash -LiteralPath $cfg).Hash -ne $base.template -or
        (Get-FileHash -LiteralPath "$PSScriptRoot/kc_r17_observe.cfg").Hash -ne $base.template -or
        !($logs|Select-String 'World triggered "Round_Start"' -Quiet) -or
        !($logs|Select-String 'de_dust2' -Quiet) -or
        !($logs|Select-String 'connected, address "loopback:' -Quiet) -or
        ($logs|Select-String 'connected, address "(?!loopback:|127\.0\.0\.1:)' | Where-Object {$_.Line -notmatch '<BOT>'}) -or
        ([datetime]::UtcNow-$replay.LastWriteTimeUtc).TotalSeconds -gt 17 -or
        # The replay deliberately anonymizes the map as de_offline.
        $launch.map -ne 'de_dust2' -or $frame.map.phase -ne 'live' -or $frame.map.mode -ne 'competitive' -or
        $game.MainWindowTitle -ne 'Counter-Strike 2'){throw 'Local match not verified; no input sent'}
    CheckRecording
    for($i=0;$i -lt $Stage.Count;$i++){
        CheckRecording
        [PilotWindow]::RunStage($game.MainWindowHandle,$game.Id,$Stage[$i],(!$ConsoleOpen -and $i -eq 0),(!$LeaveOpen -and $i -eq $Stage.Count-1))
    }
}
$sampleFile=Join-Path $folder 'windows.jsonl'
$ended=@($logs|Select-String 'World triggered "Round_End"').Count
$until=[datetime]::UtcNow.AddSeconds($Seconds)
do {
    CheckRecording
    $owners=@(Get-Process KillConfirmGameBar -ErrorAction SilentlyContinue|ForEach-Object Id)
    $snapshot=[ordered]@{at=[DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        focused=([PilotWindow]::GetForegroundWindow() -eq $game.MainWindowHandle)
        windows=[PilotWindow]::Snapshot([int[]]$owners)}
    ($snapshot | ConvertTo-Json -Compress) | Add-Content -LiteralPath $sampleFile -Encoding utf8
    Start-Sleep -Milliseconds 350
}while([datetime]::UtcNow -lt $until)
$frame=LastFrame
$replay.Refresh()
$observer=ObserverConfirmed
if($EnterObserver -and !$observer){throw 'No local observer confirmation. Check console before any retry.'}
$rotated=$false
$stopped=$false
$rounds=@($logs|Select-String 'World triggered "Round_End"').Count
if($StopAfterRound -and $rounds -gt $ended){
    # Allow late service settlement and CF terminal stages to flush.
    Start-Sleep -Milliseconds 2500
    CheckRecording
    $null=& "$PSScriptRoot/Invoke-LocalBotPilot.ps1" -Run $Run -GameRoot $base.root -Step Stop 6>$null
    $stopped=$true
}elseif($AutoRotate -and $replay.Length -ge 18MB){
    CheckRecording
    $null=& "$PSScriptRoot/Invoke-LocalBotPilot.ps1" -Run $Run -GameRoot $base.root -Step Rotate 6>$null
    $rotated=$true
}
$sidecar=Join-Path $diag "widget-$ticket.jsonl"
$serviceStart=([DateTimeOffset]$client.StartTime).ToUnixTimeMilliseconds()
$stages=if(Test-Path -LiteralPath $sidecar){
    Get-Content -LiteralPath $sidecar | Where-Object {$_ -match '"kind":"kill"' -and $_.EndsWith('}')} |
        ConvertFrom-Json | Where-Object published_ms -ge $serviceStart | ForEach-Object stage
}
[ordered]@{round=$frame.map.round;phase=$frame.round.phase;team=$frame.player.team;slot=$frame.player.observer_slot
    health=$frame.player.state.health;kills=$frame.player.state.round_kills;bytes=$replay.Length
    age=[math]::Round(([datetime]::UtcNow-$replay.LastWriteTimeUtc).TotalSeconds,1)
    observer=$observer;rotated=$rotated;service=$client.Id
    gameBarRunning=[bool](Get-Process GameBar -ErrorAction SilentlyContinue)
    rounds=$rounds;stopped=$stopped
    stages=($stages|Group-Object|ForEach-Object {"$($_.Name)=$($_.Count)"})
    ui=$snapshot} | ConvertTo-Json -Depth 5 -Compress
