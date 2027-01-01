#requires -Version 7.2
# Sample production CF tick / first-draw decisions with a controllable clock.
# Does not simulate a Win2D device, actual window visibility or presentation.
$ErrorActionPreference='Stop'
$core=Join-Path $PSScriptRoot '../../Widget/Controls/Animations/Core'
function Section([string]$name,[string]$anchor){
    $body=Get-Content -Raw -LiteralPath "$core/KillConfirmAnimation.$name.cs"
    $index=$body.IndexOf($anchor)
    if($index -lt 0){throw "Missing $anchor"}
    $end=$body.IndexOf(([char]10+'        }'),$index)
    if($end -lt 0){throw "Bad section: $anchor"}
    $body.Substring($index,$end-$index+10)
}
$source=Get-Content -Raw -LiteralPath "$core/CrossfireStyle2Motion.cs"
$source+=@'
namespace KillConfirmGameBar.Controls {
public class CfProbe {
    class Clock {
        public TimeSpan Elapsed;
        public bool IsRunning=true;
        public void Stop(){IsRunning=false;}
        public void Restart(){Elapsed=TimeSpan.Zero;IsRunning=true;}
    }
    class KillEvent {}
    class CanvasDrawingSession {}
    class Metadata { public int Frames=77,Fps=60; }
    class Canvas { public int Requests; public void Invalidate(){Requests++;} }
    enum Visibility {Visible,Collapsed}
    Visibility visible;
    Clock _playbackClock=new Clock(), _timer=new Clock();
    Canvas SpriteCanvas=new Canvas();
    Metadata _currentMetadata=new Metadata();
    KillEvent _pendingCodeDraw=new KillEvent();
    int _mainAnimationStyle,_currentFrame;
    object _currentCodeAsset=new object(), _currentValorantAsset=null,_currentBattlefieldAsset=null,_currentCsolAsset=null;
    double _targetPlaybackFps=60;
    const int FrameSequenceFps=60;
    const double TargetPlaybackFrames=77;
    bool _rapidCodeEntry=false;
    const string CodeLayer="main";
    static class R17WidgetTrace {
        public static string Result;
        public static void Record(string key,KillEvent e){Result+=key;}
    }
    void DrawCode2KillFrame(CanvasDrawingSession s,int n){}
    void DrawCrossfireStyle2(CanvasDrawingSession s,double ms){}
'@
$source+=Section 'Playback' 'private void FinishCodeDraw('
$source+=Section 'Layout' 'private void ShowFrame('
$source+=Section 'Render' 'private void DrawCodeFrame('
$source+='void Tick(){'+(Section 'Render' 'if (_currentMetadata == null || (_currentCodeAsset == null' ).Replace('Visibility = Visibility.Collapsed','visible = Visibility.Collapsed')
$source+=@'
    public static string Run(int style,int fps,int drawMs){
        var p=new CfProbe{_mainAnimationStyle=style,_targetPlaybackFps=fps};
        R17WidgetTrace.Result="";
        p.ShowFrame(0);
        for(int t=0;t<5000 && p._timer.IsRunning;t++){
            if(t>0 && t%17==0)p.Tick();
            if(t==drawMs && p._timer.IsRunning)p.DrawCodeFrame(new CanvasDrawingSession());
            p._playbackClock.Elapsed+=TimeSpan.FromMilliseconds(1);
        }
        if(p._timer.IsRunning || p.visible!=Visibility.Collapsed || p.SpriteCanvas.Requests<2)
            throw new Exception("Tick path incomplete");
        return R17WidgetTrace.Result;
    }
}
}
'@
Add-Type -TypeDefinition $source
$cases=0
foreach($style in 1,2){
    foreach($fps in 30,60){
        foreach($ms in -1,0,20,300,900,2700){
            $result=[KillConfirmGameBar.Controls.CfProbe]::Run($style,$fps,$ms)
            $expected=if($ms -lt 0 -or $ms -eq 2700 -or ($ms -eq 0 -and $style -eq 2)){'cf_expired_main'}else{'cf_draw_main'}
            if($result -ne $expected){throw "Style $style FPS $fps callback $ms : $result"}
            $cases++
        }
    }
}
"Passed $cases CF tick/first-frame cases (no GPU)."
