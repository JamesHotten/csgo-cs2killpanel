#Requires -Version 7.0
# Load the actual widget selector/sync methods. Model only the UWP controls,
# disk catalogue and HTTP transport. Never open a package or a local endpoint.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$packs = Join-Path $root 'Widget/Pages/KillConfirmWidget/Packs'
function Members($suffix, $names) {
    $code = Get-Content -Raw -LiteralPath (Join-Path $packs "KillConfirmWidgetPage.$suffix.cs")
    foreach ($name in $names) {
        $method = [regex]::Match($code, '(?ms)^        private [^\r\n]+\b' + $name + '\([^)]*\).*?^        \}')
        if (!$method.Success) { throw "Missing method $name" }
        $method.Value
    }
}
$members = @(
    Members 'PackSelectors' @('InitializePackSelectorsAsync','PopulateVoicePackSelectorAsync','PopulateIconPackSelectorAsync')
    Members 'PackSettings' @('LoadIconPackSetting','SelectIconPack','GetSelectedIconPack')
    Members 'PackSettings.Persistence' @('IsPackSettingValidForStyle','SavePackSettingForStyle','GetPackSettingKey')
    Members 'PackSettings.Battlefield' 'NormalizeBattlefieldVoicePackAlias'
    Members 'PackSettings.Crossfire' 'NormalizeCrossfireVoicePackAlias'
    Members 'PackSettings.Voice' @('LoadVoicePackSetting','SyncSelectedVoicePackAsync','GetSelectedVoicePackPreset','GetEffectiveSelectedVoicePackPreset','SelectVoicePackPreset','NormalizeVoicePackPreset','ApplyVoicePackResponse')
)
$styles = @(
    foreach($file in 'GameStyleService.cs','GameStyleService.PackMappings.cs'){
        (Get-Content -Raw (Join-Path $root "Widget/Services/Styling/$file")).Replace('using Windows.Storage;', '')
    }
    $sgs = Get-Content -Raw (Join-Path $root 'Shared/Services/Styling/GameStyleService.Sanguosha.cs')
    'namespace KillConfirmGameBar.Services { internal static partial class GameStyleService {'
    [regex]::Match($sgs,'(?ms)^        public const string SanguoshaPackKey.*?^        }').Value
    '}}'
    (Get-Content -Raw (Join-Path $root 'Common/CalabiyauPacks.cs')) -replace '(?m)^using [^;]+;', ''
)
$source = @'
#pragma warning disable 0414,0649,0169
using System;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Collections.Generic;
using KillConfirmGameBar.Services;
public class KillEvent { public bool IsCombatEvent, IsAssist; public int KillCount; public string EventKind; }
sealed class ApplicationDataContainer { public Dictionary<string,object> Values = new Dictionary<string,object>{{"GameStyleMode","crossfire"}}; }
static class ApplicationData { public static class Current { public static ApplicationDataContainer LocalSettings = new ApplicationDataContainer(); } }
static class ValorantPackService { public const string DefaultKey = "valorant_default"; }
static class ValorantPackSyncSettingsStore { public static bool Load() => true; }
static class PackLibraryNavigation { public const string AddMoreTag = "add"; }
class VoicePackItem { public string Key, FolderPath, DisplayName; public bool IsBuiltIn = true, IsVisibleInWidget = true; }
class IconPackItem : VoicePackItem {}
class ComboBoxItem { public object Tag; }
class Selector {
    public List<ComboBoxItem> Items = new List<ComboBoxItem>();
    public ComboBoxItem SelectedItem;
    public int SelectedIndex { set { SelectedItem = Items[value]; } }
}
static class PackTestSectionView { public static Selector VoicePackSelector = new Selector(), IconPackSelector = new Selector(); }
static class PackCatalogService {
    public static readonly List<VoicePackItem> Voices = new List<VoicePackItem>();
    public static readonly List<IconPackItem> Icons = new List<IconPackItem>();
    public static bool IsImportedVoicePackKey(string key) => key.StartsWith("custom_");
    public static Task<List<VoicePackItem>> GetAllVoicePacksAsync() => Task.FromResult(Voices);
    public static Task<List<IconPackItem>> GetAllIconPacksAsync() => Task.FromResult(Icons);
    public static Task<VoicePackItem> GetVoicePackAsync(string key) => Task.FromResult(Voices.FirstOrDefault(p => p.Key == key));
    public static Task<IconPackItem> GetIconPackAsync(string key) => Task.FromResult(Icons.FirstOrDefault(p => p.Key == key));
}
class JsonObject : Dictionary<string,string> {
    public string Stringify() => this["preset"];
    public static JsonObject Parse(string text) => new JsonObject {["preset"]=text};
    public string GetNamedString(string key,string fallback) => this[key];
}
static class JsonValue { public static string CreateStringValue(string text) => text; }
enum UnicodeEncoding { Utf8 }
class HttpStringContent : IDisposable {
    public string Text;
    public HttpStringContent(string text,UnicodeEncoding encoding,string media) { Text=text; }
    public Task<string> ReadAsStringAsync() => Task.FromResult(Text);
    public void Dispose() {}
}
class HttpResponseMessage : IDisposable {
    public bool IsSuccessStatusCode = true;
    public int StatusCode = 200;
    public HttpStringContent Content;
    public void Dispose() {}
}
class LocalServiceAuth : IDisposable {
    public static Task<LocalServiceAuth> CreateHttpClientAsync() => Task.FromResult(new LocalServiceAuth());
    public static string LastPreset;
    public static TaskCompletionSource<bool> FirstRequest;
    public async Task<HttpResponseMessage> PostAsync(string url,HttpStringContent content){
        var first = FirstRequest;
        FirstRequest = null;
        if(first != null) await first.Task;
        LastPreset=content.Text;
        return new HttpResponseMessage { Content=content };
    }
    public void Dispose(){}
}
static class App { public static void Log(string text) {throw new Exception(text);} }
static class DagoujiaoSettingsStore { public static Task SyncActiveVoicePackAudioAsync(string key)=>Task.CompletedTask; }
public class PackSwitchChecks {
    const string VoicePackSettingKey="voice", IconPackSettingKey="icon", SoundPackUri="local";
    readonly SemaphoreSlim _packSelectorInitializationLock = new SemaphoreSlim(1,1), _voiceSyncLock = new SemaphoreSlim(1,1);
    int _voiceSyncRevision;
    bool _suppressVoicePackEvents, _suppressIconPackEvents, _packSelectorsInitialized, _shutdownRequested;
    bool _isPageActive=true;
    static void WritePackSelectionFile(string key, GameStyleMode style,string value){}
    static string LoadPackSettingForStyle(string key,GameStyleMode style,string fallback) =>
        ApplicationData.Current.LocalSettings.Values.TryGetValue(GetPackSettingKey(key,style),out var val)
        && IsPackSettingValidForStyle(val as string,style) ? (string)val : fallback;
    TaskCompletionSource<bool> cover;
    async Task<ComboBoxItem> CreateVoicePackComboBoxItemAsync(VoicePackItem item){
        if(cover!=null) await cover.Task;
        return new ComboBoxItem{Tag=item.Key};
    }
    Task<ComboBoxItem> CreateIconPackComboBoxItemAsync(IconPackItem item) => Task.FromResult(new ComboBoxItem{Tag=item.Key});
    ComboBoxItem CreatePackComboBoxItem(string name,string key,string uri) => new ComboBoxItem{Tag=key};
    ComboBoxItem CreateAddMorePackItem(bool voice) => new ComboBoxItem{Tag=PackLibraryNavigation.AddMoreTag};
    string GetFallbackVoicePackDisplayName(string key)=>key;
    string GetFallbackIconPackDisplayName(string key)=>key;
    string GetVoicePackIconUri(string key)=>key;
    string GetIconPackIconUri(string key)=>key;
    string GetValorantEffectiveSelectedVoicePackPreset() => GameStyleService.Current == GameStyleMode.Valorant ? GetSelectedVoicePackPreset() : null;
    bool TryApplyValorantVoicePackLoadOverride(ref string key)=>false;
    bool TryApplyValorantVoicePackResponse(ref string key)=>false;
    string lastPair;
    void TrySyncValorantIconPackForVoiceSelection(string key){lastPair=key;}
    void TryApplyValorantLoadedIconPack(string key){}
    void LoadEliteEffectSetting(){} void LoadKillFxSetting(){} void LoadWeaponBadgeSetting(){}
    void LoadMainAnimationStyleSetting(){} void ApplyGameStyleUi(){}
    string AppliedIcon;
    void ConfigureAnimationIconPack(string key){AppliedIcon=key;}
    Task ApplyCustomPackOverlaySupportAsync(string key)=>Task.CompletedTask;
    Task WarmStartupAnimationCacheAsync(int n)=>Task.CompletedTask;
    void UpdateEliteEffectSelectorState(){} void UpdateKillFxSelectorState(){} void UpdateWeaponBadgeSelectorState(){}
    // METHODS
    public static void Run() => new PackSwitchChecks().CheckAsync().GetAwaiter().GetResult();
    async Task CheckAsync() {
        var styles = Enum.GetValues<GameStyleMode>();
        foreach(var style in styles) {
            var voice=GameStyleService.DefaultVoicePackKey(style);
            var icon=GameStyleService.DefaultIconPackKey(style);
            if(!IsPackSettingValidForStyle(voice,style) || !IsPackSettingValidForStyle(icon,style))
                throw new Exception("Mismatched default: "+style+" "+voice+" "+icon);
            PackCatalogService.Voices.Add(new VoicePackItem{Key=voice});
            PackCatalogService.Icons.Add(new IconPackItem{Key=icon});
        }
        const string saved="valorant_rgx";
        var target=GameStyleMode.Valorant;
        PackCatalogService.Voices.Add(new VoicePackItem{Key=saved});
        PackCatalogService.Icons.Add(new IconPackItem{Key="valorant_rgx_legacy"});
        SavePackSettingForStyle("voice",target,saved);
        SavePackSettingForStyle("icon",target,"valorant_rgx_legacy");
        var errors = new List<string>();
        GameStyleService.Current = GameStyleMode.Crossfire;
        cover=new TaskCompletionSource<bool>();
        var loading=InitializePackSelectorsAsync();
        if(loading.IsCompleted) throw new Exception("Did not suspend on the old cover");
        GameStyleService.Current=target;
        var next=InitializePackSelectorsAsync();
        cover.SetResult(true);
        await Task.WhenAll(loading,next);
        if(GetSelectedVoicePackPreset()!=saved || AppliedIcon!="valorant_rgx_legacy" ||
            LoadPackSettingForStyle("voice",target,"")!=saved) errors.Add("old cover overwrote new style");
        var first=LocalServiceAuth.FirstRequest=new TaskCompletionSource<bool>();
        var old=SyncSelectedVoicePackAsync();
        if(old.IsCompleted || LocalServiceAuth.FirstRequest!=null) throw new Exception("Did not suspend the first post");
        GameStyleService.Current=GameStyleMode.Csol;
        await InitializePackSelectorsAsync();
        var latest=SyncSelectedVoicePackAsync();
        first.SetResult(true);
        await Task.WhenAll(old, latest);
        if(LocalServiceAuth.LastPreset!="csol4") errors.Add("old request changed active service audio");
        SavePackSettingForStyle("voice",target,"valorant_unavailable");
        lastPair=null;
        GameStyleService.Current=target;
        await InitializePackSelectorsAsync();
        await SyncSelectedVoicePackAsync();
        if(LoadPackSettingForStyle("voice",target,"")!="valorant_unavailable") errors.Add("missing pack lost saved preference");
        if(lastPair!=null || LocalServiceAuth.LastPreset!=ValorantPackService.DefaultKey)
            errors.Add("missing pack fallback changed pairing or failed to play default");
        PackCatalogService.Voices.Add(new VoicePackItem{Key="valorant_unavailable"});
        await InitializePackSelectorsAsync();
        await SyncSelectedVoicePackAsync();
        if(lastPair!="valorant_unavailable" || LocalServiceAuth.LastPreset!=lastPair)
            errors.Add("restored pack not reselected");
        SavePackSettingForStyle("voice",target,"crossfire_swat_gr");
        if(LoadPackSettingForStyle("voice",target,"")!="valorant_unavailable") errors.Add("foreign preset saved");
        foreach(var style in styles) {
            GameStyleService.Current=style;
            await InitializePackSelectorsAsync();
            await SyncSelectedVoicePackAsync();
            if(!IsPackSettingValidForStyle(AppliedIcon,style) || !IsPackSettingValidForStyle(LocalServiceAuth.LastPreset,style))
                errors.Add(style+" mismatched audio or icon");
        }
        if(errors.Count!=0) throw new Exception(string.Join("; ",errors));
    }
}
'@
Add-Type -TypeDefinition (($source.Replace('// METHODS', ($members -join [Environment]::NewLine))) + [Environment]::NewLine + ($styles -join [Environment]::NewLine))
[PackSwitchChecks]::Run()
'PASS: selector initialization, delayed POSTs, missing pack recovery and 23 style mappings.'
