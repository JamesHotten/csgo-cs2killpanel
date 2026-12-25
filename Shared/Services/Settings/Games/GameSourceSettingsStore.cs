using System;
using Windows.Storage;

namespace KillConfirmGameBar.Services
{
    internal static class GameSourceSettingsStore
    {
        internal static Windows.Foundation.Collections.IPropertySet CombatSettings =>
            ApplicationData.Current.LocalSettings.Values;
    }

    internal static class LolEventAdapter
    {
        public static bool IsLolObjectiveLabel(string label)
        {
            if (string.IsNullOrWhiteSpace(label)) return false;
            string trimmed = label.Trim();
            return trimmed.StartsWith("摧毁", StringComparison.Ordinal)
                || trimmed.StartsWith("首塔", StringComparison.Ordinal)
                || trimmed.StartsWith("击杀", StringComparison.Ordinal)
                || trimmed.StartsWith("抢下", StringComparison.Ordinal)
                || trimmed.StartsWith("团灭", StringComparison.Ordinal)
                || trimmed.StartsWith("对局", StringComparison.Ordinal);
        }
    }
}
