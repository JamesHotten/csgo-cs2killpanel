#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$widget = Join-Path $PSScriptRoot '../../Widget'
$page = Get-Content -Raw -LiteralPath "$widget/Pages/KillConfirmWidget/KillConfirmWidgetPage.xaml.cs"
$animation = Get-Content -Raw -LiteralPath "$widget/Pages/KillConfirmWidget/Animation/KillConfirmWidgetPage.Animation.cs"
$models = Get-Content -Raw -LiteralPath "$widget/Services/Runtime/KillEventModels.cs"
$styles = Get-Content -Raw -LiteralPath "$widget/Services/Styling/GameStyleService.cs"
$settings = Get-Content -Raw -LiteralPath "$widget/Services/Settings/General/KillFeedbackVisibilitySettingsStore.cs"
$overlay = [regex]::Match($page, '(?ms)^        private Storyboard _wallshotFade;.*?^        \}').Value
$wallshot = [regex]::Match($animation, '(?ms)^        private static bool IsWallshotKill\(.*?^        \}').Value
$lower = [regex]::Match($animation, '(?s)KillFeedbackVisibilitySettingsValues visibility =\s*KillFeedbackVisibilitySettingsStore.Load\(style\);.*?(?=switch \(GameStyleService.Current\))').Value
$mark = [regex]::Match($animation, '(?ms)^        private void PlayAuxiliaryKillMarkIfEnabled\(.*?^        \}').Value
$markModes = [regex]::Match($styles, '(?ms)^        public static bool IsAuxiliaryKillMarkStyle\(.*?public static bool IsBattlefieldKillMarkStyle\(.*?^        \}').Value
if (!$overlay -or !$wallshot -or !$mark -or !$markModes -or !$lower.Contains('UpdateWallshotBadge(') -or
    [regex]::Matches($animation, 'UpdateWallshotBadge\(').Count -ne 1) { throw 'Expected one shared wallshot overlay route.' }

# Compile the widget's actual guard and storyboard sequence with in-memory XAML endpoints.
$source = @"
using System;
using System.Collections.Generic;
using KillConfirmGameBar.Services;
$([regex]::Match($styles, '(?s)internal enum GameStyleMode\s*\{[^}]+\}').Value)
$([regex]::Match($settings, '(?ms)^    internal sealed class KillFeedbackVisibilitySettingsValues.*?^    \}').Value)
$($models.Substring($models.IndexOf('namespace ')))
public sealed class WallshotProbe
{
    static class R17WidgetTrace { public static void Record(string stage, KillEvent e) {} }
    enum UiLanguage { SimplifiedChinese, English }
    enum FillBehavior { Stop }
    static class LocalizationManager { public static UiLanguage Current = UiLanguage.SimplifiedChinese; }
    static class WallshotSettingsStore { public static bool Enabled = true, BadgeEnabled = true; }
    static class WallshotText { public static string Text { get; set; } }
    static class GameStyleService {
        public static GameStyleMode Current;
        $markModes
    }
    static class KillFeedbackVisibilitySettingsStore {
        public static KillFeedbackVisibilitySettingsValues Settings;
        public static KillFeedbackVisibilitySettingsValues Load(GameStyleMode style) => Settings;
    }
    enum KillFeedbackLayer { Lower, Crosshair }
    class AnimationProbe {
        public void TraceLowerSurface(KillEvent value) { }
        public int Marks;
        public void PlayModernWarfare2019KillMarkOnly(bool headshot) { Marks++; }
        public void PlayCalabiyauCrosshairKill(ulong time) { Marks++; }
    }
    readonly AnimationProbe LowerFeedbackAnimation = new AnimationProbe();
    readonly AnimationProbe CrosshairFeedbackAnimation = new AnimationProbe();
    void ConfigureFeedbackAppearance(AnimationProbe a, KillFeedbackVisibilitySettingsValues v, KillFeedbackLayer layer) {}
    readonly object WallshotBadge = new object();
    class LinearDoubleKeyFrame { public TimeSpan KeyTime; public double Value; }
    class DoubleAnimationUsingKeyFrames {
        public FillBehavior FillBehavior;
        public List<LinearDoubleKeyFrame> KeyFrames = new List<LinearDoubleKeyFrame>();
    }
    class Storyboard {
        public static int Active, Started;
        public List<DoubleAnimationUsingKeyFrames> Children = new List<DoubleAnimationUsingKeyFrames>();
        public static void SetTarget(DoubleAnimationUsingKeyFrames a, object target) { }
        public static void SetTargetProperty(DoubleAnimationUsingKeyFrames a, string key) {
            if (key != "Opacity") throw new Exception("Unexpected property " + key);
        }
        bool playing;
        public void Stop() { if (playing) Active--; playing = false; }
        public void Begin() { Started++; Active++; playing = true; }
    }
    $wallshot
    $overlay
    $mark
    void RouteLower(GameStyleMode style, KillEvent killEvent) {
        $lower
    }

    int cases;
    void Check(GameStyleMode style, KillEvent killEvent, bool show, bool lower = true,
               double opacity = 100, string label = "穿墙", bool crosshair = false) {
        GameStyleService.Current = style;
        KillFeedbackVisibilitySettingsStore.Settings = new KillFeedbackVisibilitySettingsValues {
            LowerEnabled = lower, LowerOpacityPercent = opacity, CrosshairEnabled = crosshair
        };
        int before = Storyboard.Started;
        int marks = CrosshairFeedbackAnimation.Marks;
        RouteLower(style, killEvent);
        if (!lower && CrosshairFeedbackAnimation.Marks - marks != (crosshair ? 1 : 0))
            throw new Exception(style + ": lower toggle affected crosshair");
        int expected = show ? 1 : 0;
        if (Storyboard.Active != expected || Storyboard.Started - before != expected)
            throw new Exception(style + ": unexpected overlay, case " + cases + ", lower=" + lower + ", kind=" + killEvent?.EventKind);
        if (show) {
            var frames = _wallshotFade.Children[0].KeyFrames;
            if (WallshotText.Text != label || frames[0].Value != opacity/100 || frames[1].Value != opacity/100
                || frames[2].Value != 0 || frames[2].KeyTime.TotalMilliseconds != 950)
                throw new Exception(style + ": label, opacity or fade incorrect");
        }
        cases++;
    }
    public static int Run() {
        var p = new WallshotProbe();
        var hit = new KillEvent { KillCount = 1, EventChannel = "combat", EventKind = "kill", IsWallshot = true };
        foreach (GameStyleMode style in Enum.GetValues(typeof(GameStyleMode))) {
            if (style != GameStyleMode.Valorant && style != GameStyleMode.Csol) {
                p.Check(style, hit, false);
                continue;
            }
            p.Check(style, hit, true);
            p.Check(style, hit, false, lower:false, crosshair:true);
            p.Check(style, hit, false, lower:false);
            hit.IsHeadshot = true;
            p.Check(style, hit, true, opacity:35, label:"穿墙爆头");
            LocalizationManager.Current = UiLanguage.English;
            p.Check(style, hit, true, opacity:35, label:"WALLBANG · HS");
            hit.IsHeadshot = false;
            p.Check(style, hit, true, label:"WALLBANG");
            LocalizationManager.Current = UiLanguage.SimplifiedChinese;
            WallshotSettingsStore.BadgeEnabled = false;
            p.Check(style, hit, false);
            WallshotSettingsStore.BadgeEnabled = true;
            WallshotSettingsStore.Enabled = false;
            p.Check(style, hit, false);
            WallshotSettingsStore.Enabled = true;
            p.Check(style, hit, true);
            hit.IsKnifeKill = true; p.Check(style, hit, false); hit.IsKnifeKill = false;
            hit.IsGrenadeKill = true; p.Check(style, hit, false); hit.IsGrenadeKill = false;
            hit.IsAssist = true; p.Check(style, hit, false); hit.IsAssist = false;
            hit.IsWallshot = false; p.Check(style, hit, false); hit.IsWallshot = true;
            hit.KillCount = 0; p.Check(style, hit, false); hit.KillCount = 1;
            hit.Source = "lol"; p.Check(style, hit, false); hit.Source = "csgo_legacy";
            hit.EventChannel = "economy"; p.Check(style, hit, false);
            hit.EventChannel = "observation"; p.Check(style, hit, false);
            hit.EventChannel = "combat";
            foreach (var kind in new[]{"bomb_plant","bomb_defuse","assist","round_win","player_death","kill_confirmation"}) {
                hit.EventKind = kind;
                p.Check(style, hit, false);
            }
            hit.EventKind = null; p.Check(style, hit, true);
            hit.EventKind = "kill";
            p.Check(style, null, false);
        }
        return p.cases;
    }
}
"@
Add-Type -TypeDefinition $source
"PASS: $([WallshotProbe]::Run()) wallshot layer, event, language, opacity and fade checks."
