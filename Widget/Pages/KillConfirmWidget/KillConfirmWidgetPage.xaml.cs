using Microsoft.Gaming.XboxGameBar;
using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using KillConfirmGameBar.Services;
using Windows.ApplicationModel;
using Windows.ApplicationModel.Core;
using Windows.ApplicationModel.DataTransfer;
using Windows.Data.Json;
using Windows.Devices.Input;
using Windows.Foundation;
using Windows.Foundation.Metadata;
using Windows.Storage.AccessCache;
using Windows.Storage.Pickers;
using Windows.Storage;
using Windows.Storage.Streams;
using Windows.UI;
using Windows.UI.Core;
using Windows.UI.Popups;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.UI.Xaml.Controls.Primitives;
using Windows.UI.Xaml.Input;
using Windows.UI.Xaml.Media;
using Windows.UI.Xaml.Media.Imaging;
using Windows.UI.Xaml.Media.Animation;
using Windows.UI.Xaml.Navigation;
using Windows.Web.Http;
using Windows.System;

namespace KillConfirmGameBar
{
    public sealed partial class KillConfirmWidgetPage : Page
    {
        private static readonly Size DefaultWidgetSize = new Size(550, 560);
        private static readonly Size MinWidgetSize = new Size(50, 50);
        private static readonly Size MaxWidgetSize = new Size(3840, 2160);
        private const double HostLayoutRefreshNudge = 2.0;
        private const double AnimationOffsetStep = 12.0;
        private const double MaxAnimationOffsetRatio = 0.45;
        // A bottom/top preset places the effect center on the 4/5 or 1/5
        // horizontal line of the game view. Relative to screen center that is 30%.
        private const double EdgeFifthAnimationOffsetRatio = 0.30;
        private const double OverwatchDefaultCrosshairScale = 0.60;
        private const double ApexCrosshairFrameWidth = 430;
        private const double ApexCrosshairFrameHeight = 220;
        private const double ModernWarfare2019CrosshairFrameWidth = 630;
        private const double ModernWarfare2019CrosshairFrameHeight = 326;
        // The KillMark is drawn at the canvas center, so its edit frame must use
        // the exact same geometric center for COD and every reused COD KillMark.
        private const double ModernWarfare2019CrosshairFrameOffsetX = 0;
        private const double ModernWarfare2019CrosshairFrameOffsetY = 0;
        private const double ModernWarfare2019LowerFrameWidth = 224;
        private const double ModernWarfare2019LowerFrameHeight = 40;
        private const double ModernWarfare2019UpperFrameWidth = 196;
        private const double ModernWarfare2019UpperFrameHeight = 108;
        private const double ScaleUpFactor = 1.1;
        private const double ScaleDownFactor = 0.9;
        private const double ClickVsDragThresholdPx = 4.0;
        private const double DragOutlineUnselectedOpacity = 0.85;
        private const double DragOutlineSelectedOpacity = 1.0;
        private const double DragOutlineSelectedThickness = 3.0;
        // XAML brushes are WinRT/COM objects. Keep them scoped to this page instance:
        // Game Bar can destroy and recreate a widget page while the app process stays
        // alive, which makes static brush RCWs point at released native objects.
        private readonly SolidColorBrush _dragOutlineTransparentBrush = new SolidColorBrush(Colors.Transparent);
        private readonly Brush _dragOutlineScratchBrush = CreateDragOutlineScratchBrush();
        private const int StartupPreloadDelayMs = 250;
        private const double DefaultBrightnessValue = 0;
        private const double DefaultContrastValue = 0;
        private static readonly string[] VoicePackHeadImageNames =
        {
            "pack_head.png",
            "pack_head.jpg",
            "pack_head.jpeg",
            "pack_head.webp"
        };
        private static readonly string[] IconPackHeadImageNames =
        {
            "pack_head.png",
            "pack_head.jpg",
            "pack_head.jpeg",
            "pack_head.webp",
            "badge_headshot.png",
            "badgeex\\badge_headshot.png"
        };
        private const double DefaultAudioVolumeValue = 100;
        private const double DefaultPlaybackFpsValue = 60;
        private const double MinimumPlaybackFpsValue = 30;
        private const double MaximumPlaybackFpsValue = 60;
        private const string BrightnessSettingKey = "AnimationBrightness";
        private const string ContrastSettingKey = "AnimationContrast";
        private const string AudioVolumeSettingKey = "AudioVolume";
        private const string PlaybackFpsSettingKey = "AnimationPlaybackFps";
        private const string IconPackSettingKey = "KillIconPack";
        private const string EliteEffectSettingKey = "KillEliteEffect";
        private const string KillFxSettingKey = "KillFxEnabled";
        private const string WeaponBadgeSettingKey = "KillWeaponBadge";
        private const string MainAnimationStyleSettingKey = "MainAnimationStyle";
        private const string AnimationPlacementSettingKey = "AnimationPlacement";
        private const string AnimationOffsetSettingKey = "AnimationOffset";
        private const string AnimationHorizontalOffsetSettingKey = "AnimationHorizontalOffset";
        private const string AnimationScaleSettingKey = "AnimationScale";
        private const string AnimationPlacementDefaultsRevisionKey = "AnimationPlacementDefaultsV2";
        private const string BottomFifthPrimaryPlacementRevisionKey = "BottomFifthPrimaryPlacementV1";
        private const string OverwatchCardHorizontalOffsetSettingKey = "OverwatchCardHorizontalOffset";
        private const string OverwatchCardVerticalOffsetSettingKey = "OverwatchCardVerticalOffset";
        private const string OverwatchCardScaleSettingKey = "OverwatchCardScale";
        private const string ApexCardHorizontalOffsetSettingKey = "ApexCardHorizontalOffset";
        private const string ApexCardVerticalOffsetSettingKey = "ApexCardVerticalOffset";
        private const string ApexCardScaleSettingKey = "ApexCardScale";
        private const string ApexSplitPlacementRevisionKey = "ApexSplitPlacementV1";
        private const string ModernWarfare2019LowerHorizontalOffsetSettingKey = "ModernWarfare2019LowerHorizontalOffset";
        private const string ModernWarfare2019LowerVerticalOffsetSettingKey = "ModernWarfare2019LowerVerticalOffset";
        private const string ModernWarfare2019LowerScaleSettingKey = "ModernWarfare2019LowerScale";
        private const string ModernWarfare2019SplitPlacementRevisionKey = "ModernWarfare2019SplitPlacementV1";
        private const string ModernWarfare2019UpperHorizontalOffsetSettingKey = "ModernWarfare2019UpperHorizontalOffset";
        private const string ModernWarfare2019UpperVerticalOffsetSettingKey = "ModernWarfare2019UpperVerticalOffset";
        private const string ModernWarfare2019UpperScaleSettingKey = "ModernWarfare2019UpperScale";
        private const string ModernWarfare2019UpperPlacementRevisionKey = "ModernWarfare2019UpperPlacementV1";
        private const string BattlefieldKillMarkHorizontalOffsetSettingKey = "BattlefieldKillMarkHorizontalOffset";
        private const string BattlefieldKillMarkVerticalOffsetSettingKey = "BattlefieldKillMarkVerticalOffset";
        private const string BattlefieldKillMarkScaleSettingKey = "BattlefieldKillMarkScale";
        private const string VoicePackSettingKey = "VoicePack";
        private const string MoneyRewardModeSettingKey = "MoneyRewardMode";
        private const string DefaultMoneyRewardMode = "delta";
        private const string Cs2InstallFolderAccessToken = "CsInstallFolder";
        private const string Cs2InstallFolderTokenSettingKey = "CsInstallFolderToken";
        private const string Cs2InstallFolderPathSettingKey = "CsInstallFolderPath";
        private const string CsgoLegacyInstallFolderAccessToken = "CsgoLegacyInstallFolder";
        private const string CsgoLegacyInstallFolderTokenSettingKey = "CsgoLegacyInstallFolderToken";
        private const string CsgoLegacyInstallFolderPathSettingKey = "CsgoLegacyInstallFolderPath";
        private const string GsiConfigFileName = "gamestate_integration_killconfirm.cfg";
        private const string GsiServiceUriToken = "{KILLCONFIRM_SERVICE_URI}";
        private const string GsiConfigTextTemplate =
            "\"KillConfirmGameBar\"\r\n" +
            "{\r\n" +
            " \"uri\" \"" + GsiServiceUriToken + "\"\r\n" +
            " \"timeout\" \"0.5\"\r\n" +
            " \"buffer\"  \"0.01\"\r\n" +
            " \"throttle\" \"0.0\"\r\n" +
            " \"heartbeat\" \"15.0\"\r\n" +
            " \"auth\"\r\n" +
            " {\r\n" +
            "   \"token\" \"killconfirm\"\r\n" +
            " }\r\n" +
            " \"data\"\r\n" +
            " {\r\n" +
            "   \"provider\"           \"1\"\r\n" +
            "   \"map\"                \"1\"\r\n" +
            "   \"round\"              \"1\"\r\n" +
            "   \"bomb\"               \"1\"\r\n" +
            "   \"player_id\"          \"1\"\r\n" +
            "   \"player_state\"       \"1\"\r\n" +
            "   \"player_weapons\"     \"1\"\r\n" +
            "   \"player_match_stats\" \"1\"\r\n" +
            "   \"player_position\"    \"1\"\r\n" +
            "   \"allplayers_id\"          \"1\"\r\n" +
            "   \"allplayers_state\"       \"1\"\r\n" +
            "   \"allplayers_weapons\"     \"1\"\r\n" +
            "   \"allplayers_match_stats\" \"1\"\r\n" +
            " }\r\n" +
            "}\r\n";

        /// <summary>
        /// GSI cfg text rendered with the port the user has currently selected.
        /// Re-rendered on every read so the same template works after a port change
        /// without restarting the widget.
        /// </summary>
        private string GsiConfigText => GsiConfigTextTemplate.Replace(
            GsiServiceUriToken,
            LocalServiceEndpoints.BaseUri + "/");
        private const int ControlPanelStateRefreshMs = 250;
        private const int StatusHintRotationMs = 3000;
        private const string PackagedServiceParameterGroupId = "CrossfirePreset";
        private const string PackagedServiceDeveloperParameterGroupId = "CrossfirePresetDeveloper";
        private const string FullTrustProcessLauncherRuntimeClass = "Windows.ApplicationModel.FullTrustProcessLauncher";
        private static readonly System.Guid FullTrustProcessLauncherStaticsGuid =
            new System.Guid("D784837F-1100-3C6B-A455-F6262CC331B6");
        private const int GsiStatusRefreshMs = 10000;
        private const double RecentGsiAgeMs = 120000;
        private const string PanelOffsetXSettingKey = "PanelOffsetX";
        private const string PanelOffsetYSettingKey = "PanelOffsetY";
        private const string PanelCollapsedSettingKey = "PanelCollapsed";
        private static Uri ServiceHealthUri => LocalServiceEndpoints.Build("/health");
        private static Uri GsiStatusUri => LocalServiceEndpoints.Build("/gsi-status");
        private static Uri ServiceShutdownUri => LocalServiceEndpoints.Build("/shutdown");
        private static Uri SoundPackUri => LocalServiceEndpoints.Build("/soundpack");
        private static Uri AudioReloadUri => LocalServiceEndpoints.Build("/audio/reload");
        private static Uri AudioVolumeUri => LocalServiceEndpoints.Build("/audio/volume");
        private static Uri AudioDeviceUri => LocalServiceEndpoints.Build("/audio/device");
        private const string AudioDeviceSettingKey = "AudioOutputDevice";
        private static Uri MoneyRewardModeUri => LocalServiceEndpoints.Build("/money/mode");
        private static Uri CrossfireSettingsUri => LocalServiceEndpoints.Build("/crossfire/settings");
        private static Uri CsolSettingsUri => LocalServiceEndpoints.Build("/csol/settings");
        private static Uri SharedStreakSettingsUri => LocalServiceEndpoints.Build("/streak/settings");
        private static string CounterStrikeRootUri => LocalServiceEndpoints.BuildPath("/counter-strike/root");
        private static string CounterStrikeCfgUri => LocalServiceEndpoints.BuildPath("/counter-strike/cfg");
        private static readonly TimeSpan ServiceStartupTimeout = TimeSpan.FromSeconds(6);
        private static readonly TimeSpan ServiceStartupPollInterval = TimeSpan.FromMilliseconds(250);
        private const string FreeServicePortParameterGroupId = "FreeServicePort";
        internal const string OpenRuntimeLogsParameterGroupId = "OpenRuntimeLogs";
        internal const string OpenGameBarParameterGroupId = "OpenGameBar";
        internal const string ExitAllParameterGroupId = "ExitAll";
        internal const string OpenUninstallerParameterGroupId = "OpenUninstaller";
        private const string OpenSettingsWindowParameterGroupId = "OpenSettingsWindow";
        private const string OpenSettingsWindowDeveloperParameterGroupId = "OpenSettingsWindowDeveloper";
        private static readonly SemaphoreSlim ServiceStartupGate = new SemaphoreSlim(1, 1);
        private static readonly IReadOnlyDictionary<string, TestPreset> TestPresets =
            new Dictionary<string, TestPreset>(StringComparer.OrdinalIgnoreCase)
            {
                ["one"] = new TestPreset(1),
                ["one_hs"] = new TestPreset(1, isHeadshot: true),
                ["one_wall"] = new TestPreset(1, isWallshot: true),
                ["one_wall_hs"] = new TestPreset(1, isHeadshot: true, isWallshot: true),
                ["one_knife"] = new TestPreset(1, isKnifeKill: true),
                ["one_grenade"] = new TestPreset(1, isGrenadeKill: true, weaponName: "HE Grenade"),
                ["one_first"] = new TestPreset(1, isFirstKill: true),
                ["one_last"] = new TestPreset(1, isLastKill: true),
                ["assist"] = new TestPreset(0, isAssist: true, playMainAnimation: false),
                ["gold_first"] = new TestPreset(1, isHeadshot: true, isFirstKill: true),
                ["gold_last"] = new TestPreset(1, isHeadshot: true, isLastKill: true),
                ["two"] = new TestPreset(2),
                ["three"] = new TestPreset(3),
                ["four"] = new TestPreset(4),
                ["five"] = new TestPreset(5),
                ["six"] = new TestPreset(6),
                ["seven"] = new TestPreset(7),
                ["eight"] = new TestPreset(8),
                ["nine"] = new TestPreset(9),
                ["badge_first"] = new TestPreset(1, isFirstKill: true, playMainAnimation: false),
                ["badge_last"] = new TestPreset(1, isLastKill: true, playMainAnimation: false),
                ["bomb_plant"] = new TestPreset(0, playMainAnimation: true, animationKey: "bomb_plant", eventChannel: KillEventChannels.Economy, eventKind: "bomb_plant", weaponName: "C4", moneyReward: 300),
                ["bomb_defuse"] = new TestPreset(0, playMainAnimation: true, animationKey: "bomb_defuse", eventChannel: KillEventChannels.Economy, eventKind: "bomb_defuse", weaponName: "Defuse Kit", moneyReward: 300),
                ["hostage_interact"] = new TestPreset(0, playMainAnimation: true, animationKey: "hostage_interact", eventChannel: KillEventChannels.Economy, eventKind: "hostage_interact", weaponName: "Hostage", moneyReward: 800),
                ["hostage_rescue"] = new TestPreset(0, playMainAnimation: true, animationKey: "hostage_rescue", eventChannel: KillEventChannels.Economy, eventKind: "hostage_rescue", weaponName: "Hostage", moneyReward: 1600),
                ["round_win"] = new TestPreset(0, playMainAnimation: true, animationKey: "round_win", eventChannel: KillEventChannels.Economy, eventKind: "round_win", moneyReward: 3250),
                ["round_loss"] = new TestPreset(0, playMainAnimation: true, animationKey: "round_loss", eventChannel: KillEventChannels.Economy, eventKind: "round_loss", moneyReward: 1400)
            };

        private XboxGameBarWidget _widget;
        private Windows.Graphics.Display.DisplayInformation _hostDisplay;
        private UIElement _pointerRoot;
        private KillEventClient _eventClient;
        private double _legacyPrimaryVerticalOffset;
        private double _legacyPrimaryHorizontalOffset;
        private double _legacyPrimaryScale = 1.0;
        private AnimationPlacementMode _legacyPrimaryPlacement = AnimationPlacementMode.Center;
        private double _legacyLowerCardHorizontalOffset;
        private double _legacyLowerCardVerticalOffset;
        private double _legacyLowerCardScale = 1.0;
        private double _legacyAuxiliaryHorizontalOffset;
        private double _legacyAuxiliaryVerticalOffset;
        private double _legacyAuxiliaryScale = 1.0;
        private bool _isWidgetVisible = true;
        private XboxGameBarDisplayMode _displayMode = XboxGameBarDisplayMode.Foreground;
        private XboxGameBarWidgetWindowState _windowState = XboxGameBarWidgetWindowState.Restored;
        private bool _isPinned;
        private bool _clickThroughEnabled;
        private bool _hasGameBarSetupState;
        private bool _suppressVisualAdjustmentEvents;
        private bool _suppressVoicePackEvents;
        private bool _suppressIconPackEvents;
        private bool _packSelectorsInitialized;
        private readonly SemaphoreSlim _packSelectorInitializationLock = new SemaphoreSlim(1, 1);
        private bool _suppressEliteEffectEvents;
        private bool _suppressKillFxEvents;
        private bool _suppressWeaponBadgeEvents;
        private bool _suppressMainAnimationStyleEvents;
        private bool _suppressGameStyleEvents;
        private bool _suppressMoneyRewardModeEvents;
        private bool _suppressCrossfireGameplaySettingEvents;
        private bool _suppressSharedStreakModeEvents;
        private bool _suppressLanguageEvents = true;
        private bool _isPageActive;
        private StorageFolder _csInstallFolder;
        private string _serviceDetectedCsRootPath = string.Empty;
        private string _serviceDetectedCfgStatus = string.Empty;
        private string _loadedCsGameVersion = GsiGameVersionSettingsStore.Cs2;
        private CfgDetectionState _cfgDetectionState = CfgDetectionState.NotSelected;
        private string _cfgStatusDetail = string.Empty;
        private KillEventConnectionState _serviceConnectionState = KillEventConnectionState.Disconnected;
        private bool _gsiRecentlySeen;
        private double _lastGsiPosts;
        private double _lastGsiParseErrors;
        private bool _isDraggingPanel;
        private uint _dragPointerId;
        private Point _dragPointerStart;
        private double _panelDragStartX;
        private double _panelDragStartY;
        private double _panelOffsetX;
        private double _panelOffsetY;
        private TranslateTransform _panelDragTransform;
        private bool _panelCollapsed;
        private bool _isDraggingAnimation;
        private Border _activeAnimationDragOutline;
        private Border _animationContextOutline;
        private uint _animationDragPointerId;
        private Point _animationDragPointerStart;
        private double _animationDragStartX;
        private double _animationDragStartY;
        private bool _gsiStatusCheckPending;
        private int _animationPreloadToken;
        private int _animationCacheProgress;
        private bool _animationCacheReady;
        private bool _animationCacheFailed;
        private bool _shutdownRequested;
        private int _statusHintIndex;
        private string _currentStatusHintText = string.Empty;
        private DateTimeOffset _lastGsiStatusCheck = DateTimeOffset.MinValue;
        private readonly DispatcherTimer _controlPanelStateTimer;
        private readonly DispatcherTimer _statusHintTimer;

        public KillConfirmWidgetPage()
        {
            _suppressGameStyleEvents = true;
            _suppressVoicePackEvents = true;
            _suppressIconPackEvents = true;
            InitializeComponent();
            InitializeGameBarSetupGuideImage();
            _suppressGameStyleEvents = false;
            _suppressVoicePackEvents = false;
            _suppressIconPackEvents = false;
            WireMoveWindowEvents();
            if (Window.Current?.Content is UIElement windowRoot)
            {
                _pointerRoot = windowRoot;
                windowRoot.AddHandler(
                    UIElement.PointerPressedEvent,
                    new PointerEventHandler(OnWindowPointerPressed),
                    true);
            }
            LowerFeedbackAnimation.LogicalViewportSizeChanged += OnAnimationLogicalViewportSizeChanged;
            CrosshairFeedbackAnimation.LogicalViewportSizeChanged += OnAnimationLogicalViewportSizeChanged;
            UpperFeedbackAnimation.LogicalViewportSizeChanged += OnAnimationLogicalViewportSizeChanged;
            SizeChanged += OnPanelViewportSizeChanged;
            ControlPanel.SizeChanged += OnPanelViewportSizeChanged;
            LoadPanelOffset();
            object collapsed = ApplicationData.Current.LocalSettings.Values[PanelCollapsedSettingKey];
            SetPanelCollapsed(collapsed is bool collapsedValue && collapsedValue);
            LowerFeedbackLayer.SizeChanged += OnAnimationLayerSizeChanged;
            CrosshairFeedbackLayer.SizeChanged += OnAnimationLayerSizeChanged;
            UpperFeedbackLayer.SizeChanged += OnAnimationLayerSizeChanged;
            LoadGameStyleSelector();
            LoadLanguageSelector();
            ApplyLanguage();
            ApplyGameStyleUi();

            _controlPanelStateTimer = new DispatcherTimer
            {
                Interval = TimeSpan.FromMilliseconds(ControlPanelStateRefreshMs)
            };
            _controlPanelStateTimer.Tick += OnControlPanelStateTimerTick;

            _statusHintTimer = new DispatcherTimer
            {
                Interval = TimeSpan.FromMilliseconds(StatusHintRotationMs)
            };
            _statusHintTimer.Tick += OnStatusHintTimerTick;
            Unloaded += OnWidgetPageUnloaded;
        }

        private Storyboard _teamBonusFade;

        private void ShowTeamBonus(KillEvent item)
        {
            GameStyleMode style = GameStyleService.Current;
            // Follow the original money row's layer and display mode. Never
            // turn native XP, disabled popups or amount-free feeds into cash.
            bool upper = style == GameStyleMode.Rdr2;
            bool crosshair = style == GameStyleMode.ModernWarfare2019 || style == GameStyleMode.Cod2022
                || style == GameStyleMode.LeagueOfLegends;
            if (style == GameStyleMode.Pubg || style == GameStyleMode.WarThunder
                || (!crosshair && !IsEconomyPresentationStyle(style))
                || (upper && Rdr2SettingsStore.LoadBountyDisplayMode() != Rdr2SettingsStore.BountyCash)
                || (style == GameStyleMode.Cod2022 && Cod2022SettingsStore.LoadPointsDisplayMode() != Cod2022SettingsStore.PointsReward))
                return;
            var visibility = KillFeedbackVisibilitySettingsStore.Load(style);
            if (!(upper ? visibility.UpperEnabled : crosshair ? visibility.CrosshairEnabled : visibility.LowerEnabled)) return;
            string label = LocalizationManager.Current == UiLanguage.SimplifiedChinese
                ? "团队消灭奖励" : "Team elimination bonus";
            if (style == GameStyleMode.DeltaForce)
            {
                ConfigureFeedbackAppearance(LowerFeedbackAnimation, visibility, KillFeedbackLayer.Lower);
                LowerFeedbackAnimation.TraceLowerSurface(item);
                LowerFeedbackAnimation.ShowDeltaForceTeamBonus(label, item.MoneyReward, item.RoundNumber, item.MoneyEpoch);
                return;
            }

            _teamBonusFade?.Stop();
            var text = upper ? UpperTeamBonus : crosshair ? CrosshairTeamBonus : LowerTeamBonus;
            string amount = upper ? "$" + (item.MoneyReward / 10.0).ToString("0.00", System.Globalization.CultureInfo.InvariantCulture)
                : style == GameStyleMode.LeagueOfLegends ? item.MoneyReward + "g" : "$" + item.MoneyReward;
            text.Text = label + " +" + amount;
            double peak = (upper ? visibility.UpperOpacityPercent
                : crosshair ? visibility.CrosshairOpacityPercent : visibility.LowerOpacityPercent) / 100.0;
            var opacity = new DoubleAnimationUsingKeyFrames { FillBehavior = FillBehavior.Stop };
            opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.Zero, Value = peak });
            opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.FromMilliseconds(1400), Value = peak });
            opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.FromMilliseconds(1700), Value = 0 });
            Storyboard.SetTarget(opacity, text);
            Storyboard.SetTargetProperty(opacity, "Opacity");
            _teamBonusFade = new Storyboard();
            _teamBonusFade.Children.Add(opacity);
            _teamBonusFade.Begin();
        }

        private Storyboard _wallshotFade;
        private double _wallshotOpacity;

        private void UpdateWallshotBadge(GameStyleMode style, KillEvent killEvent,
            KillFeedbackVisibilitySettingsValues visibility)
        {
            _wallshotFade?.Stop();
            if ((style != GameStyleMode.Csol && style != GameStyleMode.Valorant)
                || !visibility.LowerEnabled || !IsWallshotKill(killEvent) || !WallshotSettingsStore.BadgeEnabled)
                return;

            WallshotText.Text = LocalizationManager.Current == UiLanguage.SimplifiedChinese
                ? (killEvent.IsHeadshot ? "穿墙爆头" : "穿墙")
                : (killEvent.IsHeadshot ? "WALLBANG · HS" : "WALLBANG");
            double peak = visibility.LowerOpacityPercent / 100.0;
            if (_wallshotFade == null || _wallshotOpacity != peak)
            {
                var opacity = new DoubleAnimationUsingKeyFrames { FillBehavior = FillBehavior.Stop };
                opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.Zero, Value = peak });
                opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.FromMilliseconds(700), Value = peak });
                opacity.KeyFrames.Add(new LinearDoubleKeyFrame { KeyTime = TimeSpan.FromMilliseconds(950), Value = 0 });
                Storyboard.SetTarget(opacity, WallshotBadge);
                Storyboard.SetTargetProperty(opacity, "Opacity");
                _wallshotFade = new Storyboard();
                _wallshotFade.Children.Add(opacity);
                _wallshotOpacity = peak;
            }
            _wallshotFade.Begin();
        }

        private void OnWidgetPageUnloaded(object sender, RoutedEventArgs e)
        {
            DetachWidgetRuntime();
        }

        internal void DetachWidgetRuntime()
        {
            if (!_isPageActive) return;
            _isPageActive = false;
            _animationPreloadToken++;
            StopKillEventClient();
            // Closing a Game Bar widget does not always navigate the Frame away.
            // Detach static events here as well so callbacks cannot touch XAML
            // objects after their COM wrappers have been released.
            GameStyleService.Changed -= OnGameStyleServiceChanged;
            PackCatalogService.CatalogChanged -= OnPackCatalogChanged;
            GsiGameVersionSettingsStore.VersionChanged -= OnGsiGameVersionChanged;
            TryDetach(() => _wallshotFade?.Stop());
            TryDetach(() => _teamBonusFade?.Stop());
            TryDetach(() => _controlPanelStateTimer?.Stop());
            TryDetach(() => _statusHintTimer?.Stop());
            TryDetach(StopAutoCloseGameExitMonitoring);
            DetachHostEvents();
            TryDetach(() => DanmakuOverlayControl?.DetachWidgetCanvas());
            TryDetach(() => LowerFeedbackAnimation?.DetachWidgetCanvas());
            TryDetach(() => LowerBadgeAnimation?.DetachWidgetCanvas());
            TryDetach(() => CrosshairFeedbackAnimation?.DetachWidgetCanvas());
            TryDetach(() => UpperFeedbackAnimation?.DetachWidgetCanvas());
        }

        private static void TryDetach(Action release)
        {
            try { release(); }
            catch (Exception ex) { App.LogCrash("Widget detach: " + ex.HResult); }
        }

        protected override void OnNavigatedTo(NavigationEventArgs e)
        {
            _openingMs = HasWidgetClient ? 0 : DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            _isPageActive = true;
            // These service events are static, so their subscriptions must
            // follow the page lifetime. Otherwise an old page remains alive
            // after its XAML COM objects have been released and a later event
            // crashes while trying to access that page's Dispatcher.
            GameStyleService.Changed -= OnGameStyleServiceChanged;
            GameStyleService.Changed += OnGameStyleServiceChanged;
            PackCatalogService.CatalogChanged -= OnPackCatalogChanged;
            PackCatalogService.CatalogChanged += OnPackCatalogChanged;
            GsiGameVersionSettingsStore.VersionChanged += OnGsiGameVersionChanged;
            _widget = (Application.Current as App)?.ActiveGameBarWidget;
            if (_widget != null)
            {
                _widget.VisibleChanged += OnWidgetVisibleChanged;
                _widget.GameBarDisplayModeChanged += OnGameBarDisplayModeChanged;
                _widget.WindowStateChanged += OnWidgetWindowStateChanged;
                _widget.ClickThroughEnabledChanged += OnClickThroughEnabledChanged;
                _widget.PinnedChanged += OnWidgetPinnedChanged;
                SyncWidgetPresentationState();
            }

            try
            {
                var display = Windows.Graphics.Display.DisplayInformation.GetForCurrentView();
                _hostDisplay = display;
                display.DpiChanged -= OnDisplayChanged;
                display.DpiChanged += OnDisplayChanged;
                display.OrientationChanged -= OnDisplayChanged;
                display.OrientationChanged += OnDisplayChanged;
                Windows.Graphics.Display.DisplayInformation.DisplayContentsInvalidated -= OnDisplayContentsInvalidated;
                Windows.Graphics.Display.DisplayInformation.DisplayContentsInvalidated += OnDisplayContentsInvalidated;
            }
            catch (Exception)
            {
            }

            LoadVisualAdjustmentSettings();
            LoadMoneyRewardModeSettings();
            LoadAnimationPlacementSettings();
            _controlPanelStateTimer.Start();
            _statusHintTimer.Start();
            StartAutoCloseGameExitMonitoring();
            ConfigureWidgetCapabilities();
            _ = InitializePackSelectorsAndServiceAsync();
            _ = LoadSavedCsFolderAsync();
            UpdateControlPanelVisibility();
            base.OnNavigatedTo(e);
        }

        private void OnDisplayContentsInvalidated(object sender, object args)
        {
            OnDisplayChanged(null, args);
        }

        private async void OnDisplayChanged(Windows.Graphics.Display.DisplayInformation sender, object args)
        {
            if (!_isPageActive)
            {
                return;
            }

            try
            {
                await Dispatcher.RunAsync(Windows.UI.Core.CoreDispatcherPriority.Normal, () =>
                {
                    if (!_isPageActive) return;
                    UpdateAnimationDragOutlineSize();
                });
            }
            catch (Exception)
            {
            }
        }

        private void DetachHostEvents()
        {
            var display = _hostDisplay;
            _hostDisplay = null;
            if (display != null)
            {
                TryDetach(() => display.DpiChanged -= OnDisplayChanged);
                TryDetach(() => display.OrientationChanged -= OnDisplayChanged);
            }
            TryDetach(() => Windows.Graphics.Display.DisplayInformation.DisplayContentsInvalidated -= OnDisplayContentsInvalidated);
            var widget = _widget;
            _widget = null;
            if (widget != null)
            {
                GameBarRuntimeStatusStore.MarkInactive();
                TryDetach(() => widget.VisibleChanged -= OnWidgetVisibleChanged);
                TryDetach(() => widget.GameBarDisplayModeChanged -= OnGameBarDisplayModeChanged);
                TryDetach(() => widget.WindowStateChanged -= OnWidgetWindowStateChanged);
                TryDetach(() => widget.ClickThroughEnabledChanged -= OnClickThroughEnabledChanged);
                TryDetach(() => widget.PinnedChanged -= OnWidgetPinnedChanged);
            }
            var root = _pointerRoot;
            _pointerRoot = null;
            TryDetach(() => root?.RemoveHandler(UIElement.PointerPressedEvent, (PointerEventHandler)OnWindowPointerPressed));
        }

        protected override void OnNavigatedFrom(NavigationEventArgs e)
        {
            DetachWidgetRuntime();
            _ = ShutdownCompanionAsync();

            base.OnNavigatedFrom(e);
        }
    }
}
