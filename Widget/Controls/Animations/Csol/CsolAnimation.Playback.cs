using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using KillConfirmGameBar.Services;
using Microsoft.Graphics.Canvas;
using Windows.Foundation;
using Windows.Storage;

namespace KillConfirmGameBar.Controls
{
    public sealed partial class KillConfirmAnimation
    {
        private Action<int, string> _confirmCsolKill;

        public void PlayCsolKill(int killCount, string specialIconKey)
        {
            // The confirmation can arrive while the first asset is still loading.
            // Change only this play instance, never the shared bitmap cache or clock.
            CsolKillAsset instance = null;
            PlayInternal(async progress =>
            {
                var asset = await LoadCsolKillAssetAsync(killCount, specialIconKey, progress);
                instance = asset.CsolAsset;
                instance.SpecialKey = specialIconKey;
                return asset;
            });
            int token = _playToken;
            _confirmCsolKill = (count, key) =>
            {
                if (token != _playToken || count != killCount) return;
                specialIconKey = key;
                if (instance != null) instance.SpecialKey = key;
            };
        }

        public void ConfirmCsolKill(int count, string key) => _confirmCsolKill?.Invoke(count, key);

        private async Task PreloadCsolAnimationsAsync(IProgress<int> progress)
        {
            progress?.Report(0);
            await LoadCsolKillAssetAsync(1, null, progress);
            progress?.Report(100);
        }

        private static string GetCsolSpecialFileName(string specialKey)
        {
            switch ((specialKey ?? string.Empty).Trim().ToLowerInvariant())
            {
                case "headshot":
                    return "headshot_kill.png";
                case "melee":
                    return "melee_kill.png";
                case "revenge":
                    return "revenge.png";
                case "lastkill":
                    return "lastkill.png";
                case "firstkill":
                    return "firstkill.png";
                case "assist":
                    return "assist.png";
                case "grenade_kill":
                case "grenade":
                    return "grenade_kill.png";
                default:
                    return null;
            }
        }

    }
}
