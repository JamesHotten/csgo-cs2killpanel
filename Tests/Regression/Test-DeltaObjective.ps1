# Exercise the production feed/alpha/first-draw code with a fake text surface.
$ErrorActionPreference = 'Stop'
$folder = Join-Path $PSScriptRoot '../../Widget/Controls/Animations/DeltaForce'
function Part($file, $start) {
    $src=Get-Content -Raw -LiteralPath "$folder/DeltaForceAnimation.$file.cs"
    $i=$src.IndexOf($start,[StringComparison]::Ordinal)
    if($i -lt 0){throw "Missing $start"}
    if($file -eq 'Data'){return $src.Substring($i,$src.LastIndexOf('    }')-$i)}
    $j=$src.IndexOf(([char]10+'        }'),$i)
    if($j -lt 0){throw "Method not terminated: $start"}
    return $src.Substring($i,$j-$i+10)
}
$methods=@(
    Part Data 'private const double DeltaForceFrameWidth'
    Part Playback 'private void QueueDeltaForceFeedEvent'
    Part Playback 'internal void ShowDeltaForceTeamBonus'
    Part State 'private void ProcessPendingDeltaForceFeed'
    Part Drawing 'private static double ResolveDeltaForceFeedAlpha'
    Part Render 'private void DrawDeltaForceFeed'
)
$probe=@'
using System;
using System.Collections.Generic;
using System.Drawing;
#pragma warning disable 0169 // Other HUD state isn't involved in this test.
public class KillConfirmAnimation {
    class CanvasBitmap {} class CanvasTextFormat {} class CanvasDrawingSession {}
    class Surface { public Action AfterNextDraw; public void Invalidate(){} }
    class Clock { public TimeSpan Elapsed => TimeSpan.FromMilliseconds(6700); }
    Clock _playbackClock=new Clock();
    void PrepareDeltaForceHudPlayback(){}
    int teamPaid;
    void AddBattlefieldMoneyReward(string style,int amount,int round,int epoch,double now){
        if(style!="deltaforce" || round!=3 || epoch!=5) throw new Exception("Wrong reward scope");
        teamPaid+=amount;
    }
    Surface SpriteCanvas=new Surface();
    static double Clamp01(double x)=>Math.Max(0,Math.Min(1,x));
    static double EaseOutCubic(double x)=>1-Math.Pow(1-x,3);
    static double Lerp(double a,double b,double x)=>a+(b-a)*x;
    static double MeasureBattlefieldTextWidth(string s,CanvasTextFormat f)=>s.Length;
    static string FormatBattlefieldMoney(int n)=>n.ToString();
    List<string> labels=new List<string>();
    void DrawDeltaForceText(CanvasDrawingSession s,string label,double x,double y,double size,Color color,CanvasTextFormat f){
        labels.Add(label);
    }
    public void Check(bool delayed) {
        int bomb=0,win=0;
        QueueDeltaForceFeedEvent("defuse",300,0,()=>bomb++);
        QueueDeltaForceFeedEvent("win",3750,0,()=>win++);
        foreach(var now in new[]{0,20,100,120,200,800}){
            ProcessPendingDeltaForceFeed(now);
            if(delayed && now<120) continue;
            foreach(var item in _deltaForceHudState.FeedItems) item.UpdateReward(now);
            labels.Clear();
            DrawDeltaForceFeed(null,null,now);
            SpriteCanvas.AfterNextDraw?.Invoke();
            SpriteCanvas.AfterNextDraw=null;
            if(bomb!=(now>0?1:0)||win!=(now>100?1:0)) throw new Exception("Missing, early or duplicate draw: "+now);
        }
        foreach(var label in new[]{"defuse"," +300","win"," +3750"})
            if(!labels.Contains(label)) throw new Exception("Missing text: "+label);
        int bonus=0;
        SpriteCanvas.AfterNextDraw=()=>bonus++;
        ShowDeltaForceTeamBonus("team",50,3,5);
        foreach(var now in new[]{6700,6900,7200,7500}){
            ProcessPendingDeltaForceFeed(now);
            foreach(var item in _deltaForceHudState.FeedItems) item.UpdateReward(now);
            labels.Clear();
            DrawDeltaForceFeed(null,null,now);
            SpriteCanvas.AfterNextDraw?.Invoke();
            SpriteCanvas.AfterNextDraw=null;
        }
        if(teamPaid!=50 || bonus!=1 || win!=1 || bomb!=1 || !labels.Contains("team") || !labels.Contains(" +50"))
            throw new Exception("Expected one text-only team correction: "+string.Join(",",labels));
    }
'@
Add-Type -TypeDefinition ($probe + ($methods -join [Environment]::NewLine) + '}') -WarningAction SilentlyContinue
foreach ($late in $true,$false){[KillConfirmAnimation]::new().Check($late)}
'PASS: simultaneous defuse and victory, distinct text, immediate and delayed first draws, one team correction.'
