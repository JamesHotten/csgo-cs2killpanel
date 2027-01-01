using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Threading.Tasks;
using Windows.Storage;

namespace KillConfirmGameBar.Services
{
    // Diagnostic sidecar only. Snapshot scalar flags, never player/pack names
    // or the event itself. All file system access stays off the render thread.
    internal static class R17WidgetTrace
    {
        private static readonly Queue<string> Pending = new Queue<string>();
        private static bool running;
        private static long inactiveUntil;

        internal static void Record(string stage, KillEvent e)
        {
            if (e == null || e.IsFromLol || e.PublishedUnixMs == 0 || e.SteamId == "test") return;
            long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            lock (Pending)
            {
                if (Pending.Count >= 256 || (inactiveUntil > now && inactiveUntil - now <= 500)) return;
                switch (e.EventKind)
                {
                    case "kill": case "kill_confirmation": case "assist": case "player_death":
                    case "round_win": case "round_loss": case "ct_team_bonus":
                    case "bomb_plant": case "bomb_defuse":
                    case "hostage_rescue": case "hostage_interact": case "hostage_pickup": break;
                    default: return;
                }
                if (string.IsNullOrEmpty(stage) || stage.Length > 48) return;
                foreach (char c in stage)
                    if (!(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '_' || c == '-')) return;
                Pending.Enqueue(string.Format(CultureInfo.InvariantCulture,
                    "{{\"unix_ms\":{0},\"published_ms\":{1},\"stage\":\"{2}\",\"kind\":\"{3}\",\"count\":{4},\"last\":{5},\"knife\":{6},\"grenade\":{7}}}\n",
                    now, e.PublishedUnixMs, stage, e.EventKind, e.KillCount,
                    e.IsLastKill ? 1 : 0, e.IsKnifeKill ? 1 : 0, e.IsGrenadeKill ? 1 : 0));
                if (running) return;
                running = true;
                Task.Run(Drain);
            }
        }

        private static void Drain()
        {
            while (true)
            {
                string batch;
                lock (Pending)
                {
                    if (Pending.Count == 0) { running = false; return; }
                    batch = string.Concat(Pending.ToArray());
                    Pending.Clear();
                }
                try
                {
                    string dir = Path.Combine(ApplicationData.Current.LocalFolder.Path, "Diagnostics");
                    string marker = Path.Combine(dir, "record-gsi.txt");
                    long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                    long ticket;
                    if (!File.Exists(marker) || !long.TryParse(File.ReadAllText(marker).Trim(),
                        NumberStyles.None, CultureInfo.InvariantCulture, out ticket) ||
                        ticket <= 0 || ticket > now || now - ticket >= 1800000)
                    {
                        lock (Pending) inactiveUntil = now + 500;
                        continue;
                    }
                    string path = Path.Combine(dir, "widget-" + ticket.ToString(CultureInfo.InvariantCulture) + ".jsonl");
                    if (!File.Exists(path) || new FileInfo(path).Length + batch.Length <= 2 * 1024 * 1024)
                        File.AppendAllText(path, batch);
                }
                catch (Exception) { /* Recording must never interfere with the widget. */ }
            }
        }
    }
}
