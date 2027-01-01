using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Graphics.Canvas;
using Microsoft.Graphics.Canvas.UI.Xaml;
using KillConfirmGameBar.Services;
using Windows.Foundation;
using Windows.Graphics.Imaging;
using Windows.Storage;
using Windows.Storage.Streams;
using Windows.UI;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;

namespace KillConfirmGameBar.Controls
{
    public sealed partial class KillConfirmAnimation : UserControl
    {
        private KillEvent _pendingCodeDraw;
        internal void TraceLowerSurface(KillEvent value)
        {
            SpriteCanvas.AfterNextDraw = () => R17WidgetTrace.Record("surface_lower", value);
        }
        private bool _rapidCodeEntry;

        private string CodeLayer => _currentCodeAsset?.Action == "lastkill"
            || _currentCodeAsset?.Action == "firstkill" || _currentCodeAsset?.Action == "assist"
                ? "badge" : "main";

        private void FinishCodeDraw(string stage)
        {
            KillEvent source = _pendingCodeDraw;
            if (source == null) return;
            _pendingCodeDraw = null;
            R17WidgetTrace.Record(stage + CodeLayer, source);
        }

        private async void PlayInternal(Func<IProgress<int>, Task<AnimationAsset>> assetLoader, bool showLoading = true,
            AnimationAsset cachedAsset = null, KillEvent codeEvent = null)
        {
            _customSequencePlaying = false;
            int resourceGeneration = _resourceGeneration;
            _contentSizedViewport = false;
            _isBattlefield1CompactLayoutActive = false;
            ResetBattlefield5ScrollingState();
            ResetBattlefield4HudState();
            ResetBattlefield2042HudState();
            _isCalabiyauActive = false;
            ResetBattlefield6HudState();
            ResetSanguoshaState();
            ResetTitanfall2State();
            ResetWarThunderState();
            ResetRdr2State();
            ResetCod2022State();
            ResetLeagueOfLegendsState();
            ResetPubgHudState();
            ResetDeltaForceHudState();
            ResetDoubaoState();
            ResetDagoujiaoState();
            ResetOverwatchState();
            ResetApexFeedState();
            ResetModernWarfare2019State();
            int token = ++_playToken;
            bool isLoading = true;
            var progress = new Progress<int>(value =>
            {
                if (showLoading && isLoading && token == _playToken)
                {
                    ShowLoadingProgress(value);
                }
            });

            try
            {
                if (showLoading) _ = ShowLoadingProgressIfStillLoadingAsync(token, progress);
                AnimationAsset asset = cachedAsset;
                if (asset == null)
                {
                    await PreloadGate.WaitAsync();
                    bool loadingAsset = false;
                    try
                    {
                        if (resourceGeneration != _resourceGeneration || token != _playToken)
                        {
                            if (codeEvent != null) R17WidgetTrace.Record("cf_skip_wait", codeEvent);
                            return;
                        }
                        loadingAsset = true;
                        asset = await assetLoader(progress);
                    }
                    finally
                    {
                        if (loadingAsset && resourceGeneration != _resourceGeneration)
                        {
                            ReleaseAllAnimationResourceCaches();
                        }
                        PreloadGate.Release();
                    }
                }

                if (token != _playToken || resourceGeneration != _resourceGeneration)
                {
                    if (codeEvent != null) R17WidgetTrace.Record("cf_skip_load", codeEvent);
                    return;
                }

                isLoading = false;
                FinishCodeDraw("cf_replaced_");
                // A second mark arriving during the entry flash needs a legible
                // first frame. Do not delay the event or queue older animations.
                _rapidCodeEntry = codeEvent != null && _currentCodeAsset != null
                    && _playbackClock.IsRunning && _playbackClock.ElapsedMilliseconds < 275;
                _timer.Stop();
                _currentMetadata = asset.Metadata;
                _currentCodeAsset = asset.CodeAsset;
                _pendingCodeDraw = codeEvent;
                _currentValorantAsset = asset.ValorantAsset;
                _currentBattlefieldAsset = asset.BattlefieldAsset;
                _currentCsolAsset = asset.CsolAsset;
                _currentFrame = 0;

                ApplyViewportSize(asset.Metadata.FrameWidth, asset.Metadata.FrameHeight);

                HideLoadingProgress();
                Visibility = Visibility.Visible;
                double samplingFps = _currentCodeAsset != null && _mainAnimationStyle == 2
                    ? Math.Max(30, Math.Min(60, _targetPlaybackFps)) : FrameSequenceFps;
                _timer.Interval = TimeSpan.FromMilliseconds(1000.0 / samplingFps);
                _playbackClock.Restart();
                if (codeEvent != null) R17WidgetTrace.Record("cf_start_" + CodeLayer, codeEvent);
                ShowFrame(0);
                _timer.Start();
            }
            catch (Exception ex)
            {
                isLoading = false;
                // An old cold load can fail after a newer cache hit is already
                // drawing. It no longer owns this viewport or the loading UI.
                if (token != _playToken || resourceGeneration != _resourceGeneration)
                {
                    if (codeEvent != null) R17WidgetTrace.Record("cf_skip_stale_error", codeEvent);
                    return;
                }
                App.Log("Animation asset load/playback failed: " + ex);
                if (codeEvent != null) R17WidgetTrace.Record("cf_error", codeEvent);
                _pendingCodeDraw = null;
                HideLoadingProgress();
                Visibility = Visibility.Collapsed;
            }
        }

        private async Task ShowLoadingProgressIfStillLoadingAsync(int token, IProgress<int> progress)
        {
            await Task.Delay(LoadingIndicatorDelayMs);
            if (token == _playToken)
            {
                progress?.Report(0);
            }
        }

    }
}
