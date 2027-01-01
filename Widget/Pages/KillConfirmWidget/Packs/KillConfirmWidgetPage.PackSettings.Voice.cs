using System;
using System.Threading;
using System.Threading.Tasks;
using KillConfirmGameBar.Services;
using Windows.Data.Json;
using Windows.Storage;
using Windows.Storage.Streams;
using Windows.UI.Xaml.Controls;
using Windows.Web.Http;

namespace KillConfirmGameBar
{
    public sealed partial class KillConfirmWidgetPage
    {
        private readonly SemaphoreSlim _voiceSyncLock = new SemaphoreSlim(1, 1);
        private int _voiceSyncRevision;

        private bool LoadVoicePackSetting()
        {
            GameStyleMode style = GameStyleService.Current;
            string preset = LoadPackSettingForStyle(
                VoicePackSettingKey,
                style,
                GameStyleService.DefaultVoicePackKey(style));

            if (!TryApplyValorantVoicePackLoadOverride(ref preset)
                && GameStyleService.GetStyleForPackKey(preset) != style)
            {
                preset = GameStyleService.DefaultVoicePackKey(style);
            }

            preset = NormalizeVoicePackPreset(preset);
            SelectVoicePackPreset(preset);
            // A temporarily missing pack can fall back for playback, but not
            // replace the saved preference. Mirror only an actual match.
            if (!string.Equals(preset, GetSelectedVoicePackPreset(), StringComparison.OrdinalIgnoreCase))
                return false;
            SavePackSettingForStyle(VoicePackSettingKey, style, preset);
            return true;
        }

        private async Task SyncSelectedVoicePackAsync()
        {
            // The service changes preset on POST, not when the UI gets its reply.
            // Serialize sends, and drop superseded work before entering the service.
            int revision = ++_voiceSyncRevision;
            await _voiceSyncLock.WaitAsync();
            try
            {
                if (revision != _voiceSyncRevision || !_isPageActive || _shutdownRequested) return;
                GameStyleMode requestStyle = GameStyleService.Current;
                string preset = GetEffectiveSelectedVoicePackPreset();
                if (string.IsNullOrWhiteSpace(preset))
                {
                    return;
                }

                VoicePackItem selectedPack = await PackCatalogService.GetVoicePackAsync(preset);
                var request = new JsonObject
                {
                    ["preset"] = JsonValue.CreateStringValue(preset)
                };
                if (selectedPack != null
                    && !selectedPack.IsBuiltIn
                    && !string.IsNullOrWhiteSpace(selectedPack.FolderPath))
                {
                    request["custom_path"] = JsonValue.CreateStringValue(selectedPack.FolderPath);
                    request["display_name"] = JsonValue.CreateStringValue(selectedPack.DisplayName ?? preset);
                }

                using (var client = await LocalServiceAuth.CreateHttpClientAsync())
                using (var content = new HttpStringContent(
                    request.Stringify(),
                    UnicodeEncoding.Utf8,
                    "application/json"))
                {
                    if (revision != _voiceSyncRevision || !_isPageActive || _shutdownRequested
                        || requestStyle != GameStyleService.Current
                        || !string.Equals(preset, GetEffectiveSelectedVoicePackPreset(), StringComparison.OrdinalIgnoreCase))
                        return;
                    using (HttpResponseMessage response = await client.PostAsync(SoundPackUri, content))
                    {
                        if (!response.IsSuccessStatusCode)
                        {
                            App.Log("Voice pack sync failed: HTTP " + (int)response.StatusCode);
                            return;
                        }
                        string responseText = await response.Content.ReadAsStringAsync();
                        if (revision != _voiceSyncRevision || !_isPageActive || _shutdownRequested
                            || requestStyle != GameStyleService.Current) return;
                        ApplyVoicePackResponse(responseText, requestStyle, preset);
                        if (requestStyle == GameStyleMode.Dagoujiao)
                            await DagoujiaoSettingsStore.SyncActiveVoicePackAudioAsync(preset);
                    }
                }
            }
            catch (Exception ex)
            {
                App.Log("Voice pack sync failed without changing SVC health: " + ex);
            }
            finally
            {
                _voiceSyncLock.Release();
            }
        }

        private string GetSelectedVoicePackPreset()
        {
            GameStyleMode style = GameStyleService.Current;
            if (PackTestSectionView.VoicePackSelector.SelectedItem is ComboBoxItem item
                && item.Tag is string tag
                && tag != PackLibraryNavigation.AddMoreTag
                && IsPackSettingValidForStyle(tag, style))
            {
                return tag;
            }

            return LoadPackSettingForStyle(
                VoicePackSettingKey,
                style,
                GameStyleService.DefaultVoicePackKey(style));
        }

        private string GetEffectiveSelectedVoicePackPreset()
        {
            string valorantPreset = GetValorantEffectiveSelectedVoicePackPreset();
            if (!string.IsNullOrWhiteSpace(valorantPreset))
            {
                return valorantPreset;
            }

            string selectedPreset = GetSelectedVoicePackPreset();
            return GameStyleService.GetStyleForPackKey(selectedPreset) == GameStyleService.Current
                ? selectedPreset
                : GameStyleService.DefaultVoicePackKey(GameStyleService.Current);
        }

        private void SelectVoicePackPreset(string preset)
        {
            preset = NormalizeVoicePackPreset(preset);
            bool previousSuppression = _suppressVoicePackEvents;
            _suppressVoicePackEvents = true;
            try
            {
                foreach (object option in PackTestSectionView.VoicePackSelector.Items)
                {
                    if (option is ComboBoxItem item
                        && item.Tag is string tag
                        && string.Equals(tag, preset, StringComparison.OrdinalIgnoreCase))
                    {
                        PackTestSectionView.VoicePackSelector.SelectedItem = item;
                        return;
                    }
                }

                PackTestSectionView.VoicePackSelector.SelectedIndex = 0;
            }
            finally
            {
                _suppressVoicePackEvents = previousSuppression;
            }
        }

        private void ApplyVoicePackResponse(string responseText, GameStyleMode requestStyle, string requestedPreset)
        {
            try
            {
                if (GameStyleService.Current != requestStyle)
                {
                    return;
                }

                string currentSavedPreset = NormalizeVoicePackPreset(LoadPackSettingForStyle(
                    VoicePackSettingKey,
                    requestStyle,
                    GameStyleService.DefaultVoicePackKey(requestStyle)));
                if (!string.Equals(
                        currentSavedPreset,
                        NormalizeVoicePackPreset(requestedPreset),
                        StringComparison.OrdinalIgnoreCase))
                {
                    return;
                }

                JsonObject json = JsonObject.Parse(responseText);
                string preset = NormalizeVoicePackPreset(json.GetNamedString("preset", GetSelectedVoicePackPreset()));
                if (!TryApplyValorantVoicePackResponse(ref preset)
                    && GameStyleService.GetStyleForPackKey(preset) != requestStyle)
                {
                    preset = GameStyleService.DefaultVoicePackKey(requestStyle);
                }

                SavePackSettingForStyle(VoicePackSettingKey, requestStyle, preset);
                SelectVoicePackPreset(preset);
            }
            catch (Exception)
            {
            }
        }

        private static string NormalizeVoicePackPreset(string preset)
        {
            if (string.IsNullOrWhiteSpace(preset))
            {
                return "crossfire_swat_gr";
            }

            if (PackCatalogService.IsImportedVoicePackKey(preset))
            {
                return preset;
            }

            string normalized = NormalizeBattlefieldVoicePackAlias(preset);
            if (!string.IsNullOrWhiteSpace(normalized))
            {
                return normalized;
            }

            normalized = NormalizeCrossfireVoicePackAlias(preset);
            return string.IsNullOrWhiteSpace(normalized) ? preset : normalized;
        }
    }
}
