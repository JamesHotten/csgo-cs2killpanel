using System;
using System.IO;
using System.Threading.Tasks;
using System.Linq;
using KillConfirmGameBar.Services;
using Microsoft.Graphics.Canvas;
using Windows.Storage;
using Windows.UI;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.Security.Cryptography;
using Windows.Security.Cryptography.Core;

namespace KillConfirmGameBar.Controls
{
    public sealed partial class KillConfirmAnimation
    {
        internal static async void CheckRenders()
        {
            string path = Path.Combine(ApplicationData.Current.LocalFolder.Path, "checks.tsv");
            File.WriteAllText(path, "START\n");
            try
            {
                var status = new TextBlock { Text = "KillConfirm · Win2D rendering checks" };
                Window.Current.Content = status;
                Window.Current.Activate();
                var diagnostics = new StatusDetailsView();
                if (diagnostics.BotHealth == null || diagnostics.LegacyHealth == null || diagnostics.AudioHealth == null)
                    throw new Exception("Missing status fields");
                foreach (GameStyleMode style in Enum.GetValues(typeof(GameStyleMode)))
                {
                    bool extended = GameStyleService.IsExtendedStyle(style);
                    if (GameStyleService.SupportsPackEditor(style, true) == extended ||
                        GameStyleService.SupportsPackEditor(style, false) != (!extended && style != GameStyleMode.Pubg && style != GameStyleMode.Battlefield4))
                        throw new Exception("Incorrect pack capability: " + style);
                }
                File.AppendAllText(path, "PASS status and pack capabilities\n");
                var control = new KillConfirmAnimation();
                var slow = new TaskCompletionSource<CanvasBitmap>();
                var oldTier = new ValorantNativeTier { Frame = "slow", Nodes = new ValorantNativeNode[0] };
                var newTier = new ValorantNativeTier { Nodes = new ValorantNativeNode[0] };
                var native = new ValorantNativeAnimation { Tiers = new[] { oldTier, newTier } };
                var textures = new ValorantTextureSet { NativeAnimation = native };
                var first = PrepareValorantNativeTierAsync(textures, 1, _ => slow.Task);
                await PrepareValorantNativeTierAsync(textures, 2);
                slow.SetException(new IOException("late tier failure"));
                try { await first; throw new Exception("stale tier accepted"); }
                catch (OperationCanceledException) { }
                if (native.ActiveTier != newTier) throw new Exception("newer tier lost");
                native.Dispose();
                File.AppendAllText(path, "PASS stale tier cancellation\n");
                var sha = HashAlgorithmProvider.OpenAlgorithm(HashAlgorithmNames.Sha256);
                using (var target = new CanvasRenderTarget(CanvasDevice.GetSharedDevice(), 607, 436, 96))
                foreach (var pack in ValorantPackService.All.Concat(ValorantPackService.All.Take(1)))
                {
                    status.Text = pack.Key;
                    try
                    {
                        bool forceLegacy = pack.Key == ValorantPackService.DefaultKey && File.ReadAllText(path).Contains(pack.Key);
                        var hash = sha.CreateHash();
                        int frames = 0;
                        foreach (int count in new[] { 1, 2, 3, 4, 5, 6 })
                        foreach (bool head in new[] { false, true })
                        {
                            var asset = await control.LoadValorantKillAssetAsync(pack.Key, count, head);
                            control._currentValorantAsset = asset.ValorantAsset;
                            control._currentValorantAsset.SpinDirection = 1;
                            int duration = forceLegacy ? LegacyValorantFrameCount : asset.Metadata.Frames;
                            frames += duration;
                            foreach (int frame in new[] { 6, 30, 90, 129, 150, 220, 360 })
                            {
                                if (frame >= duration) continue;
                                using (var ds = target.CreateDrawingSession())
                                {
                                    ds.Clear(Colors.Transparent);
                                    if (forceLegacy) control.DrawLegacyValorantKillFrame(ds, frame, asset.ValorantAsset);
                                    else control.DrawValorantKillFrame(ds, frame);
                                }
                                byte[] pixels = target.GetPixelBytes();
                                if (frame == 30 && !pixels.Any(b => b != 0)) throw new Exception("empty frame");
                                hash.Append(CryptographicBuffer.CreateFromByteArray(pixels));
                            }
                        }
                        File.AppendAllText(path, pack.Key + (forceLegacy ? "_legacy_test" : "") + "\t" + frames + "\t" +
                            CryptographicBuffer.EncodeToHexString(hash.GetValueAndReset()) + "\n");
                    }
                    catch (Exception ex) { File.AppendAllText(path, "FAIL " + pack.Key + " " + ex + "\n"); }
                }
                foreach (GameStyleMode style in Enum.GetValues(typeof(GameStyleMode)))
                {
                    if (!GameStyleService.IsExtendedStyle(style)) continue;
                    try
                    {
                        control.ReleaseAnimationResourcesForPackChange();
                        GameStyleService.Current = style;
                        status.Text = style.ToString();
                        GameStyles.ExtendedStylePanels.Create(style);
                        ConfigureIconPack(GameStyleService.DefaultIconPackKey(style));
                        await control.PreloadCurrentPackAnimationsAsync(null);
                        var ev = new KillEvent { EventKind = "kill", KillCount = 2, IsHeadshot = true,
                            EventChannel = "combat", PlayMainAnimation = true, TargetName = "Target",
                            PlayerName = "Player", WeaponName = "ak47", MoneyReward = 300 };
                        switch (style)
                        {
                            case GameStyleMode.Battlefield6: control.PlayBattlefield6Kill(2,true,false,false,false,"Target","ak47",300,"kill",1,1); break;
                            case GameStyleMode.Calabiyau: control.PlayCalabiyauKill(2,true); break;
                            case GameStyleMode.Sanguosha: control.PlaySanguoshaKill(ev); break;
                            case GameStyleMode.Titanfall2: control.PlayTitanfall2LowerBanner(2,true,false,false,false,false,false,false,"Target","ak47",300,"kill"); break;
                            case GameStyleMode.WarThunder: control.PlayWarThunderLowerTactical(CreateWarThunderPayload(ev,"Target")); break;
                            case GameStyleMode.Rdr2: control.PlayRdr2LowerHonorBar(2,true,false,false,false,false,false,false,"Target","ak47","kill"); break;
                            case GameStyleMode.Cod2022: control.PlayCod2022LowerBanner(2,true,false,false,false,false,false,false,"Target","ak47","kill"); break;
                            case GameStyleMode.LeagueOfLegends: control.PlayLeagueOfLegendsUpperBanner(ev); break;
                        }
                        await Task.Delay(380);
                        using (var sample = new CanvasRenderTarget(CanvasDevice.GetSharedDevice(), 1920, 1080, 96))
                        {
                            using (var ds = sample.CreateDrawingSession())
                            {
                                ds.Clear(Colors.Transparent);
                                control.DrawCurrentAnimationFrame(ds);
                            }
                            if (!sample.GetPixelBytes().Any(b => b != 0)) throw new Exception("Blank feedback");
                        }
                        File.AppendAllText(path, "READY " + style + "\n");
                    }
                    catch (Exception ex) { File.AppendAllText(path, "FAIL " + style + " " + ex + "\n"); }
                }
            }
            catch (Exception ex) { File.AppendAllText(path, "FAIL " + ex + "\n"); }
            File.AppendAllText(path, "END\n");
            Application.Current.Exit();
        }
    }
}
