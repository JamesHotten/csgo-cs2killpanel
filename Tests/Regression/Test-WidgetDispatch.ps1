#Requires -Version 7.0
# Run the widget dispatcher, including its per-style animation methods, without
# registering an app or posting synthetic events to the user's active game.
$ErrorActionPreference='Stop'
$widget = Join-Path $PSScriptRoot '../../Widget'
$anim = Join-Path $widget 'Pages/KillConfirmWidget/Animation'
function Production([string]$file, [string]$start, [string]$end) {
    $text = Get-Content -Raw -LiteralPath $file
    $text = $text.Replace("`r`n","`n")
    $end = $end.Replace("`r`n","`n")
    $i = $text.IndexOf($start)
    if ($i -lt 0) { throw "Missing $start in $file" }
    $j = $text.IndexOf($end, $i + $start.Length)
    if ($j -lt 0) { throw "Missing $end in $file" }
    $text.Substring($i, $j-$i)
}
$base = Join-Path $anim 'KillConfirmWidgetPage.Animation.cs'
$styles = Join-Path $widget 'Services/Styling/GameStyleService.cs'
$dispatch = @(
    Production "$widget/Pages/KillConfirmWidget/KillConfirmWidgetPage.xaml.cs" 'private Storyboard _teamBonusFade;' 'private Storyboard _wallshotFade;'
    Production $base 'private void HandleKillEvent(' 'private static void ConfigureFeedbackAppearance('
    Production $base 'private static bool IsBattlefieldTextEvent(' "    }$([Environment]::NewLine)}"
    Production "$anim/KillConfirmWidgetPage.Animation.Routing.cs" 'private static bool IsBombObjectiveEvent(' 'private TestPreset GetSelectedTestPreset('
    foreach ($style in 'Battlefield6','Sanguosha','Titanfall2','WarThunder','Rdr2','Cod2022','LeagueOfLegends') {
        Production "$anim/KillConfirmWidgetPage.Animation.$style.cs" "private void Play$($style)PrimaryAnimation(" "    }$([Environment]::NewLine)}"
    }
) -join [Environment]::NewLine
# The recording sinks replace Win2D only; methods/arguments are taken from the real switch.
$sinks = [regex]::Matches($dispatch,'(?:Feedback|Badge)Animation\.(\w+)\(') |
    ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique |
    ForEach-Object { "public void $_(params object[] args) => Record(""$_"",args);" }
$eventModels = (Get-Content -Raw "$widget/Services/Runtime/KillEventModels.cs") -replace '(?s)^.*?namespace ', 'namespace '
$styleEnum = Production $styles 'internal enum GameStyleMode' 'internal static partial class GameStyleService'
$frames = Production "$widget/Services/Styling/KillFeedbackFrameDefinition.cs" 'internal enum KillFeedbackLayer' 'public static KillFeedbackLayer GetLegacyPrimaryLayer'
$extendedStyles = Production $styles 'internal static bool IsExtendedStyle' 'public const string SettingKey'
$calabiyau = Production $styles 'public static bool IsCalabiyauKillEvent(' 'public static bool IsCustomModuleKey('
$auxiliaryStyles = [regex]::Match((Get-Content -Raw $styles),'(?ms)^        public static bool IsAuxiliaryKillMarkStyle\(.*?public static bool IsBattlefieldKillMarkStyle\(.*?^        \}').Value
$sanguosha = Production "$widget/../Shared/Services/Styling/GameStyleService.Sanguosha.cs" 'public static bool IsSanguoshaPodiEvent(' 'public static int SanguoshaTier('
$recordingMethods = $sinks -join [Environment]::NewLine
$source = @"
using System;
using System.Linq;
using System.Collections.Generic;
using KillConfirmGameBar.Services;
$eventModels
$styleEnum
$frames
}
internal static class GameStyleService {
    internal static GameStyleMode Current;
$extendedStyles
$calabiyau
$auxiliaryStyles
$sanguosha
}
public class DispatchTest {
    enum UiLanguage { SimplifiedChinese }
    static class LocalizationManager { public static UiLanguage Current => UiLanguage.SimplifiedChinese; }
    static class App { public static void Log(string value) {} }
    static class R17WidgetTrace {
        public static readonly List<string> Calls = new List<string>();
        public static void Record(string stage, KillEvent e) => Calls.Add(stage+":"+e.EventKind+":"+e.KillCount);
    }
    static class LolEventAdapter { public static bool IsLolObjectiveLabel(string name) => false; }
    static class ValorantPackService { public static bool IsValorantPackKey(string name) => name.StartsWith("valorant_"); }
    static string GetSelectedIconPack() => "valorant_legacy";
    static string GetSelectedVoicePackPreset() => "valorant_audio";
    static class WallshotSettingsStore { public static bool Enabled=true, CrossfirePriority=true; }
    class CrossfireGameplaySettingsValues {
        public bool FirstKillEffectEnabled=true, LastKillEffectEnabled=true, HeadshotSpecialIconPriority=true, KnifeSpecialIconPriority=true, GrenadeSpecialIconPriority=true;
    }
    static class CrossfireGameplaySettingsStore { public static CrossfireGameplaySettingsValues Load() => new CrossfireGameplaySettingsValues(); }
    class CsolVoiceSettingsValues { public string FirstKillIcon="firstkill", LastKillIcon="lastkill"; }
    static class CsolVoiceSettingsStore { public static CsolVoiceSettingsValues Load() => new CsolVoiceSettingsValues(); }
    class KillFeedbackVisibilitySettingsValues {
        public bool LowerEnabled=true, CrosshairEnabled=true, UpperEnabled=true;
        public int LowerOpacityPercent=100, CrosshairOpacityPercent=100, UpperOpacityPercent=100;
    }
    // Run the production bonus routing/formatting with only the XAML surfaces replaced.
    static class Rdr2SettingsStore {
        public const int BountyCash=1;
        public static int LoadBountyDisplayMode()=>cashMode ? BountyCash : 0;
    }
    static class Cod2022SettingsStore {
        public const int PointsReward=1;
        public static int LoadPointsDisplayMode()=>cashMode ? PointsReward : 0;
    }
    static bool cashMode=true;
    class Label { public string Text {get;set;} }
    Label LowerTeamBonus=new Label(), UpperTeamBonus=new Label(), CrosshairTeamBonus=new Label();
    enum FillBehavior { Stop }
    class LinearDoubleKeyFrame { public TimeSpan KeyTime; public double Value; }
    class DoubleAnimationUsingKeyFrames {
        public FillBehavior FillBehavior;
        public List<LinearDoubleKeyFrame> KeyFrames=new List<LinearDoubleKeyFrame>();
    }
    class Storyboard {
        public List<DoubleAnimationUsingKeyFrames> Children=new List<DoubleAnimationUsingKeyFrames>();
        public static void SetTarget(DoubleAnimationUsingKeyFrames animation,Label target){}
        public static void SetTargetProperty(DoubleAnimationUsingKeyFrames animation,string property){}
        public int Begins;
        public void Begin(){ Begins++; }
        public void Stop(){}
    }
    static class KillFeedbackVisibilitySettingsStore {
        public static KillFeedbackVisibilitySettingsValues Settings=new KillFeedbackVisibilitySettingsValues();
        public static KillFeedbackVisibilitySettingsValues Load(GameStyleMode style) => Settings;
    }
    static void ConfigureFeedbackAppearance(KillConfirmAnimation sink,KillFeedbackVisibilitySettingsValues settings,KillFeedbackLayer layer){}
    static void UpdateWallshotBadge(GameStyleMode mode,KillEvent ev,KillFeedbackVisibilitySettingsValues settings){}
    class KillConfirmAnimation {
        public class WarThunderCombatDispatchPayload {
            public string Name;
            public override string ToString() => Name;
        }
        public static WarThunderCombatDispatchPayload CreateWarThunderPayload(KillEvent value,string name) => new WarThunderCombatDispatchPayload {Name=name};
        public List<string> Calls=new List<string>();
        public int SurfaceTraces;
        public void Record(string name,object[] args) {
            if(name=="TraceLowerSurface") { SurfaceTraces++; return; }
            Calls.Add(name+":"+string.Join(",",args));
        }
        public void TriggerGameEvent(KillEvent e) => Record(e.EventKind,new object[0]);
$recordingMethods
    }
    KillConfirmAnimation LowerFeedbackAnimation=new KillConfirmAnimation(), CrosshairFeedbackAnimation=new KillConfirmAnimation(),
        UpperFeedbackAnimation=new KillConfirmAnimation(), LowerBadgeAnimation=new KillConfirmAnimation(), DanmakuOverlayControl=new KillConfirmAnimation();
    $dispatch
    public static string Run() {
        var failures=new List<string>();
        int cases=0;
        foreach(GameStyleMode style in Enum.GetValues<GameStyleMode>()) {
            GameStyleService.Current=style;
            string prefix=style switch {
                GameStyleMode.Crossfire => "PlayCodeKill", GameStyleMode.Valorant => "PlayNativeValorantKill",
                GameStyleMode.CustomModule => "PlayCustomKill", _ => "Play"+style
            };
            bool feed = "Battlefield1 Battlefield4 Battlefield5 Battlefield2042 Battlefield6 Pubg DeltaForce Titanfall2 WarThunder Rdr2 Cod2022 LeagueOfLegends ModernWarfare2019".Split(' ').Contains(style.ToString());
            bool assists=feed || "Overwatch Apex Csol Crossfire".Split(' ').Contains(style.ToString());
            bool namedFeed="Battlefield1 Battlefield4 Battlefield5 Battlefield2042 Battlefield6 Pubg Titanfall2 WarThunder Rdr2 Overwatch Apex".Split(' ').Contains(style.ToString());
            foreach(string kind in "kill headshot wallhead grenade knife first last assist bomb_plant bomb_defuse hostage_interact hostage_rescue round_win round_loss player_death kill_confirmation".Split(' ')) {
                bool kill = "kill headshot wallhead grenade knife first last".Split(' ').Contains(kind);
                bool bomb = kind.StartsWith("bomb_");
                bool confirm=kind=="kill_confirmation";
                var e = new KillEvent {
                    KillCount=kind=="last" || confirm ? 5 : kill ? 1 : 0,
                    EventKind=kill ? "kill" : kind, IsAssist=kind=="assist", IsGrenadeKill=kind=="grenade",
                    IsHeadshot=kind=="headshot" || kind=="wallhead", IsWallshot=kind=="wallhead",
                    IsKnifeKill=kind=="knife", IsFirstKill=kind=="first", IsLastKill=kind=="last" || confirm,
                    PlayMainAnimation=kill || confirm, TargetName=" Victim ", PlayerName="Attacker", WeaponName="AK"
                };
                e.EventChannel=KillEventChannels.Normalize(null,e.EventKind,e.IsAssist);
                bool expected=kill || (kind=="assist" ? assists : confirm ? style==GameStyleMode.Crossfire || style==GameStyleMode.Csol
                    : kind!="player_death" && (feed || (bomb && style==GameStyleMode.Crossfire) || (kind=="bomb_defuse" && style==GameStyleMode.Sanguosha)));
                foreach (bool visible in new[]{true,false}) {
                    cases++;
                    var test=new DispatchTest();
                    KillFeedbackVisibilitySettingsStore.Settings=new KillFeedbackVisibilitySettingsValues {LowerEnabled=visible,UpperEnabled=visible,CrosshairEnabled=visible};
                    test.HandleKillEvent(e);
                    var layers=new[]{test.LowerFeedbackAnimation,test.UpperFeedbackAnimation,test.LowerBadgeAnimation,test.CrosshairFeedbackAnimation};
                    var all=layers.SelectMany(l=>l.Calls).ToArray();
                    string label=style+"/"+kind+"/"+visible;
                    if(layers.Any(l=>l.Calls.Count>1)) failures.Add(label+" duplicate call");
                    if(layers.Sum(l=>l.SurfaceTraces)>(visible?1:0)) failures.Add(label+" duplicate or hidden trace");
                    if ((all.Length>0)!=(expected && visible)) failures.Add(label+" expected="+expected+" got="+string.Join(";",all));
                    if(test.DanmakuOverlayControl.Calls.Count!=(confirm?0:1)) failures.Add(label+" reactions");
                    if(!visible || !expected) continue;
                    if(kill && (namedFeed || style==GameStyleMode.Cod2022 || style==GameStyleMode.DeltaForce)) {
                        if(!all.Any(c=>c.Contains("Victim")) || all.Any(c=>c.Contains("Attacker") || c.Contains(" Victim ")))
                            failures.Add(label+" wrong victim name");
                        if(all.Any(c=>c.Contains("穿墙 · Victim")) != (namedFeed && kind=="wallhead"))
                            failures.Add(label+" wrong wallshot prefix");
                    }
                    if(kill && KillFeedbackFrameDefinition.HasUpperLayer(style) &&
                        (!test.UpperFeedbackAnimation.Calls.Any(c=>c.StartsWith(prefix)) ||
                         !test.CrosshairFeedbackAnimation.Calls.Any(c=>c.StartsWith(prefix)))) failures.Add(label+" upper or crosshair route");
                    if(kill && !(kind=="wallhead" && style==GameStyleMode.Crossfire)
                        && !test.LowerFeedbackAnimation.Calls.Any(c=>c.StartsWith(prefix))) failures.Add(label+" wrong lower animation");
                    if(style==GameStyleMode.Crossfire) {
                        var action=kind switch { "bomb_plant"=>"c4", "bomb_defuse"=>"c4defuse", "wallhead"=>"headwallshot",
                            "knife"=>"knife", "grenade"=>"grenade", "last"=>"multi5", "headshot"=>"headshot", _=>null };
                        if(action!=null && !all.Any(c=>c.Contains(":"+action+","))) failures.Add(label+" missing "+action);
                    }
                    if(style==GameStyleMode.Csol && kind=="last" && !all.Any(c=>c.Contains(":5,lastkill"))) failures.Add(label+" missing LAST KILL");
                    if(style==GameStyleMode.Valorant && !all.Any(c=>c.Contains(":valorant_legacy,"))) failures.Add(label+" voice replaced icon");
                }
            }
            // Bonus is text only: no second win, combat reaction, badge or danmaku.
            foreach(string scenario in new[]{"cash","hidden","zero","combat","native"}) {
                cases++;
                cashMode=scenario!="native";
                bool visible=scenario!="hidden";
                var test=new DispatchTest();
                KillFeedbackVisibilitySettingsStore.Settings=new KillFeedbackVisibilitySettingsValues {
                    LowerEnabled=visible,UpperEnabled=visible,CrosshairEnabled=visible };
                test.HandleKillEvent(new KillEvent {EventKind="ct_team_bonus",
                    EventChannel=KillEventChannels.Normalize(scenario=="combat"?"combat":null,"ct_team_bonus",false),
                    MoneyReward=scenario=="zero"?0:100,RoundNumber=4,MoneyEpoch=2});
                bool show=visible && (scenario=="cash" || scenario=="native") && feed &&
                    style!=GameStyleMode.Pubg && style!=GameStyleMode.WarThunder &&
                    (cashMode || (style!=GameStyleMode.Rdr2 && style!=GameStyleMode.Cod2022));
                bool delta=show && style==GameStyleMode.DeltaForce;
                var calls=new[]{test.LowerFeedbackAnimation,test.UpperFeedbackAnimation,test.LowerBadgeAnimation,
                    test.CrosshairFeedbackAnimation,test.DanmakuOverlayControl}.SelectMany(l=>l.Calls);
                if(!calls.SequenceEqual(delta ? new[]{"ShowDeltaForceTeamBonus:团队消灭奖励,100,4,2"} : Array.Empty<string>()))
                    failures.Add(style+"/"+scenario+" bonus replayed or routed incorrectly");
                bool upper=style==GameStyleMode.Rdr2;
                bool cross=style==GameStyleMode.Cod2022 || style==GameStyleMode.LeagueOfLegends || style==GameStyleMode.ModernWarfare2019;
                string amount=style==GameStyleMode.LeagueOfLegends?"100g":(char)36+(upper?"10.00":"100");
                string text=show && !delta ? "团队消灭奖励 +"+amount : null;
                if(test.LowerTeamBonus.Text!=(!upper && !cross ? text:null) ||
                   test.UpperTeamBonus.Text!=(upper ? text:null) || test.CrosshairTeamBonus.Text!=(cross ? text:null) ||
                   (test._teamBonusFade?.Begins ?? 0)!=(text==null?0:1))
                    failures.Add(style+"/"+scenario+" bonus text or visibility");
            }
            cashMode=true;
            var obs=new DispatchTest();
            KillFeedbackVisibilitySettingsStore.Settings=new KillFeedbackVisibilitySettingsValues();
            obs.HandleKillEvent(new KillEvent {EventChannel=KillEventChannels.Normalize("future","bomb_plant",false),EventKind="bomb_plant",KillCount=1,PlayMainAnimation=true});
            cases++;
            if(new[]{obs.DanmakuOverlayControl,obs.LowerFeedbackAnimation,obs.UpperFeedbackAnimation,obs.LowerBadgeAnimation,obs.CrosshairFeedbackAnimation}.Any(l=>l.Calls.Count!=0))
                failures.Add(style+" observation escaped");
        }
        // R16 C group: same-ms grenade finisher + victory and two shots 212 ms apart.
        // Reuse a single widget, without resetting its layers at the round boundary.
        GameStyleService.Current=GameStyleMode.Crossfire;
        KillFeedbackVisibilitySettingsStore.Settings=new KillFeedbackVisibilitySettingsValues();
        var cf=new DispatchTest();
        R17WidgetTrace.Calls.Clear();
        void Send(ulong ms,string kind,int count=0,bool grenade=false,bool last=false) {
            cf.HandleKillEvent(new KillEvent {EventKind=kind,EventChannel=KillEventChannels.Normalize(null,kind,false),
                KillCount=count, IsGrenadeKill=grenade, IsLastKill=last, PlayMainAnimation=kind=="kill", PublishedUnixMs=ms});
        }
        Send(117739,"kill",5,true,true);
        Send(117739,"round_win");
        Send(144237,"kill",2,true);
        Send(145621,"kill",3);
        Send(145833,"kill",4);
        Send(150657,"round_win");
        if (!cf.LowerFeedbackAnimation.Calls.Select(c=>c.Split(',')[0]).SequenceEqual(
                new[]{"PlayCodeKill:grenade","PlayCodeKill:grenade","PlayCodeKill:multi3","PlayCodeKill:multi4"}) ||
            !cf.LowerBadgeAnimation.Calls.Select(c=>c.Split(',')[0]).SequenceEqual(new[]{"PlayCodeKill:lastkill"}) ||
            cf.DanmakuOverlayControl.Calls.Count!=6 ||
            !R17WidgetTrace.Calls.Where(c=>c.StartsWith("primary:") || c.StartsWith("skip_style:")).SequenceEqual(
                new[]{"primary:kill:5","skip_style:round_win:0","primary:kill:2","primary:kill:3","primary:kill:4","skip_style:round_win:0"}))
            failures.Add("CF rapid dispatch, finisher badge or same-frame round routing changed");
        if(failures.Count!=0) throw new Exception(string.Join("; ",failures));
        return "PASS: "+cases+" widget dispatch cases across 23 styles, with and without feedback layers; CF R16 same-frame victory and 212 ms kills.";
    }
}
"@
Add-Type -TypeDefinition $source
[DispatchTest]::Run()
