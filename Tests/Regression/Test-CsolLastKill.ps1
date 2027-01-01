#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$widget = Join-Path $PSScriptRoot '../../Widget'
$page = Join-Path $widget 'Pages/KillConfirmWidget'
function Snippet($path, $start, $end) {
    $src = (Get-Content -Raw -LiteralPath $path).Replace("`r`n", "`n")
    $i = $src.IndexOf($start)
    $j = $src.IndexOf($end, $i)
    if ($i -lt 0 -or $j -lt 0) { throw "Missing $start" }
    $src.Substring($i, $j - $i)
}
$route = "$page/Animation/KillConfirmWidgetPage.Animation.Routing.cs"
$settings = (Get-Content -Raw "$widget/Services/Settings/Games/CsolVoiceSettingsStore.cs") -replace 'using Windows.Storage;', ''
$source = @'
using System.Collections.Generic;
using KillConfirmGameBar.Services;
using System;
static class ApplicationData {
    public static class Current { public static class LocalSettings {
        public static Dictionary<string,object> Values = new Dictionary<string,object> {
            ["CsolSpecialVoicePriority"]=true, ["CsolLastKillSpecialAudio"]=false
        };
    }}
}
public class CsolLastKillProbe {
    enum GameStyleMode { Csol, Crossfire }
    static class GameStyleService { public static GameStyleMode Current; }
    static class LocalServiceEndpoints { public const string BaseUri = "http://localhost"; }
    static class KillEventChannels { public const string Combat="combat", Economy="economy"; }
    bool IsBombObjectiveEvent(KillEvent e) => false;
    void PlayAuxiliaryKillMarkIfEnabled(KillEvent e) {}
    static class LowerFeedbackAnimation {
        public static string Result;
        public static void PlayCsolKill(int count,string key) { Result=count+":"+key; }
    }
'@
$source += (Snippet "$widget/Services/Runtime/KillEventModels.cs" 'public sealed class KillEvent' 'public ulong PublishedUnixMs') + '}'
$source += (Snippet "$page/Animation/KillConfirmWidgetPage.TestPreset.cs" 'private sealed class TestPreset' 'public KillEvent ToKillEvent') + '}'
$source += Snippet "$page/KillConfirmWidgetPage.xaml.cs" 'private static readonly IReadOnlyDictionary<string, TestPreset>' 'private XboxGameBarWidget'
$source += Snippet $route 'private static TestPreset ResolveTestPreset' 'private async Task SendTestEventAsync'
$source += Snippet $route 'private static string BuildTestEventUri' 'private void NudgeAnimation'
$source += Snippet $route 'private void PlayCsolPrimaryAnimation' 'private void PlayCrossfirePrimaryAnimation'
$source += Snippet "$page/Configuration/KillConfirmWidgetPage.Language.cs" 'private static string GetTestPresetLabel' "    }`n}"
$source += @'
    public static void Run() {
        GameStyleService.Current=GameStyleMode.Csol;
        foreach(var pair in TestPresets) {
            var p=pair.Value;
            var preview=ResolveTestPreset(p, GameStyleMode.Csol);
            if (ResolveTestPreset(p,GameStyleMode.Crossfire)!=p || (!p.IsLastKill && preview!=p))
                throw new Exception("Unrelated preset changed: "+pair.Key);
        }
        foreach(var tag in new[]{"one_last","gold_last","badge_last"}) {
            var p=ResolveTestPreset(TestPresets[tag], GameStyleMode.Csol);
            string url=BuildTestEventUri(p);
            if (!url.Contains("/test/5?") || !url.Contains("last=true") || url.Contains("first=true")
                || url.Contains("headshot=true")!=(tag=="gold_last") || url.Contains("main=false")!=(tag=="badge_last")
                || !GetTestPresetLabel(tag,true).Contains("5") || !GetTestPresetLabel(tag,false).Contains("5"))
                throw new Exception(tag+": "+url);
        }
        var ui=new CsolLastKillProbe();
        ApplicationData.Current.LocalSettings.Values["CsolFirstLastIcon"]="firstkill";
        foreach(var legacy in new[]{"firstkill","revenge"}) {
            ApplicationData.Current.LocalSettings.Values["CsolLastKillIcon"]=legacy;
            if(CsolVoiceSettingsStore.Load().LastKillIcon!="lastkill") throw new Exception("Migration failed");
        }
        foreach(int count in new[]{1,2,3,4,5,8,10}) {
            ui.PlayCsolPrimaryAnimation(new KillEvent{KillCount=count,IsFirstKill=count==1,IsLastKill=true});
            if(LowerFeedbackAnimation.Result!=count+":lastkill") throw new Exception("Wrong live label");
        }
        ui.PlayCsolPrimaryAnimation(new KillEvent{KillCount=1,IsFirstKill=true});
        if(LowerFeedbackAnimation.Result!="1:firstkill") throw new Exception("First kill changed");
        foreach(var choice in new[]{"firstkill","revenge","lastkill"}) {
            var settings=CsolVoiceSettingsStore.Load();
            settings.LastKillIcon=choice;
            CsolVoiceSettingsStore.Save(settings);
            ui.PlayCsolPrimaryAnimation(new KillEvent{KillCount=2,IsLastKill=true});
            if(LowerFeedbackAnimation.Result!="2:"+choice) throw new Exception("Explicit choice lost");
        }
    }
}
'@
Add-Type -TypeDefinition ($source + ($settings -replace 'using System;', ''))
[CsolLastKillProbe]::Run()
'PASS: CSOL fifth-kill previews, live counts, icon migration and style isolation.'
