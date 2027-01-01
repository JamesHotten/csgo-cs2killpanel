#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../..'
$play = Get-Content -Raw "$root/Widget/Controls/Animations/Csol/CsolAnimation.Playback.cs"
$play = $play.Substring($play.IndexOf('private Action<int, string> _confirmCsolKill;'))
$play = $play.Substring(0, $play.IndexOf('private async Task PreloadCsolAnimationsAsync'))
$style = Get-Content -Raw "$root/Shared/Services/Styling/GameStyleService.Sanguosha.cs"
$source = @"
using System;
using System.Threading.Tasks;
using KillConfirmCompatibility.Services;
public class KillEvent {
    public bool IsCombatEvent=true, IsAssist, IsGrenadeKill, IsKnifeKill, IsHeadshot;
    public string EventKind="kill";
    public int KillCount;
}
public class SanguoshaGameplaySettingsValues {
    public bool GrenadeSpecialIconPriority, HeadshotSpecialIconPriority=true, KnifeSpecialIconPriority=true;
}
public static class SanguoshaGameplaySettingsStore {
    public static SanguoshaGameplaySettingsValues Settings=new SanguoshaGameplaySettingsValues();
    public static SanguoshaGameplaySettingsValues Load() => Settings;
}
public class ConfirmationProbe {
    class CsolKillAsset { public string SpecialKey; }
    class Asset { public CsolKillAsset CsolAsset = new CsolKillAsset(); }
    int _playToken;
    TaskCompletionSource<Asset> gate=new TaskCompletionSource<Asset>();
    Task<Asset> current;
    void PlayInternal(Func<object,Task<Asset>> load) { _playToken++; current=load(null); }
    Task<Asset> LoadCsolKillAssetAsync(int count,string key,object progress) => gate.Task;
    $play
    public static void Run() {
        var player=new ConfirmationProbe();
        player.PlayCsolKill(5,"headshot");
        player.ConfirmCsolKill(5,"lastkill");
        player.gate.SetResult(new Asset());
        var icon=player.current.Result.CsolAsset;
        if(icon.SpecialKey!="lastkill") throw new Exception("Lost early confirmation");
        player.ConfirmCsolKill(4,"firstkill");
        if(icon.SpecialKey!="lastkill") throw new Exception("Wrong count");
        player.ConfirmCsolKill(5,"revenge");
        if(icon.SpecialKey!="revenge" || player._playToken!=1) throw new Exception("Restarted");
        player._playToken++;
        player.ConfirmCsolKill(5,"firstkill");
        if(icon.SpecialKey!="revenge") throw new Exception("Stale play");
        foreach(bool priority in new[]{true,false}) {
            SanguoshaGameplaySettingsStore.Settings.GrenadeSpecialIconPriority=priority;
            for(int i=1;i<=10;i++) {
                var e=new KillEvent{KillCount=i, IsGrenadeKill=true};
                int want=(priority||i==1)?11:Math.Min(8,i);
                if(!GameStyleService.IsSanguoshaKillEvent(e) || GameStyleService.SanguoshaTier(e)!=want)
                    throw new Exception("Incorrect grenade tier: "+i);
            }
        }
    }
}
$style
"@
Add-Type -TypeDefinition $source
[ConfirmationProbe]::Run()
'PASS: CSOL early, active and stale confirmations; Sanguosha grenade icon priority for kills 1-10.'
