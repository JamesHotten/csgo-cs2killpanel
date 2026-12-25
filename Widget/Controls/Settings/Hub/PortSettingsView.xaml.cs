using System;
using System.Collections.ObjectModel;
using System.Threading.Tasks;
using KillConfirmGameBar.Services;
using Windows.Data.Json;
using Windows.Storage.Streams;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.UI.Xaml.Media;
using Windows.Web.Http;

namespace KillConfirmGameBar.Controls.Settings
{
    public sealed partial class PortSettingsView : UserControl
    {
        private readonly ObservableCollection<PortButtonBinding> _portButtons =
            new ObservableCollection<PortButtonBinding>();

        public PortSettingsView()
        {
            InitializeComponent();
            HubPortBackupList.ItemsSource = _portButtons;
        }

        internal async Task InitializeAsync()
        {
            ApplyLanguage();
            ApplyTheme(GameThemePalette.Current);
            HubPortAutoSearchToggle.IsOn = PortSettingsStore.AutoSearchEnabled;
            await RefreshPortStateAsync();
        }

        internal void ApplyLanguage()
        {
            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            HubPortTitleText.Text = isChinese ? "本地服务端口" : "LOCAL SERVICE PORT";
            HubPortDescriptionText.Text = isChinese
                ? "默认端口 10087 与部分用户电脑上的软件冲突，下面提供 5 个备用端口和自定义入口。"
                : "The default port 10087 conflicts with some user-installed software. Below are 5 backup ports and a custom-port input.";
            HubPortCurrentLabel.Text = isChinese ? "当前使用" : "In use";
            HubPortRefreshButton.Content = isChinese ? "重新检测" : "Refresh";
            RepairCfgButton.Content = isChinese ? "一键配置 CS2 和 Legacy" : "Configure CS2 and Legacy";
            HubPortBackupLabel.Text = isChinese ? "备用端口（点击切换）" : "Backup ports (tap to switch)";
            HubPortBackupHint.Text = isChinese
                ? "若默认端口冲突，点击任意一个备用端口即可立即切换。"
                : "If the default port is busy, tap any backup to switch immediately.";
            HubPortCustomLabel.Text = isChinese ? "自定义端口" : "Custom port";
            HubPortCustomHint.Text = isChinese
                ? "支持 1024-65535，应用后会自动重启服务并更新 cfg 文件。"
                : "Accepts 1024-65535. Applying will restart the service and refresh the cfg file.";
            HubPortCustomApplyButton.Content = isChinese ? "应用" : "Apply";
            HubPortAutoSearchLabel.Text = isChinese ? "端口冲突时自动切换" : "Auto-search free port";
            HubPortAutoSearchHint.Text = isChinese
                ? "先尝试后续 100 个端口，再尝试 18087–19110；仅同步未手动修改的插件 CFG。"
                : "Try the next 100 ports, then 18087–19110. Only unmodified managed CFGs are synced.";
            HubPortStatusTitle.Text = isChinese ? "连接状态" : "CONNECTION STATUS";
            HubPortStatusBody.Text = isChinese
                ? "下面是最近一次连接检查结果。"
                : "Latest connection check result.";
            RefreshPortButtons();
            UpdatePortStatusText();
        }

        internal void ApplyTheme(GameThemePalette theme)
        {
            HubPortTitleText.Foreground = new SolidColorBrush(theme.Text);
            HubPortDescriptionText.Foreground = new SolidColorBrush(theme.MutedText);
            HubPortCurrentLabel.Foreground = new SolidColorBrush(theme.Text);
            HubPortCurrentValue.Foreground = new SolidColorBrush(theme.Secondary);
            HubPortBackupLabel.Foreground = new SolidColorBrush(theme.Text);
            HubPortBackupHint.Foreground = new SolidColorBrush(theme.SubtleText);
            HubPortCustomLabel.Foreground = new SolidColorBrush(theme.Text);
            HubPortCustomHint.Foreground = new SolidColorBrush(theme.SubtleText);
            HubPortAutoSearchLabel.Foreground = new SolidColorBrush(theme.Text);
            HubPortAutoSearchHint.Foreground = new SolidColorBrush(theme.SubtleText);
            HubPortStatusTitle.Foreground = new SolidColorBrush(theme.Text);
            HubPortStatusBody.Foreground = new SolidColorBrush(theme.SubtleText);
        }

        private async void OnHubPortAutoSearchToggled(object sender, RoutedEventArgs e)
        {
            if (HubPortAutoSearchToggle == null)
            {
                return;
            }

            bool enabled = HubPortAutoSearchToggle.IsOn;
            await PortSettingsStore.SetAutoSearchAsync(enabled);

            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            HubPortStatusMessage.Text = isChinese
                ? (enabled
                    ? "已开启自动切换端口，正在重启服务…"
                    : "已关闭自动切换端口，正在重启服务…")
                : (enabled
                    ? "Auto-search enabled. Restarting service…"
                    : "Auto-search disabled. Restarting service…");

            bool launched = await ServiceLauncher.LaunchAsync(PortSettingsStore.CurrentPort);
            if (!launched)
            {
                HubPortStatusMessage.Text = isChinese
                    ? "无法重启服务，请稍后重试。"
                    : "Failed to restart the service. Please retry.";
                return;
            }

            for (int attempt = 0; attempt < 8; attempt++)
            {
                await Task.Delay(250);
                int? reported = await TryGetServicePortAsync();
                if (reported.HasValue)
                {
                    break;
                }
            }

            await RefreshPortStateAsync();
            HubPortStatusMessage.Text = isChinese
                ? (enabled
                    ? "自动切换已开启。服务运行后，端口将自动顺延。"
                    : "自动切换已关闭。")
                : (enabled
                    ? "Auto-search on. The service will pick the next free port on bind."
                    : "Auto-search off.");
        }

        private async void OnHubPortRefreshClick(object sender, RoutedEventArgs e)
        {
            await RefreshPortStateAsync();
        }

        private async void OnHubPortCustomApplyClick(object sender, RoutedEventArgs e)
        {
            string text = HubPortCustomInput?.Text ?? string.Empty;
            if (!PortSettingsStore.TryParsePort(text, out int port))
            {
                bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
                HubPortStatusMessage.Text = isChinese
                    ? $"无效端口：{text}（需要 1024-65535）"
                    : $"Invalid port: {text} (expected 1024-65535)";
                return;
            }

            await ApplyPortAsync(port);
        }

        internal async Task RefreshPortStateAsync()
        {
            int current = PortSettingsStore.CurrentPort;
            HubPortCurrentValue.Text = current.ToString();
            UpdatePortButtons();
            UpdatePortStatusText();
            int? reported = await TryGetServicePortAsync();
            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            if (reported.HasValue)
            {
                HubPortServiceReportedValue.Text = isChinese
                    ? $"服务报告端口：{reported.Value}"
                    : $"Service reports: {reported.Value}";
                if (reported.Value != current)
                {
                    HubPortServiceReportedValue.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(0xFF, 0xFF, 0xC0, 0x66));
                }
                else
                {
                    HubPortServiceReportedValue.Foreground = (SolidColorBrush)Resources["HubBodyText"];
                }
            }
            else
            {
                HubPortServiceReportedValue.Text = isChinese
                    ? "服务未在运行"
                    : "Service not running";
                HubPortServiceReportedValue.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(0xFF, 0xFF, 0x9F, 0x9F));
            }
            await CheckCfgAsync(false);
        }

        private int _cfgRequest;

        private async void OnRepairCfgClick(object sender, RoutedEventArgs e)
        {
            await CheckCfgAsync(true);
        }

        private async Task CheckCfgAsync(bool repair)
        {
            int request = ++_cfgRequest;
            bool zh = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            RepairCfgButton.IsEnabled = false;
            CfgReport.Text = zh ? "正在检查 CFG…" : "Checking CFG…";
            try
            {
                var uri = LocalServiceEndpoints.Build("/counter-strike/cfg-all");
                using (var client = await LocalServiceAuth.CreateHttpClientAsync())
                using (var content = new HttpStringContent(string.Empty))
                using (var response = repair ? await client.PostAsync(uri, content) : await client.GetAsync(uri))
                {
                    response.EnsureSuccessStatusCode();
                    if (repair) KillConfirmWidgetPage.NotifyCfgChanged();
                    var report = JsonObject.Parse(await response.Content.ReadAsStringAsync());
                    if (request != _cfgRequest) return;
                    int port = (int)report.GetNamedNumber("port");
                    var lines = new System.Collections.Generic.List<string>();
                    bool canRepair = false;
                    foreach (var item in report.GetNamedArray("entries"))
                    {
                        var entry = item.GetObject();
                        string game = entry.GetNamedString("version") == "cs2" ? "CS2" : "Legacy";
                        int actual = entry.GetNamedValue("cfg_port").ValueType == JsonValueType.Number
                            ? (int)entry.GetNamedNumber("cfg_port") : 0;
                        string status;
                        switch (entry.GetNamedString("status"))
                        {
                            case "ready": status = zh ? "已就绪" : "Ready"; break;
                            case "updated": status = zh ? "已更新，请重启游戏" : "Updated; restart game"; break;
                            case "missing": status = zh ? "缺少 CFG" : "Missing CFG"; canRepair = true; break;
                            case "port_mismatch": status = zh ? "端口不一致" : "Port mismatch"; canRepair = true; break;
                            case "custom": status = zh ? "自定义，已跳过" : "Custom; skipped"; break;
                            default: status = zh ? "读写失败" : "Read/write failed"; break;
                        }
                        string ports = actual > 0 && actual != port ? $"CFG {actual} ≠ {port}" : $"Service {port}";
                        lines.Add($"{game} · {status} · {ports}\n" + entry.GetNamedString("path"));
                    }
                    CfgReport.Text = lines.Count == 0
                        ? (zh ? "未找到 Steam 游戏目录，请手动选择。" : "No Steam install found. Select a folder manually.")
                        : string.Join("\n\n", lines);
                    RepairCfgButton.IsEnabled = canRepair;
                }
            }
            catch (Exception ex)
            {
                if (request != _cfgRequest) return;
                CfgReport.Text = zh ? "无法检查 CFG，请启动配套服务后重新检测。" : "CFG check unavailable. Start the service and refresh.";
                App.Log("CFG check failed: " + ex.Message);
            }
        }

        private async Task<int?> TryGetServicePortAsync()
        {
            try
            {
                using (var client = await LocalServiceAuth.CreateHttpClientAsync())
                using (var response = await client.GetAsync(LocalServiceEndpoints.Build("/port")))
                {
                    if (!response.IsSuccessStatusCode)
                    {
                        return null;
                    }

                    string body = await response.Content.ReadAsStringAsync();
                    var json = JsonObject.Parse(body);
                    if (json.ContainsKey("port") && json["port"].ValueType == JsonValueType.Number)
                    {
                        return (int)json["port"].GetNumber();
                    }
                }
            }
            catch
            {
            }

            return null;
        }

        private void RefreshPortButtons()
        {
            UpdatePortButtons();
        }

        private void UpdatePortButtons()
        {
            _portButtons.Clear();
            int current = PortSettingsStore.CurrentPort;
            HubPortCurrentBadgeText.Text = string.Format(PortBadgeFormat(), current);

            foreach (int port in PortSettingsStore.BackupPorts)
            {
                _portButtons.Add(new PortButtonBinding
                {
                    Port = port,
                    Label = port.ToString(),
                    IsCurrent = port == current
                });
            }
        }

        private string PortBadgeFormat()
        {
            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            return isChinese ? "当前：{0}" : "Active: {0}";
        }

        private void UpdatePortStatusText()
        {
            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            int current = PortSettingsStore.CurrentPort;
            HubPortStatusMessage.Text = isChinese
                ? $"当前端口 {current} — 状态将在点击“重新检测”后更新。"
                : $"Active port {current} - status updates after tapping Refresh.";
        }

        private async void OnPortChipClick(object sender, RoutedEventArgs e)
        {
            if (sender is FrameworkElement fe && fe.DataContext is PortButtonBinding binding)
            {
                await ApplyPortAsync(binding.Port);
            }
        }

        private async Task ApplyPortAsync(int port)
        {
            bool isChinese = LocalizationManager.Current == UiLanguage.SimplifiedChinese;
            HubPortStatusMessage.Text = isChinese
                ? $"正在切换到 {port}..."
                : $"Switching to {port}...";

            bool launched = await ServiceLauncher.LaunchAsync(port);
            if (!launched)
            {
                HubPortStatusMessage.Text = isChinese
                    ? $"无法启动服务（端口 {port}）。请稍后重试。"
                    : $"Failed to launch service on port {port}. Please retry.";
                return;
            }

            port = PortSettingsStore.CurrentPort;
            // Give the service a moment to bind and expose /port.
            for (int attempt = 0; attempt < 8; attempt++)
            {
                await Task.Delay(250);
                int? reported = await TryGetServicePortAsync();
                if (reported.HasValue && reported.Value == port)
                {
                    break;
                }
            }

            await RefreshPortStateAsync();
            UpdatePortButtons();
            HubPortStatusMessage.Text = isChinese
                ? $"端口 {port} 已生效。请检查 CFG 状态并重启游戏。"
                : $"Port {port} active. Check CFG status and restart the game.";
        }

        private sealed class PortButtonBinding
        {
            public int Port { get; set; }
            public string Label { get; set; }
            public bool IsCurrent { get; set; }
        }
    }
}
