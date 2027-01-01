#requires -Version 7.2
# Compile the real writer against a memory-only fake LocalState and clock ticket.
$ErrorActionPreference = 'Stop'
$runtime=Join-Path $PSScriptRoot '../../Widget/Services/Runtime'
$trace=Get-Content -Raw -LiteralPath "$runtime/R17WidgetTrace.cs"
$models=(Get-Content -Raw -LiteralPath "$runtime/KillEventModels.cs") -replace '(?s)^.*?namespace ', 'namespace '
$stub=@'
namespace Windows.Storage {
    static class ApplicationData {
        public static class Current {
            public static class LocalFolder { public const string Path="Mock"; }
        }
    }
}
namespace KillConfirmGameBar.Services {
    static class File {
        internal static string marker;
        internal static string text="";
        internal static string path="";
        public static bool Exists(string p) => true;
        public static string ReadAllText(string p) => marker;
        public static void AppendAllText(string p, string batch) { text+=batch; path=p; }
    }
    class FileInfo {
        public static long size;
        public FileInfo(string p){}
        public long Length => size;
    }
    public class TraceProbe {
        public static string Run() {
            var type=typeof(R17WidgetTrace);
            var flags=System.Reflection.BindingFlags.NonPublic|System.Reflection.BindingFlags.Static;
            var running=type.GetField("running", flags);
            var until=type.GetField("inactiveUntil", flags);
            var pending=type.GetField("Pending", flags).GetValue(null);
            void Flush(){
                if (!System.Threading.SpinWait.SpinUntil(() => {
                    lock(pending) return !(bool)running.GetValue(null);
                }, 5000)) throw new Exception("writer did not flush");
                until.SetValue(null,0L);
            }
            var now=DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var e=new KillEvent { SteamId="PrivateId", PlayerName="PrivateName", TargetName="PrivateVictim",
                PublishedUnixMs=(ulong)now, EventKind="kill", KillCount=5, IsLastKill=true, IsGrenadeKill=true };
            foreach(var ticket in new[]{"0","invalid",(now-1800001).ToString(),(now+90000).ToString()}){
                File.marker=ticket;
                R17WidgetTrace.Record("receive",e);
                Flush();
            }
            File.marker=now.ToString();
            FileInfo.size=2*1024*1024;
            R17WidgetTrace.Record("overflow",e);
            Flush();
            FileInfo.size=0;
            e.SteamId="test";
            R17WidgetTrace.Record("preview",e);
            e.SteamId="PrivateId";
            e.EventKind="PrivateKind";
            R17WidgetTrace.Record("invalid",e);
            e.EventKind="kill";
            R17WidgetTrace.Record("bad/path",e);
            foreach(var stage in new[]{"receive","dispatch","primary","cf_start_main","cf_draw_main"})
                R17WidgetTrace.Record(stage,e);
            Flush();
            File.marker="0";
            R17WidgetTrace.Record("after_stop",e);
            Flush();
            if(!File.path.EndsWith("widget-"+now+".jsonl") || File.text.Contains("Private"))
                throw new Exception("wrong session or privacy leak");
            return File.text;
        }
    }
}
'@
Add-Type -TypeDefinition ($trace + [Environment]::NewLine + $models + [Environment]::NewLine + $stub)
$rows=@([KillConfirmGameBar.Services.TraceProbe]::Run().Trim().Split([char]10) | ConvertFrom-Json)
if (($rows.stage -join ',') -ne 'receive,dispatch,primary,cf_start_main,cf_draw_main' -or
    @($rows | Where-Object { $_.count -ne 5 -or $_.last -ne 1 -or $_.grenade -ne 1 -or $_.knife -ne 0 -or $_.kind -ne 'kill' }).Count) {
    throw 'unexpected trace stages or flags'
}
Write-Host 'Widget trace passed: 5 stages, consent, expiry, stop, preview exclusion, size and privacy.'
