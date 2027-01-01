using System;
using Microsoft.Graphics.Canvas;
using Microsoft.Graphics.Canvas.UI.Xaml;
using Windows.UI;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.UI.Xaml.Media;

namespace KillConfirmGameBar.Controls
{
    // Game Bar can destroy the XAML root before Win2D receives Unloaded.
    // In the widget, own just a drawing surface, not CanvasControl's window
    // registrations. Keep CanvasControl for the ordinary settings previews.
    internal sealed class WidgetSurface
    {
        private readonly Grid _host;
        private readonly CanvasControl _preview;
        private readonly Image _image;
        private Action<CanvasDrawingSession> _draw;
        private CanvasImageSource _source;
        private float _width, _height, _dpi;
        private bool _queued, _dirty, _retried;
        internal Action AfterNextDraw { get; set; }

        internal double Width { set => _host.Width = value; }
        internal double Height { set => _host.Height = value; }

        internal WidgetSurface(Grid host, Action<CanvasDrawingSession> draw)
        {
            _host = host;
            _draw = draw;
            if ((Application.Current as App)?.ActiveGameBarWidget == null)
            {
                _preview = new CanvasControl { ClearColor = Colors.Transparent };
                _preview.Draw += DrawPreview;
                host.Children.Add(_preview);
                return;
            }

            _image = new Image { Stretch = Stretch.Fill, IsHitTestVisible = false };
            host.Children.Add(_image);
            host.Loaded += Loaded;
            host.Unloaded += Unloaded;
            host.SizeChanged += SizeChanged;
        }

        private void DrawPreview(CanvasControl sender, CanvasDrawEventArgs args)
            => _draw?.Invoke(args.DrawingSession);

        private void Loaded(object sender, RoutedEventArgs args)
        {
            if (_dirty) Invalidate();
        }

        private void SizeChanged(object sender, SizeChangedEventArgs args)
        {
            if (_dirty || _source != null) Invalidate();
        }

        private void Unloaded(object sender, RoutedEventArgs args)
        {
            CancelDraw();
            if (_source != null) _dirty = true;
            _image.Source = null;
            _source = null;
        }

        internal void Invalidate()
        {
            if (_draw == null) return;
            if (_preview != null) { _preview.Invalidate(); return; }
            _dirty = true;
            if (_queued || !_host.IsLoaded) return;
            CompositionTarget.Rendering += Render;
            _queued = true;
        }

        private void CancelDraw()
        {
            if (!_queued) return;
            _queued = false;
            CompositionTarget.Rendering -= Render;
        }

        private void Render(object sender, object args)
        {
            CancelDraw();
            if (_draw == null || !_host.IsLoaded) return;
            float width = (float)(double.IsNaN(_host.Width) ? _host.ActualWidth : _host.Width);
            float height = (float)(double.IsNaN(_host.Height) ? _host.ActualHeight : _host.Height);
            if (!(width > 0 && height > 0)) return;
            _dirty = false;
            try
            {
                float dpi = 96f * (float)(_host.XamlRoot?.RasterizationScale ?? 1);
                if (_source == null || width != _width || height != _height || dpi != _dpi)
                {
                    _source = new CanvasImageSource(CanvasDevice.GetSharedDevice(), width, height, dpi);
                    _width = width;
                    _height = height;
                    _dpi = dpi;
                    _image.Source = _source;
                }
                using (var session = _source.CreateDrawingSession(Colors.Transparent))
                    _draw(session);
                _retried = false;
                var callback = AfterNextDraw;
                AfterNextDraw = null;
                callback?.Invoke();
            }
            catch (Exception ex)
            {
                _source = null;
                if (_retried || _draw == null) return;
                _retried = true;
                App.LogCrash("Widget surface draw: " + ex.HResult);
                Invalidate();
            }
        }

        internal void Detach()
        {
            if (_draw == null) return;
            _draw = null;
            AfterNextDraw = null;
            if (_preview != null)
            {
                _preview.Draw -= DrawPreview;
                _preview.RemoveFromVisualTree();
                return;
            }
            _host.Loaded -= Loaded;
            _host.Unloaded -= Unloaded;
            _host.SizeChanged -= SizeChanged;
            Unloaded(null, null);
        }
    }
}
