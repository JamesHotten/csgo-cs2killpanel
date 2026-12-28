#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$base = Join-Path $PSScriptRoot '../../Widget/Controls/Animations/Battlefield5'
function Part($file,$from,$to) {
    $s = Get-Content -Raw (Join-Path $base $file)
    $a = $s.IndexOf($from)
    $b = $s.IndexOf($to,$a)
    if ($a -lt 0 -or $b -lt 0) { throw $from }
    $s.Substring($a,$b-$a)
}
# Use the widget's queue and text logic with controllable bitmap completion.
$code = @'
using System;
using System.Threading.Tasks;
using System.Collections.Generic;
using CanvasBitmap=System.Object;
public class OrderProbe {
    const int BattlefieldKillTypeAssist=2, BattlefieldKillTypeHeadshot=1;
    const int FrameSequenceFps=60;
    int _battlefield5Generation=0;
    System.Diagnostics.Stopwatch _playbackClock=new System.Diagnostics.Stopwatch();
    List<TaskCompletionSource<object>> loads=new List<TaskCompletionSource<object>>();
    Task<object> LoadBattlefieldIconAsync(string s,string f){
        var t=new TaskCompletionSource<object>();loads.Add(t);return t.Task;
    }
    int ResolveBattlefieldKillType(bool h,bool k,bool a)=>a?2:0;
    string GetBattlefieldIconFileName(string s,bool h,bool a,bool k)=>"";
    string ResolveBattlefieldWeaponName(string s)=>s;
    void StartBattlefield5Scrolling(){}
    void AddBattlefield5Icon(Battlefield5ScrollIcon item,double now)=>AddBattlefield5TextEvent(item,now);
    void AddBattlefieldMoneyReward(string style,int amount,int round,int epoch,double now){}
    string FormatBattlefield5Money(int m)=>m.ToString();
    string BuildBattlefield5FeedText(Battlefield5ScrollIcon item,string money)=>item.PlayerName;
    string BuildBattlefield5BonusText(Battlefield5ScrollIcon item,string money)=>item.EventKind+":"+money;
    void Send(string kind,int n)=>QueueBattlefield5ScrollingKill(n,false,false,false,"P"+n,"AK",n*100,kind,1,0);
    public static void Run(){
        foreach(var result in new[]{"round_win","round_loss"}){
            var p=new OrderProbe();
            var state=p._battlefield5ScrollState;
            p.Send("kill",4);p.Send("kill",5);p.Send(result,0);
            p.loads[1].SetResult(new object());
            p.ProcessBattlefield5PendingIcons(10);
            if(state.BonusItems.Count!=0)throw new Exception("Overtook cold icon");
            p.loads[0].SetResult(new object());
            foreach(int time in new[]{20,120,220,320})p.ProcessBattlefield5PendingIcons(time);
            if(state.BonusItems.Count!=3 || state.BonusItems[0].Text!="kill:400" ||
               state.BonusItems[1].Text!="kill:500" || state.BonusItems[2].Text!=result+":0" ||
               state.KillFeedItem.Text!="P5") throw new Exception("Wrong order or lost name");
            state.Clear();
            p.Send("kill",1);p.Send(result,0);
            p.ProcessBattlefield5PendingIcons(501);
            p.ProcessBattlefield5PendingIcons(601);
            p.loads[2].SetResult(new object());
            p.ProcessBattlefield5PendingIcons(701);
            if(state.BonusItems.Count!=2 || state.BonusItems[0].Text!="kill:100" ||
               state.BonusItems[1].Text!=result+":0")throw new Exception("Late bitmap replay");
        }
    }
'@
$code += Part 'Battlefield5Animation.Data.cs' 'private const double Battlefield5AnimationSeconds' 'private bool _isBattlefield5ScrollingActive'
$code += Part 'Battlefield5Animation.Playback.cs' 'private async void QueueBattlefield5ScrollingKill' 'private void StartBattlefield5Scrolling'
$code += Part 'Battlefield5Animation.State.cs' 'private void ProcessBattlefield5PendingIcons' 'private void AddBattlefield5Icon'
$code += Part 'Battlefield5Animation.TextOverlay.cs' 'private void AddBattlefield5TextEvent' 'private static string BuildBattlefield5FeedText'
$code += Part '../Shared/Battlefield/BattlefieldAnimation.Events.cs' 'private static string NormalizeBattlefieldEventKind' 'private static string GetObjectiveBonusLabel'
$models = Get-Content -Raw "$base/Battlefield5Animation.Models.cs"
$code += $models.Substring($models.IndexOf('private sealed class Battlefield5ScrollState'))
Add-Type -TypeDefinition $code.Substring(0,$code.LastIndexOf('}')) -WarningAction SilentlyContinue -IgnoreWarnings
[OrderProbe]::Run()
'PASS: BF5 ordered kills before win/loss, retained name, no late replay.'
