using System;
using KillConfirmGameBar.Services;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.Web.Http;
using Windows.Data.Json;
using Windows.Storage.Streams;

namespace KillConfirmGameBar.Controls.GameStyles
{
    internal interface IStreakPanel
    {
        event SelectionChangedEventHandler StreakModeSelectionChanged;
        void SelectStreakMode(string value);
        string GetSelectedStreakMode(string fallback);
        void ApplyLanguage(bool chinese);
    }

    internal interface IRewardPanel : IStreakPanel
    {
        event SelectionChangedEventHandler MoneyRewardModeSelectionChanged;
        void SelectMoneyRewardMode(string value, string fallback);
        string GetSelectedMoneyRewardMode(string fallback);
    }

    internal interface IAssistPanel : IRewardPanel
    {
        event RoutedEventHandler AssistAudioToggled;
        void SetAssistAudioEnabled(bool value);
        bool GetAssistAudioEnabled(bool fallback);
    }

    public sealed partial class Battlefield6AdvancedEffectsPanel : IRewardPanel { }
    public sealed partial class CalabiyauAdvancedEffectsPanel : IStreakPanel { }
    public sealed partial class SanguoshaAdvancedEffectsPanel : IStreakPanel { }
    public sealed partial class Titanfall2AdvancedEffectsPanel : IAssistPanel { }
    public sealed partial class WarThunderAdvancedEffectsPanel : IAssistPanel { }
    public sealed partial class Rdr2AdvancedEffectsPanel : IAssistPanel { }
    public sealed partial class Cod2022AdvancedEffectsPanel : IAssistPanel { }
    public sealed partial class LeagueOfLegendsAdvancedEffectsPanel : IAssistPanel { }

    internal static class ExtendedStylePanels
    {
        public static UserControl Create(GameStyleMode style)
        {
            IStreakPanel panel;
            switch (style)
            {
                case GameStyleMode.Battlefield6: panel = new Battlefield6AdvancedEffectsPanel(); break;
                case GameStyleMode.Calabiyau: panel = new CalabiyauAdvancedEffectsPanel(); break;
                case GameStyleMode.Sanguosha: panel = new SanguoshaAdvancedEffectsPanel(); break;
                case GameStyleMode.Titanfall2: panel = new Titanfall2AdvancedEffectsPanel(); break;
                case GameStyleMode.WarThunder: panel = new WarThunderAdvancedEffectsPanel(); break;
                case GameStyleMode.Rdr2: panel = new Rdr2AdvancedEffectsPanel(); break;
                case GameStyleMode.Cod2022: panel = new Cod2022AdvancedEffectsPanel(); break;
                case GameStyleMode.LeagueOfLegends: panel = new LeagueOfLegendsAdvancedEffectsPanel(); break;
                default: throw new ArgumentOutOfRangeException(nameof(style));
            }
            panel.ApplyLanguage(LocalizationManager.Current == UiLanguage.SimplifiedChinese);
            panel.SelectStreakMode(SharedStreakSettingsStore.Load(style));
            panel.StreakModeSelectionChanged += async (sender, args) =>
            {
                if (GameStyleService.Current != style) return;
                string mode = panel.GetSelectedStreakMode(SharedStreakSettingsStore.LifeMode);
                SharedStreakSettingsStore.Save(style, mode);
                await MainPage.TrySyncSharedStreakSettingsAsync(style, mode);
            };
            if (panel is IRewardPanel reward)
            {
                var values = GameSourceSettingsStore.CombatSettings;
                reward.SelectMoneyRewardMode(values["MoneyRewardMode"] as string, "delta");
                reward.MoneyRewardModeSelectionChanged += async (sender, args) =>
                {
                    if (GameStyleService.Current != style) return;
                    string mode = reward.GetSelectedMoneyRewardMode("delta");
                    values["MoneyRewardMode"] = mode;
                    try
                    {
                        var payload = new JsonObject { ["mode"] = JsonValue.CreateStringValue(mode) };
                        using (var client = await LocalServiceAuth.CreateHttpClientAsync())
                        using (var body = new HttpStringContent(payload.Stringify(), UnicodeEncoding.Utf8, "application/json"))
                        using (var response = await client.PostAsync(LocalServiceEndpoints.Build("/money/mode"), body))
                            response.EnsureSuccessStatusCode();
                    }
                    catch (Exception ex) { App.Log("Money mode sync: " + ex.Message); }
                };
            }
            if (panel is IAssistPanel assist)
            {
                assist.SetAssistAudioEnabled(AssistAudioSettingsStore.Load(style));
                assist.AssistAudioToggled += async (sender, args) =>
                {
                    if (GameStyleService.Current != style) return;
                    AssistAudioSettingsStore.Save(style, assist.GetAssistAudioEnabled(false));
                    await MainPage.TrySyncSharedStreakSettingsAsync(style, SharedStreakSettingsStore.Load(style));
                };
            }
            if (panel is SanguoshaAdvancedEffectsPanel sgs)
            {
                sgs.RefreshSettings();
                sgs.PrioritySettingsChanged += async (sender, args) =>
                {
                    SanguoshaGameplaySettingsStore.Save(sgs.GetPrioritySettings());
                    await MainPage.TrySyncSharedStreakSettingsAsync(style, SharedStreakSettingsStore.Load(style));
                };
            }
            return (UserControl)panel;
        }
    }
}
