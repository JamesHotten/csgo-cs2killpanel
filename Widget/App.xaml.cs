using System;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using KillConfirmGameBar.Helpers;
using Microsoft.Gaming.XboxGameBar;
using Windows.ApplicationModel;
using Windows.ApplicationModel.Activation;
using Windows.Storage;
using Windows.UI.Core;
using Windows.UI.Core.Preview;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.UI.Xaml.Media;
using Windows.UI.Xaml.Navigation;
using Windows.UI.ViewManagement;
using Windows.Web.Http;

namespace KillConfirmGameBar
{
    sealed partial class App : Application
    {
        private const string WidgetId = "KillConfirmWidget";
        private const string SettingsWindowTitle = "Kill Confirm Overlay Advanced Settings";
        private const string RuntimeLogFileName = "gamebar-widget.log";
        private const long MaxRuntimeLogBytes = 512 * 1024;

        // Game Bar can restore multiple views in one App on different UI
        // threads. Window, preview and SDK references belong to that view;
        // removing another view's handlers throws RPC_E_WRONG_THREAD.
        [ThreadStatic] private static XboxGameBarWidget _gameBarWidget;
        internal XboxGameBarWidget ActiveGameBarWidget => _gameBarWidget;
        [ThreadStatic] private static KillConfirmWidgetPage _widgetPage;
        [ThreadStatic] private static Window _lifetimeWindow;
        [ThreadStatic] private static Task _closingWidget;
        [ThreadStatic] private static SystemNavigationManagerPreview _systemNavigationPreview;
        [ThreadStatic] private static bool _currentWindowIsWidget;
        private static int _fullExitLaunchStarted;

        public App()
        {
            InitializeComponent();
            UnhandledException += OnUnhandledException;
            Suspending += OnSuspending;
            ProcessPriorityBoost.EnsureProcessBoosted();
            Log("App constructed.");
        }

        protected override void OnLaunched(LaunchActivatedEventArgs e)
        {
#if RENDER_CHECKS
            Controls.KillConfirmAnimation.CheckRenders();
            return;
#endif
            try
            {
                Log("OnLaunched.");
                Frame rootFrame = Window.Current.Content as Frame;

                if (rootFrame == null)
                {
                    rootFrame = CreateRootFrame();
                    Window.Current.Content = rootFrame;
                }

                if (!e.PrelaunchActivated)
                {
                    if (rootFrame.Content == null)
                    {
                        rootFrame.Navigate(typeof(MainPage), e.Arguments);
                    }

                    ApplySettingsWindowTitle();
                    (rootFrame.Content as MainPage)?.ApplyPendingPackLibraryNavigation();
                    ConfigureWindowCloseHandling(false);
                    Window.Current.Activate();
                }
            }
            catch (Exception ex)
            {
                ShowFallback("Launch failed", ex);
            }
        }

        protected override void OnActivated(IActivatedEventArgs args)
        {
            try
            {
                Log("OnActivated kind=" + args.Kind);
                XboxGameBarWidgetActivatedEventArgs widgetArgs = null;

                if (args.Kind == ActivationKind.Protocol)
                {
                    var protocolArgs = args as IProtocolActivatedEventArgs;
                    Log("Protocol uri=" + protocolArgs?.Uri);

                    if (string.Equals(protocolArgs?.Uri?.Scheme, "ms-gamebarwidget", StringComparison.OrdinalIgnoreCase))
                    {
                        widgetArgs = args as XboxGameBarWidgetActivatedEventArgs;
                        Log("Widget args cast=" + (widgetArgs != null));
                    }
                }

                if (widgetArgs == null)
                {
                    if (args.Kind == ActivationKind.Protocol)
                    {
                        Frame guideFrame = Window.Current.Content as Frame;
                        if (guideFrame == null)
                        {
                            guideFrame = CreateRootFrame();
                            Window.Current.Content = guideFrame;
                        }

                        guideFrame.Navigate(typeof(MainPage));
                        ApplySettingsWindowTitle();
                        ConfigureWindowCloseHandling(false);
                        Window.Current.Activate();
                        return;
                    }

                    base.OnActivated(args);
                    return;
                }

                Log("Widget activation extension=" + widgetArgs.AppExtensionId + ", launch=" + widgetArgs.IsLaunchActivation);

                if (!widgetArgs.IsLaunchActivation || !string.Equals(widgetArgs.AppExtensionId, WidgetId, StringComparison.OrdinalIgnoreCase))
                {
                    Window.Current.Activate();
                    return;
                }

                var rootFrame = CreateRootFrame();
                Window.Current.Content = rootFrame;

                _gameBarWidget = new XboxGameBarWidget(widgetArgs, Window.Current.CoreWindow, rootFrame);
                ConfigureWindowCloseHandling(true);

                // The SDK holds the frame. Do not retain the SDK object in
                // that same frame's navigation history after the page detaches.
                rootFrame.Navigate(typeof(KillConfirmWidgetPage));
                _widgetPage = rootFrame.Content as KillConfirmWidgetPage;
                _closingWidget = null;
                Window.Current.Activate();
                Log("Widget window activated.");
            }
            catch (Exception ex)
            {
                ShowFallback("Widget activation failed", ex);
            }
        }

        private Frame CreateRootFrame()
        {
            var rootFrame = new Frame
            {
                HorizontalAlignment = HorizontalAlignment.Stretch,
                VerticalAlignment = VerticalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Stretch,
                VerticalContentAlignment = VerticalAlignment.Stretch
            };
            rootFrame.NavigationFailed += OnNavigationFailed;
            return rootFrame;
        }

        private static void ApplySettingsWindowTitle()
        {
            try
            {
                ApplicationView.GetForCurrentView().Title = SettingsWindowTitle;
            }
            catch (Exception ex)
            {
                Log("Failed to apply settings window title: " + ex.Message);
            }
        }

        private void OnNavigationFailed(object sender, NavigationFailedEventArgs e)
        {
            throw new InvalidOperationException("Failed to load page " + e.SourcePageType.FullName, e.Exception);
        }

        private void ConfigureWindowCloseHandling(bool isWidget)
        {
            try { if (_lifetimeWindow != null) _lifetimeWindow.Closed -= OnCurrentWindowClosed; }
            catch (Exception ex) { LogCrash("Previous window already closed: " + ex.HResult); }
            _lifetimeWindow = Window.Current;
            _lifetimeWindow.Closed += OnCurrentWindowClosed;
            _currentWindowIsWidget = isWidget;

            if (_systemNavigationPreview != null)
            {
                try { _systemNavigationPreview.CloseRequested -= OnWindowCloseRequested; }
                catch (Exception ex) { LogCrash("Previous preview already closed: " + ex.HResult); }
            }

            try
            {
                _systemNavigationPreview = SystemNavigationManagerPreview.GetForCurrentView();
                _systemNavigationPreview.CloseRequested += OnWindowCloseRequested;
            }
            catch (Exception ex)
            {
                _systemNavigationPreview = null;
                Log("Close-request preview unavailable: " + ex.Message);
            }
        }

        private async void OnWindowCloseRequested(
            object sender,
            SystemNavigationCloseRequestedPreviewEventArgs e)
        {
            if (_systemNavigationPreview == null || !ReferenceEquals(sender, _systemNavigationPreview)) return;
            if (_currentWindowIsWidget)
            {
                // The host may skip CloseRequested. If it does provide a
                // deferral, release the lease while the view is still valid.
                // Leave Handled false so Game Bar remains in charge of closing.
                var page = _widgetPage;
                if (page == null) return;
                var widgetDeferral = e.GetDeferral();
                try
                {
                    WriteLog("R21 widget close: requested");
                    page.DetachWidgetRuntime();
                    _closingWidget = _closingWidget ?? page.ShutdownCompanionAsync();
                    await Task.WhenAny(_closingWidget, Task.Delay(500));
                }
                catch (Exception ex)
                {
                    LogCrash("Widget close request: " + ex.HResult);
                }
                finally
                {
                    widgetDeferral.Complete();
                }
                return;
            }
            if (Services.CloseBehaviorSettingsStore.KeepRunningAfterSettingsClose)
            {
                return;
            }

            e.Handled = true;
            var deferral = e.GetDeferral();
            try
            {
                if (!await RequestFullExitAsync())
                {
                    await ShutdownCompanionFromCurrentFrameAsync();
                    Application.Current.Exit();
                }
            }
            finally
            {
                deferral.Complete();
            }
        }

        private void OnCurrentWindowClosed(object sender, CoreWindowEventArgs e)
        {
            // An older Window may deliver Closed after the replacement view
            // has activated. Never detach the new widget or its service lease.
            if (_lifetimeWindow == null || !ReferenceEquals(sender, _lifetimeWindow)) return;
            var window = _lifetimeWindow;
            _lifetimeWindow = null;
            var preview = _systemNavigationPreview;
            _systemNavigationPreview = null;
            try { window.Closed -= OnCurrentWindowClosed; }
            catch (Exception ex) { LogCrash("Window close unsubscribe: " + ex.HResult); }
            try { if (preview != null) preview.CloseRequested -= OnWindowCloseRequested; }
            catch (Exception ex) { LogCrash("Preview close unsubscribe: " + ex.HResult); }
            // Closed has no deferral. Do not post an async continuation to a
            // disappearing CoreWindow, or resolve Window.Current after close.
            if (_currentWindowIsWidget)
            {
                // Never start an HTTP/WinRT operation from Closed. Suspension
                // has its own deferral; otherwise the companion observes PID exit.
                var page = _widgetPage;
                _widgetPage = null;
                try { page?.DetachWidgetRuntime(); }
                catch (Exception ex) { LogCrash("Widget close detach: " + ex.HResult); }
                finally { _gameBarWidget = null; }
                WriteLog(_closingWidget == null ? "R22 widget close: detached (host close)"
                                                : "R22 widget close: detached (preview)");
                return;
            }
            if (!_currentWindowIsWidget && !Services.CloseBehaviorSettingsStore.KeepRunningAfterSettingsClose)
                _ = RequestFullExitAsync();
        }

        internal static async Task<bool> RequestFullExitAsync()
        {
            if (Interlocked.CompareExchange(ref _fullExitLaunchStarted, 1, 0) != 0)
            {
                return true;
            }

            bool launched = await TryRequestFullExitFromServiceAsync();
            if (!launched)
            {
                launched = await KillConfirmWidgetPage.TryLaunchFullTrustHelperAsync(
                    KillConfirmWidgetPage.ExitAllParameterGroupId);
            }
            if (!launched)
            {
                Interlocked.Exchange(ref _fullExitLaunchStarted, 0);
            }
            return launched;
        }

        private static async Task<bool> TryRequestFullExitFromServiceAsync()
        {
            try
            {
                using (var client = await Services.LocalServiceAuth.CreateHttpClientAsync())
                using (var content = new HttpStringContent(string.Empty))
                using (var response = await client.PostAsync(
                    Services.LocalServiceEndpoints.Build("/exit-all"),
                    content))
                {
                    return response.IsSuccessStatusCode;
                }
            }
            catch (Exception ex)
            {
                Log("Full exit through companion failed: " + ex.Message);
                return false;
            }
        }

        private async void OnSuspending(object sender, SuspendingEventArgs e)
        {
            var deferral = e.SuspendingOperation.GetDeferral();
            try
            {
                // Suspending is the last reliable callback UWP receives during
                // normal app shutdown. Always release this process's service
                // lease; the companion also watches the PID for crash/kill cases.
                var release = _closingWidget;
                // A different Game Bar view may have replaced this view.
                // Its service lease belongs to this PID too.
                if (_widgetPage == null && KillConfirmWidgetPage.HasWidgetClient) return;
                if (_currentWindowIsWidget)
                {
                    // Last-window suspension can arrive without Closed.
                    var page = _widgetPage;
                    _widgetPage = null;
                    try { page?.DetachWidgetRuntime(); }
                    finally { _gameBarWidget = null; }
                    if (release == null)
                    {
                        release = page != null
                            ? page.ShutdownCompanionAsync()
                            : Task.Run(KillConfirmWidgetPage.RequestServiceShutdownAsync);
                        _closingWidget = release;
                    }
                    await Task.WhenAny(release, Task.Delay(750));
                    return;
                }
                await ShutdownCompanionFromCurrentFrameAsync();
            }
            catch (Exception ex) { LogCrash("Suspend cleanup: " + ex.HResult); }
            finally
            {
                deferral.Complete();
            }
        }

        private async System.Threading.Tasks.Task ShutdownCompanionFromCurrentFrameAsync()
        {
            try
            {
                if (Window.Current.Content is Frame frame && frame.Content is KillConfirmWidgetPage page)
                {
                    await page.ShutdownCompanionAsync();
                    return;
                }

                await KillConfirmWidgetPage.RequestServiceShutdownAsync();
            }
            catch (Exception ex)
            {
                Log("Companion shutdown from app failed: " + ex.Message);
            }
        }

       private void OnUnhandledException(object sender, Windows.UI.Xaml.UnhandledExceptionEventArgs e)
       {
            LogCrash("Unhandled exception: " + e.Exception);
           ShowFallback("Unhandled exception", e.Exception);
           e.Handled = true;
       }

       private void ShowFallback(string title, Exception ex)
       {
            LogCrash(title + ": " + ex);

           var panel = new StackPanel
            {
                Margin = new Thickness(24),
                VerticalAlignment = VerticalAlignment.Center
            };
            panel.Children.Add(new TextBlock
            {
                Text = title,
                FontSize = 20,
                Foreground = new SolidColorBrush(Windows.UI.Colors.White)
            });
            panel.Children.Add(new TextBlock
            {
                Text = ex.Message,
                Margin = new Thickness(0, 8, 0, 0),
                TextWrapping = TextWrapping.Wrap,
                Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 190, 210, 230))
            });
            panel.Children.Add(new TextBlock
            {
                Text = "See LocalState\\gamebar-widget.log for details.",
                Margin = new Thickness(0, 8, 0, 0),
                FontSize = 12,
                Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 120, 144, 168))
            });

            Window.Current.Content = new Grid
            {
                Background = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 15, 23, 30)),
                Children = { panel }
            };
            Window.Current.Activate();
        }

       internal static void Log(string message)
       {
           if (!Services.DeveloperModeSettingsStore.IsEnabled)
           {
               return;
           }

            WriteLog(message);
        }

        // Crash and fatal-activation diagnostics must always be captured so users
        // can report them, regardless of developer mode. Routine logs stay gated.
        internal static void LogCrash(string message)
        {
            WriteLog(message);
        }

        private static void WriteLog(string message)
        {
            try
            {
                string folderPath = ApplicationData.Current.LocalFolder.Path;
                Directory.CreateDirectory(folderPath);

                string logPath = Path.Combine(folderPath, RuntimeLogFileName);
                RotateLogIfNeeded(logPath);

                string line = string.Format(
                    "[{0:yyyy-MM-dd HH:mm:ss.fff}] pid={1} {2}{3}",
                    DateTimeOffset.Now,
                    Environment.CurrentManagedThreadId,
                    message,
                    Environment.NewLine);
                File.AppendAllText(logPath, line);
            }
            catch
            {
            }
        }

        private static void RotateLogIfNeeded(string logPath)
        {
            try
            {
                var info = new FileInfo(logPath);
                if (!info.Exists || info.Length <= MaxRuntimeLogBytes)
                {
                    return;
                }

                string oldPath = logPath + ".old";
                if (File.Exists(oldPath))
                {
                    File.Delete(oldPath);
                }

                File.Move(logPath, oldPath);
            }
            catch
            {
            }
        }
    }
}
