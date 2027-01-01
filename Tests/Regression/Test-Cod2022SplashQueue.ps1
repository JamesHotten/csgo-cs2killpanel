#Requires -Version 7.0
$ErrorActionPreference='Stop'
$dir=Join-Path $PSScriptRoot '../../Shared/Controls/Animations/Cod2022'
function Part($file,$start,$end) {
    $s=Get-Content -Raw "$dir/Cod2022Animation.$file.cs"
    $i=$s.IndexOf($start)
    $s.Substring($i,$s.IndexOf($end,$i)-$i)
}
$src=@"
using System;
using System.Collections.Generic;
public class SplashTest {
    $(Part Models 'private sealed class Cod2022SplashItem' 'private sealed class Cod2022ScoreFeedItem')
    $(Part Models 'private sealed class Cod2022UpperSplashState' 'private sealed class Cod2022CrosshairHudState')
    $(Part Data 'private const double Cod2022SplashDurationMs' '// Crosshair HitMarker')
    private readonly Cod2022UpperSplashState _cod2022UpperState=new Cod2022UpperSplashState();
    class Cod2022PhraseDef {
        public string IconFile {get;set;}
        public string GetText(bool chinese) => IconFile;
    }
    $(Part State 'private void AdvanceCod2022UpperSplashState' 'private void PushCod2022ScoreFeedLines')
    void Show(double nowMs, string normalizedKind, params string[] names) {
        bool useChinese=true;
        var splashDefs = new List<Cod2022PhraseDef>();
        foreach(string name in names) splashDefs.Add(new Cod2022PhraseDef{IconFile=name});
        $(Part Playback '_cod2022UpperState.Pending.Clear();' 'UpdateCod2022HudFrame();')
    }
    public void Run() {
        var state=_cod2022UpperState;
        for(int i=0;i<30;i++){
            Show(i*100,"kill","hit"+i,"second","third","last"+i);
            if(state.Pending.Count>1 || state.Current.Text!="hit"+i) throw new Exception("Queued behind old kill");
        }
        AdvanceCod2022UpperSplashState(3700);
        if(state.Current.Text!="last29" || state.Pending.Count!=0) throw new Exception("Lost final medal");
        Show(4000,"bomb_defuse","defuse");
        Show(4001,"round_win","win");
        if(state.Current.Text!="defuse") throw new Exception("Win preempted defuse");
        AdvanceCod2022UpperSplashState(4800);
        if(state.Current.Text!="win") throw new Exception("Lost win");
        AdvanceCod2022UpperSplashState(7000);
        if(state.Current!=null || state.Pending.Count!=0) throw new Exception("Stale splash");
    }
}
"@
Add-Type -TypeDefinition $src
[SplashTest]::new().Run()
'PASS: 30 rapid four-medal events, defuse then win, no backlog.'
