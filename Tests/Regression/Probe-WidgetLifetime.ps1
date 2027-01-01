#requires -Version 7.2
# Reproduce page lifetimes without attaching to an active widget or sending real events.
$ErrorActionPreference='Stop'
$pages=Join-Path $PSScriptRoot '../../Widget/Pages/KillConfirmWidget'
function ExtractMethod([string]$file,[string]$name){
    $src=Get-Content -Raw -LiteralPath (Join-Path $pages $file)
    $method=[regex]::Match($src,"(?ms)^        (?:private|internal) (?:static )?(?:void|Task) $name\(.*?^        \}")
    if(!$method.Success){throw "Method not found: $name"}
    return $method.Value
}
$methods=@(
    ExtractMethod 'KillConfirmWidgetPage.xaml.cs' 'OnWidgetPageUnloaded'
    ExtractMethod 'KillConfirmWidgetPage.xaml.cs' 'DetachWidgetRuntime'
    ExtractMethod 'KillConfirmWidgetPage.xaml.cs' 'TryDetach'
    ExtractMethod 'Runtime/KillConfirmWidgetPage.Service.cs' 'StartKillEventClient'
    ExtractMethod 'Runtime/KillConfirmWidgetPage.Service.Lifecycle.cs' 'StopKillEventClient'
    ExtractMethod 'Runtime/KillConfirmWidgetPage.Service.Lifecycle.cs' 'ShutdownCompanionAsync'
    ExtractMethod 'Interaction/KillConfirmWidgetPage.Input.cs' 'OnKillReceived'
) -join [Environment]::NewLine
$probe=@'
using System;
using System.Collections.Generic;
using System.Threading.Tasks;
public class PageProbe {
    Task _shutdownTask;
    int unregisterCount;
    Task RequestServiceShutdownAsync() {
        if(System.Threading.SynchronizationContext.Current != null)
            throw new Exception("Lease release captured the UI dispatcher");
        System.Threading.Interlocked.Increment(ref unregisterCount);
        return Task.CompletedTask;
    }
    int _animationPreloadToken,detached;
    class Animation {
        public int calls;
        public void DetachWidgetCanvas(){ calls++; }
    }
    Animation DanmakuOverlayControl=new Animation(), LowerFeedbackAnimation=new Animation(), LowerBadgeAnimation=new Animation(),
        CrosshairFeedbackAnimation=new Animation(), UpperFeedbackAnimation=new Animation();
    static class App { public static void LogCrash(string message) {} }
    void StopAutoCloseGameExitMonitoring(){throw new ObjectDisposedException("timer");}
    void DetachHostEvents(){ detached++; }
    class Signal { public int Stops; public void Stop() { Stops++; } }
    Signal _teamBonusFade=new Signal();
    class KillEvent {}
    class RoutedEventArgs {}
    static class GameStyleService { public static Action Changed; }
    static class PackCatalogService { public static Action CatalogChanged; }
    static class GsiGameVersionSettingsStore { public static Action VersionChanged; }
    class KillEventClient {
        public static List<KillEventClient> Open=new List<KillEventClient>();
        public KillEventClient(object dispatcher){}
        public long OpenedMs;
        public Action<object,KillEvent> KillReceived;
        public Action ConnectionStateChanged,ConnectionFailure,EventsDropped;
        public void Start(){ Open.Add(this); }
        public void Dispose(){ Open.Remove(this); }
        public static void Publish(){
            var e=new KillEvent();
            foreach(var c in Open.ToArray()) c.KillReceived?.Invoke(c,e);
        }
    }
    Signal _wallshotFade=new Signal(), _controlPanelStateTimer=new Signal(), _statusHintTimer=new Signal();
    object Dispatcher=new object();
    KillEventClient _eventClient;
    long _openingMs=123;
    static KillEventClient _activeWidgetClient;
    bool _isPageActive=true;
    bool _shutdownRequested=false;
    int deliveries;
    void HandleKillEvent(KillEvent e) { deliveries++; }
    void OnGameStyleServiceChanged(){}
    void OnPackCatalogChanged(){}
    void OnGsiGameVersionChanged(){}
    void OnConnectionStateChanged(){}
    void OnServiceConnectionFailure(){}
    void OnEventsDropped(){}
    public static int[] Simulate(int scenario){
        KillEventClient.Open.Clear();
        var first=new PageProbe();
        first.StartKillEventClient();
        first.StartKillEventClient();
        var second=new PageProbe();
        if(scenario==4){
            second.StartKillEventClient();
            first.StopKillEventClient();
            if(_activeWidgetClient!=second._eventClient) throw new Exception("Late close took new lease");
        } else if(scenario==5){
            second.StartKillEventClient();
        } else if(scenario!=0){
            // Closing before the first bonus must also be safe.
            if(scenario==2) first._teamBonusFade=null;
            if(scenario==3) first.DetachWidgetRuntime();
            first.OnWidgetPageUnloaded(null,null);
            first.DetachWidgetRuntime();
            var lease=first.ShutdownCompanionAsync();
            if(!ReferenceEquals(lease,first.ShutdownCompanionAsync()) ||
                !lease.Wait(3000) || first.unregisterCount != 1)
                throw new Exception("Duplicate shutdown during close/suspend");
            if(first.detached != 1 || first._animationPreloadToken != 1 || first.DanmakuOverlayControl.calls != 1 ||
               first.LowerFeedbackAnimation.calls != 1 || first.LowerBadgeAnimation.calls != 1 ||
               first.UpperFeedbackAnimation.calls != 1 || first.CrosshairFeedbackAnimation.calls != 1)
                throw new Exception("Shutdown must detach each layer exactly once");
            if(first._isPageActive) throw new Exception("Unexpected lifecycle");
            if((scenario!=2 && first._teamBonusFade.Stops!=1) || second._teamBonusFade.Stops!=0)
                throw new Exception("Team bonus must stop once on the closing page only");
            first.StartKillEventClient();
            first.OnKillReceived(null,new KillEvent());
            if(scenario==2) first.StopKillEventClient();
            second.StartKillEventClient();
        }
        KillEventClient.Publish();
        var result=new[]{KillEventClient.Open.Count,first.deliveries,second.deliveries};
        first.StopKillEventClient();
        second.StopKillEventClient();
        if(KillEventClient.Open.Count!=0) throw new Exception("Stop did not detach clients");
        return result;
    }
'@
Add-Type -TypeDefinition ($probe+[Environment]::NewLine+$methods+[Environment]::NewLine+'}')
$cases='same page twice','unload then reopen','unload, stop then reopen','close before unload, suspend and reopen'
$cases+='replacement before old close','concurrent restore'
foreach($i in 0..5){
    $r=[PageProbe]::Simulate($i)
    [pscustomobject]@{case=$cases[$i];clients=$r[0];first=$r[1];second=$r[2]}
    if(($i -eq 0 -and "$r" -ne '1 1 0') -or ($i -gt 0 -and "$r" -ne '1 0 1')){throw 'Stale client or lost event'}
}

# Compile the actual app callbacks against a host that can omit CloseRequested.
# No Game Bar window, network call, or companion process is involved.
$appSrc=Get-Content -Raw -LiteralPath (Join-Path $pages '../../App.xaml.cs')
$viewFields=[regex]::Matches($appSrc,'(?m)^        \[ThreadStatic\] private static \w+ _\w+;')
if($viewFields.Count -ne 6){throw 'Expected six view-local lifecycle fields'}
$callbacks=foreach($methodName in 'ConfigureWindowCloseHandling','OnWindowCloseRequested','OnCurrentWindowClosed','OnSuspending'){
    $match=[regex]::Match($appSrc,"(?ms)^        private (?:async )?void $methodName\(.*?^        \}")
    if(!$match.Success){throw "Missing app callback: $methodName"}
    $match.Value
}
$hostProbe=@'
using System;
using System.Threading;
using System.Threading.Tasks;
public class HostProbe {
    class CoreWindowEventArgs {}
    class Window {
        [ThreadStatic] public static Window Current;
        public Action<object,CoreWindowEventArgs> Closed;
    }
    class XboxGameBarWidget {}
    class SystemNavigationManagerPreview {
        public static SystemNavigationManagerPreview GetForCurrentView() { return new SystemNavigationManagerPreview(); }
        public Action<object,SystemNavigationCloseRequestedPreviewEventArgs> CloseRequested;
    }
    class Gate {
        public TaskCompletionSource<bool> done = new TaskCompletionSource<bool>();
        public void Complete() { done.SetResult(true); }
        public Gate GetDeferral() { return this; }
        public void Check() { if(!done.Task.Wait(2500)) throw new Exception("Deferral stuck"); }
    }
    class SystemNavigationCloseRequestedPreviewEventArgs : Gate { public bool Handled {get;set;} }
    class SuspendingEventArgs { public Gate SuspendingOperation = new Gate(); }
    static class Services { public static class CloseBehaviorSettingsStore {
        public static bool KeepRunningAfterSettingsClose => true;
    }}
    class Application {
        public static Application Current => new Application();
        public void Exit() { throw new Exception("Unexpected full exit"); }
    }
    class KillConfirmWidgetPage {
        public static int releases;
        public static bool HasWidgetClient { get; set; }
        public bool detached;
        public void DetachWidgetRuntime() { detached=true; }
        public static Task RequestServiceShutdownAsync() {
            Interlocked.Increment(ref releases);
            return Task.CompletedTask;
        }
        public Task ShutdownCompanionAsync() { return RequestServiceShutdownAsync(); }
    }
    void Activate() {
        Window.Current = new Window();
        ConfigureWindowCloseHandling(true);
        _gameBarWidget = new XboxGameBarWidget();
        _widgetPage = new KillConfirmWidgetPage();
        _closingWidget = null;
    }
    void Log(string s){throw new Exception(s);}
    void WriteLog(string s){}
    void LogCrash(string s){throw new Exception(s);}
    Task<bool> RequestFullExitAsync(){throw new Exception("Unexpected full exit");}
    Task ShutdownCompanionFromCurrentFrameAsync(){throw new Exception("Unexpected frame access");}
    public static void Run(bool preview) {
        var app = new HostProbe();
        app.Activate();
        var page = _widgetPage;
        var owner = _lifetimeWindow;
        var sdk = _gameBarWidget;
        var manager = _systemNavigationPreview;
        Exception failure = null;
        var thread = new Thread(() => {
            try {
                if(_lifetimeWindow!=null || _systemNavigationPreview!=null || _widgetPage!=null || _gameBarWidget!=null)
                    throw new Exception("View leaked between UI threads");
                Window.Current = new Window();
                app.ConfigureWindowCloseHandling(false);
                app.Activate();
                app.OnCurrentWindowClosed(Window.Current,null);
            } catch(Exception ex) { failure=ex; }
        });
        thread.Start();
        if(!thread.Join(3000) || failure!=null || _lifetimeWindow!=owner || _widgetPage!=page ||
           _systemNavigationPreview!=manager || _gameBarWidget!=sdk || page.detached ||
           owner.Closed==null || manager.CloseRequested==null)
            throw new Exception("Cross-thread restore disturbed original view",failure);
        KillConfirmWidgetPage.releases = 0;
        if(preview){
            var args = new SystemNavigationCloseRequestedPreviewEventArgs();
            app.OnWindowCloseRequested(new SystemNavigationManagerPreview(),args);
            if(page.detached) throw new Exception("Stale preview detached new widget");
            app.OnWindowCloseRequested(_systemNavigationPreview,args);
            args.Check();
            if(args.Handled || !page.detached || KillConfirmWidgetPage.releases!=1)
                throw new Exception("Preview close did not defer and release exactly once");
        }
        var window=_lifetimeWindow;
        var oldPreview=_systemNavigationPreview;
        app.OnCurrentWindowClosed(new Window(),null);
        if(_widgetPage!=page) throw new Exception("Stale window detached current view");
        app.OnCurrentWindowClosed(window,null);
        app.OnCurrentWindowClosed(window,null);
        if(window.Closed!=null || oldPreview.CloseRequested!=null)
            throw new Exception("Window subscriptions retained");
        if(_widgetPage!=null || _gameBarWidget!=null || !page.detached ||
            KillConfirmWidgetPage.releases!=(preview?1:0))
            throw new Exception("Closed retained a page or started a new request");
        KillConfirmWidgetPage.HasWidgetClient=true;
        var stale = new SuspendingEventArgs();
        app.OnSuspending(null,stale);
        stale.SuspendingOperation.Check();
        if(KillConfirmWidgetPage.releases!=(preview?1:0)) throw new Exception("Stale view released active client");
        KillConfirmWidgetPage.HasWidgetClient=false;
        var suspension = new SuspendingEventArgs();
        app.OnSuspending(null,suspension);
        suspension.SuspendingOperation.Check();
        if(KillConfirmWidgetPage.releases!=1) throw new Exception("Missing or duplicate lease release");
        var last=new HostProbe();
        last.Activate();
        var lastPage=_widgetPage;
        var single=new SuspendingEventArgs();
        last.OnSuspending(null,single);
        single.SuspendingOperation.Check();
        if(!lastPage.detached || _widgetPage!=null || _gameBarWidget!=null || KillConfirmWidgetPage.releases!=2)
            throw new Exception("Last-window suspend without Closed");
        last.OnCurrentWindowClosed(_lifetimeWindow,null);
        if(KillConfirmWidgetPage.releases!=2) throw new Exception("Late close duplicated suspension");
    }
'@
Add-Type -TypeDefinition ((@($hostProbe) + $viewFields.Value + $callbacks + @('}')) -join [Environment]::NewLine)
[HostProbe]::Run($false)
[HostProbe]::Run($true)
Write-Output 'Game Bar cross-thread restore, close/suspend order: direct and deferred passed'

# Exercise the production surface scheduler without a GPU or any UWP activation.
$surface = Get-Content -Raw "$PSScriptRoot/../../Widget/Controls/Animations/Core/WidgetSurface.cs"
$surface = $surface.Substring($surface.IndexOf('namespace KillConfirmGameBar.Controls'))
$stubs = @'
using System;
using System.Collections.Generic;
namespace KillConfirmGameBar.Controls {
class App {
    internal object ActiveGameBarWidget = new object();
    internal static int errors;
    internal static void LogCrash(string reason) { errors++; }
}
static class Application { internal static App Current = new App(); }
class RoutedEventArgs {}
class SizeChangedEventArgs {}
class Root { internal double RasterizationScale = 1.5; }
class Grid {
    internal double Width = double.NaN, Height = double.NaN, ActualWidth = 400, ActualHeight = 300;
    internal bool IsLoaded;
    internal Root XamlRoot = new Root();
    internal List<object> Children = new List<object>();
    internal Action<object,RoutedEventArgs> Loaded, Unloaded;
    internal Action<object,SizeChangedEventArgs> SizeChanged;
}
class CanvasDrawEventArgs { internal CanvasDrawingSession DrawingSession = new CanvasDrawingSession(); }
class CanvasControl {
    internal object ClearColor;
    internal Action<CanvasControl,CanvasDrawEventArgs> Draw;
    internal void Invalidate() { Draw?.Invoke(this,new CanvasDrawEventArgs()); }
    internal void RemoveFromVisualTree() {}
}
class CanvasDrawingSession : IDisposable { public void Dispose(){} }
class Image { internal object Source, Stretch; internal bool IsHitTestVisible; }
static class Stretch { internal const int Fill=1; }
static class CompositionTarget { internal static Action<object,object> Rendering; }
static class Colors { internal const int Transparent = 0; }
class CanvasDevice { internal static CanvasDevice GetSharedDevice() => new CanvasDevice(); }
class CanvasImageSource {
    internal static int count;
    internal CanvasImageSource(CanvasDevice device,float w,float h,float dpi){
        if(dpi!=144 || w<=0 || h<=0) throw new Exception("Incorrect surface geometry");
        count++;
    }
    internal CanvasDrawingSession CreateDrawingSession(int clear) => new CanvasDrawingSession();
}
public static class SurfaceProbe {
    public static void Run(){
        int draws=0;
        var host=new Grid();
        var s=new WidgetSurface(host,_=>draws++);
        int commits=0;
        s.AfterNextDraw=()=>commits++;
        s.Invalidate();
        if(CompositionTarget.Rendering!=null || !(host.Children[0] is Image)) throw new Exception("Widget host");
        host.IsLoaded=true;
        host.Loaded(host,null);
        s.Invalidate();
        CompositionTarget.Rendering(null,null);
        if(draws!=1 || CompositionTarget.Rendering!=null || App.errors!=0) throw new Exception("First draw coalescing");
        s.Invalidate();
        CompositionTarget.Rendering(null,null);
        if(CanvasImageSource.count!=1 || draws!=2 || commits!=1) throw new Exception("Surface not reused");
        s.Width=800;
        host.SizeChanged(host,null);
        CompositionTarget.Rendering(null,null);
        if(CanvasImageSource.count!=2 || draws!=3) throw new Exception("Resize");
        s.Invalidate();
        host.Unloaded(host,null);
        if(CompositionTarget.Rendering!=null) throw new Exception("Unloaded callback");
        host.Loaded(host,null);
        CompositionTarget.Rendering(null,null);
        s.Invalidate();
        s.Detach();
        s.Detach();
        s.Invalidate();
        if(draws!=4 || CompositionTarget.Rendering!=null || host.Loaded!=null || host.SizeChanged!=null ||
            host.Unloaded!=null || ((Image)host.Children[0]).Source!=null) throw new Exception("Close while pending");
        Application.Current.ActiveGameBarWidget=null;
        var preview=new WidgetSurface(new Grid(),_=>draws++);
        preview.Invalidate();
        preview.Detach();
        if(draws!=5 || App.errors!=0) throw new Exception("Preview");
    }
}
}
'@
Add-Type -TypeDefinition ($stubs + [Environment]::NewLine + $surface)
[KillConfirmGameBar.Controls.SurfaceProbe]::Run()
Write-Output 'Widget surface: first draw, reuse, resize, reload, close and preview passed'
