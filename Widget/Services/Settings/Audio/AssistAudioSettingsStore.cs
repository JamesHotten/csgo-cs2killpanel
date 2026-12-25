using Windows.Storage;

namespace KillConfirmGameBar.Services
{
    internal static class AssistAudioSettingsStore
    {
        private const string CrossfireSettingKey = "CrossfireAssistAudioEnabled";
        private const string ValorantSettingKey = "ValorantAssistAudioEnabled";
        private const string OverwatchSettingKey = "OverwatchAssistAudioEnabled";
        private const string ModernWarfare2019SettingKey = "ModernWarfare2019AssistAudioEnabled";

        public static bool IsSupported(GameStyleMode style)
        {
            if (GameStyleService.IsExtendedStyle(style)) return style != GameStyleMode.Calabiyau
                && style != GameStyleMode.Sanguosha && style != GameStyleMode.Battlefield6;
            return style == GameStyleMode.Valorant
                || style == GameStyleMode.Overwatch
                || style == GameStyleMode.ModernWarfare2019;
        }

        public static bool Load(GameStyleMode style)
        {
            string key = GetSettingKey(style);
            if (key == null)
            {
                return false;
            }

            object value = ApplicationData.Current.LocalSettings.Values[key];
            if (value is bool boolValue)
            {
                return boolValue;
            }

            return value is string text && bool.TryParse(text, out bool parsed) && parsed;
        }

        public static void Save(GameStyleMode style, bool enabled)
        {
            string key = GetSettingKey(style);
            if (key != null)
            {
                ApplicationData.Current.LocalSettings.Values[key] = enabled;
            }
        }

        private static string GetSettingKey(GameStyleMode style)
        {
            if (GameStyleService.IsExtendedStyle(style)) return style + "AssistAudioEnabled";
            switch (style)
            {
                case GameStyleMode.Crossfire:
                    return CrossfireSettingKey;
                case GameStyleMode.Valorant:
                    return ValorantSettingKey;
                case GameStyleMode.Overwatch:
                    return OverwatchSettingKey;
                case GameStyleMode.ModernWarfare2019:
                    return ModernWarfare2019SettingKey;
                default:
                    return null;
            }
        }
    }
}
