using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Windows.Forms;
using InstallLayout = IGoDelivery.Layout;

namespace IGoDelivery
{
    // One native window. The setup package contains its own artwork and needs
    // neither a browser runtime nor a network connection to install.
    sealed class InstallForm : Form
    {
        static readonly Color Ink = Color.FromArgb(33, 37, 41);
        static readonly Color Muted = Color.FromArgb(96, 110, 124);
        static readonly Color Blue = Color.FromArgb(9, 111, 201);
        static readonly Color Red = Color.FromArgb(177, 48, 37);
        static readonly Color Edge = Color.FromArgb(207, 213, 219);
        readonly string local, programs, registered;
        readonly float scale;
        readonly Bitmap logo;
        readonly Label heading, hint, operation, percent, error;
        readonly TextBox location, target;
        readonly Panel settings, progress, complete, footer, input;
        readonly CheckBox login, launch, shortcut;
        readonly Button primary, cancel;
        readonly Meter bar;
        readonly System.Windows.Forms.Timer settle = new System.Windows.Forms.Timer { Interval = 360 };
        InstallLayout paths;
        string resumeWarning;
        bool busy, cancelling, installed;
        public int ExitCode { get; private set; }

        int Px(int value) { return (int)Math.Round(value * scale); }
        T Place<T>(Control parent, T control, int x, int y, int w, int h) where T : Control
        {
            control.SetBounds(Px(x), Px(y), Px(w), Px(h));
            parent.Controls.Add(control);
            return control;
        }

        Label Caption(Control parent, string text, int x, int y, int w, int h, Color color,
            float size = 10f, FontStyle style = FontStyle.Regular, string family = "Microsoft YaHei UI")
        {
            return Place(parent, new Label {
                Text = text, UseMnemonic = false, ForeColor = color, TextAlign = ContentAlignment.MiddleLeft,
                Font = new Font(family, size, style)
            }, x, y, w, h);
        }

        public InstallForm(string local, string programs, string registered, bool startup)
        {
            this.local = local;
            this.programs = programs;
            this.registered = registered;
            ExitCode = 2;
            bool update = registered != null;
            Text = "iGo 安装程序";
            Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
            AutoScaleMode = AutoScaleMode.None;
            using (var g = Graphics.FromHwnd(IntPtr.Zero)) scale = g.DpiX / 96f;
            Font = new Font("Microsoft YaHei UI", 10f);
            ForeColor = Ink;
            BackColor = Color.White;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            StartPosition = FormStartPosition.CenterScreen;
            MaximizeBox = MinimizeBox = false;
            DoubleBuffered = true;
            ClientSize = new Size(Px(540), Px(340));

            using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("iGo.png"))
            using (var image = Image.FromStream(stream))
                logo = new Bitmap(image, Px(64), Px(64));
            heading = Caption(this, "", 114, 17, 395, 36, Ink, 17.5f, FontStyle.Bold);
            Caption(this, "v" + Build.Version + "    ·    Windows x64" +
                (Build.Edition == "含本地词包" ? "    ·    " + Build.Edition : ""),
                115, 54, 390, 22, Muted, 9.5f, FontStyle.Regular, "Segoe UI");

            settings = Place(this, new Panel(), 34, 106, 472, 135);
            Caption(settings, "安装位置", 0, 0, 460, 22, Ink, 10f, FontStyle.Bold);
            input = Place(settings, new Panel(), 0, 30, update ? 472 : 379, 36);
            location = Place(input, new TextBox {
                Text = registered ?? InstallLayout.DefaultLocation(local), BorderStyle = BorderStyle.None,
                ReadOnly = update, Multiline = true, WordWrap = true, AcceptsReturn = false,
                BackColor = Color.White, ForeColor = Ink, AccessibleName = "安装位置",
                Font = new Font("Microsoft YaHei UI", 10f)
            }, 11, 8, update ? 450 : 357, 22);
            input.Paint += PaintPath;
            input.Click += delegate { location.Focus(); };
            location.GotFocus += delegate { input.Invalidate(); };
            location.LostFocus += delegate { input.Invalidate(); };
            if (!update)
            {
                var browse = Place(settings, new ActionButton("浏览", false), 388, 30, 84, 36);
                browse.Click += Browse;
                location.Leave += delegate { location.Text = InstallLayout.NewInstallPath(location.Text); };
            }
            hint = Caption(settings, "", 0, 71, 472, 22, Muted, 9.25f);
            login = Place(settings, new Option("登录 Windows 时在后台启动", startup), 0, 109, 350, 25);
            location.TextChanged += delegate { UpdateLocation(); };

            progress = Place(this, new Panel { Visible = false }, 34, 106, 472, 135);
            operation = Caption(progress, "", 0, 5, 385, 25, Ink, 10f, FontStyle.Bold);
            percent = Caption(progress, "", 385, 5, 87, 25, Blue, 11f, FontStyle.Bold, "Segoe UI");
            percent.TextAlign = ContentAlignment.MiddleRight;
            bar = Place(progress, new Meter(), 0, 45, 472, 8);
            progress.Paint += delegate(object sender, PaintEventArgs e) {
                DrawFolder(e.Graphics, Px(1), Px(73), Px(17), Muted);
            };
            target = Place(progress, new TextBox {
                ReadOnly = true, TabStop = false, BorderStyle = BorderStyle.None, BackColor = Color.White,
                Multiline = true, WordWrap = true, ForeColor = Muted, AccessibleName = "目标目录",
                Font = new Font("Microsoft YaHei UI", 9.5f)
            }, 26, 72, 446, 60);

            complete = Place(this, new Panel { Visible = false }, 34, 106, 472, 135);
            launch = Place(complete, new Option("立即打开 iGo", true), 0, 3, 280, 25);
            shortcut = Place(complete, new Option("创建桌面快捷方式", false), 0, 40, 280, 25);
            Caption(complete, "运行时，按", 0, 88, 70, 24, Muted, 9.25f);
            int left = 73;
            foreach (var key in new[] { "Ctrl", "+", "Shift", "+", "空格" })
            {
                int width = key == "+" ? 19 : key == "Ctrl" ? 34 : 41;
                var label = Caption(complete, key, left, 88, width, 24, Muted, 9f);
                label.TextAlign = ContentAlignment.MiddleCenter;
                if (key != "+") label.Paint += PaintKey;
                left += width;
            }
            Caption(complete, "呼出 iGo", left + 5, 88, 120, 24, Muted, 9.25f);

            error = Caption(this, "", 34, 248, 472, 0, Red, 9.5f);
            error.Visible = false;
            footer = Place(this, new Panel { BackColor = Color.FromArgb(246, 248, 250) }, 0, 269, 540, 71);
            footer.Paint += delegate(object sender, PaintEventArgs e) {
                using (var line = new Pen(Color.FromArgb(232, 237, 241)))
                    e.Graphics.DrawLine(line, 0, 0, footer.Width, 0);
            };
            Caption(footer, "\uE77B", 26, 17, 19, 36, Muted, 10f, FontStyle.Regular, "Segoe MDL2 Assets");
            Caption(footer, "仅当前用户", 47, 17, 145, 36, Muted, 9.25f);
            primary = Place(footer, new ActionButton("", true), 406, 17, 108, 36);
            cancel = Place(footer, new ActionButton("取消", false), 302, 17, 94, 36);
            primary.Click += delegate { if (installed) Finish(); else BeginInstall(); };
            cancel.Click += delegate { Close(); };
            settle.Tick += delegate { settle.Stop(); ShowComplete(); };
            ShowSettings(null);
            Shown += delegate { UpdateLocation(); primary.Focus(); };
        }

        void ShowSettings(string message)
        {
            busy = cancelling = false;
            progress.Visible = false;
            settings.Visible = true;
            bool update = registered != null;
            heading.Text = update ? "更新或修复 iGo" : "安装 iGo";
            primary.Text = update ? "更新或修复" : "安装";
            cancel.Left = Px(302);
            cancel.Enabled = primary.Visible = true;
            AcceptButton = primary;
            UpdateLocation();
            if (message != null) ShowError(message);
        }

        void ResizeWindow(int extra)
        {
            error.Top = Px(248) + extra;
            footer.Top = Px(269) + extra + (error.Visible ? error.Height : 0);
            ClientSize = new Size(Px(540), footer.Bottom);
            if (Visible && Bottom > Screen.FromControl(this).WorkingArea.Bottom)
                Top = Math.Max(Screen.FromControl(this).WorkingArea.Top, Screen.FromControl(this).WorkingArea.Bottom - Height);
        }

        void ShowError(string message)
        {
            error.Text = message;
            error.Height = error.GetPreferredSize(new Size(error.Width, 0)).Height + Px(8);
            error.Visible = true;
            ResizeWindow(installed ? 0 : settings.Height - Px(135));
        }

        void UpdateLocation()
        {
            error.Visible = false;
            string preview = InstallLayout.NewInstallPath(location.Text);
            hint.Text = registered != null ? "运行中的 iGo 会自动退出，更新后在后台继续计时。" :
                preview != location.Text && preview.EndsWith(@"\iGo", StringComparison.OrdinalIgnoreCase) &&
                TextRenderer.MeasureText("将安装到 " + preview, hint.Font).Width <= hint.Width ?
                    "将安装到 " + preview : "选择父目录后，安装时会自动创建 iGo 文件夹。";
            if (!location.IsHandleCreated) return;
            // Measure wrapped lines in the actual native edit control, including CJK fallback.
            int lines = Math.Max(0, location.GetLineFromCharIndex(location.TextLength));
            int step = location.Font.Height;
            int second = location.GetFirstCharIndexFromLine(1);
            if (second > 0) step = Math.Max(step, location.GetPositionFromCharIndex(second).Y -
                location.GetPositionFromCharIndex(0).Y);
            int extra = Math.Min(lines, 10) * step;
            settings.Height = Px(135) + extra;
            input.Height = Px(36) + extra;
            location.Height = Px(22) + extra;
            hint.Top = Px(71) + extra;
            login.Top = Px(109) + extra;
            ResizeWindow(extra);
        }

        void Browse(object sender, EventArgs e)
        {
            using (var picker = new FolderBrowserDialog {
                Description = "选择安装目录。安装时会在其中创建 iGo 文件夹。", ShowNewFolderButton = true })
            {
                string start = local;
                try { start = InstallLayout.FromInput(local, programs, location.Text).Install; }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
                while (!String.IsNullOrEmpty(start) && !Directory.Exists(start)) start = Path.GetDirectoryName(start);
                picker.SelectedPath = start ?? "";
                if (picker.ShowDialog(this) == DialogResult.OK)
                    location.Text = InstallLayout.NewInstallPath(picker.SelectedPath);
            }
        }

        void BeginInstall()
        {
            if (busy) return;
            try
            {
                paths = registered == null ? InstallLayout.FromInput(local, programs, location.Text) :
                    new InstallLayout(local, programs, registered);
            }
            catch (Exception e)
            {
                ShowError(e.Message);
                location.Focus();
                return;
            }
            bool startup = login.Checked;
            busy = true;
            AcceptButton = null;
            settings.Visible = primary.Visible = error.Visible = false;
            heading.Text = registered == null ? "正在安装 iGo" : "正在更新或修复 iGo";
            SetProgress(0, "正在准备安装…");
            progress.Visible = true;
            target.Text = paths.Install;
            int extra = Math.Max(0, target.GetLineFromCharIndex(target.TextLength) - 2) * Px(22);
            target.Height = Px(60) + extra;
            progress.Height = Px(135) + extra;
            cancel.Left = Px(420);
            ResizeWindow(extra);
            Refresh();
            // Keep COM shortcut creation on an STA and all control access on the UI thread.
            var worker = new Thread(Install);
            worker.SetApartmentState(ApartmentState.STA);
            worker.Start(startup);
        }

        void Install(object startup)
        {
            try
            {
                resumeWarning = Setup.Install(paths, registered, (bool)startup, (value, action) => {
                    bool stop = (bool)Invoke(new Func<bool>(() => {
                        if (cancelling) return true;
                        if (value >= 94) cancel.Enabled = false;
                        SetProgress(value, action);
                        return false;
                    }));
                    if (stop) throw new OperationCanceledException();
                });
                BeginInvoke(new Action(() => {
                    SetProgress(100, "安装完成");
                    settle.Start();
                }));
            }
            catch (Exception ex)
            {
                BeginInvoke(new Action(() => {
                    bool cancelled = ex is OperationCanceledException;
                    ExitCode = cancelled ? 2 : 1;
                    ShowSettings(cancelled ? null : ex.Message);
                }));
            }
        }

        void SetProgress(int value, string text)
        {
            operation.Text = text;
            percent.Text = value + "%";
            bar.Value = value;
            bar.Invalidate();
        }

        void ShowComplete()
        {
            ExitCode = 0;
            installed = true;
            busy = false;
            cancel.Visible = progress.Visible = false;
            heading.Text = registered == null ? "安装完成" : "更新或修复完成";
            complete.Visible = true;
            primary.Text = "完成";
            primary.Visible = true;
            AcceptButton = primary;
            ResizeWindow(0);
            if (resumeWarning != null) ShowError(resumeWarning);
            Invalidate();
            primary.Focus();
        }

        void Finish()
        {
            try
            {
                Setup.Complete(paths, shortcut.Checked, launch.Checked);
                Close();
            }
            catch (Exception ex)
            {
                ShowError(ex.Message + " 可取消对应选项后再点「完成」。");
            }
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (busy)
            {
                e.Cancel = true;
                if (cancel.Enabled)
                {
                    cancelling = true;
                    cancel.Enabled = false;
                    operation.Text = "正在取消并还原…";
                }
            }
            base.OnFormClosing(e);
        }

        protected override bool ProcessDialogKey(Keys keyData)
        {
            if (keyData != Keys.Escape) return base.ProcessDialogKey(keyData);
            Close();
            return true;
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                settle.Dispose();
                if (logo != null) logo.Dispose();
            }
            base.Dispose(disposing);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var g = e.Graphics;
            g.DrawImageUnscaled(logo, Px(34), Px(16));
            if (!installed) return;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.FillEllipse(Brushes.White, Px(77), Px(58), Px(26), Px(26));
            using (var fill = new SolidBrush(Color.FromArgb(22, 132, 82)))
                g.FillEllipse(fill, Px(80), Px(61), Px(20), Px(20));
            DrawTick(g, Px(81), Px(62), Px(18));
        }

        static void Rounded(Graphics g, int width, int height, float radius, Color color, Color edge)
        {
            using (var shape = new GraphicsPath())
            using (var border = new Pen(edge))
            using (var fill = new SolidBrush(color))
            {
                float d = radius * 2;
                shape.AddArc(.5f, .5f, d, d, 180, 90);
                shape.AddArc(width - d - 1.5f, .5f, d, d, 270, 90);
                shape.AddArc(width - d - 1.5f, height - d - 1.5f, d, d, 0, 90);
                shape.AddArc(.5f, height - d - 1.5f, d, d, 90, 90);
                shape.CloseFigure();
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.FillPath(fill, shape);
                g.DrawPath(border, shape);
            }
        }

        void PaintPath(object sender, PaintEventArgs e)
        {
            Rounded(e.Graphics, input.Width, input.Height, Px(5), Color.White, Edge);
            using (var line = new Pen(location.Focused ? Blue : Color.FromArgb(145, 154, 164),
                location.Focused ? Px(2) : 1))
                e.Graphics.DrawLine(line, Px(4), input.Height - 2, input.Width - Px(5), input.Height - 2);
        }

        void PaintKey(object sender, PaintEventArgs e)
        {
            var label = (Label)sender;
            Rounded(e.Graphics, label.Width, label.Height, Px(4), Color.FromArgb(249, 250, 251), Edge);
            TextRenderer.DrawText(e.Graphics, label.Text, label.Font, label.ClientRectangle, Muted,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
        }

        static void DrawTick(Graphics g, int x, int y, int size)
        {
            using (var pen = new Pen(Color.White, size * .12f))
                g.DrawLines(pen, new[] { new PointF(x + size * .22f, y + size * .5f),
                    new PointF(x + size * .42f, y + size * .7f), new PointF(x + size * .79f, y + size * .3f) });
        }

        static void DrawFolder(Graphics g, int x, int y, int size, Color ink)
        {
            var state = g.Save();
            g.TranslateTransform(x, y);
            g.ScaleTransform(size / 20f, size / 20f);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (var pen = new Pen(ink, 1.4f) { LineJoin = LineJoin.Round })
            {
                g.DrawLines(pen, new[] { new Point(1, 17), new Point(1, 3), new Point(8, 3),
                    new Point(10, 6), new Point(17, 6), new Point(17, 9) });
                g.DrawPolygon(pen, new[] { new Point(1, 17), new Point(4, 9),
                    new Point(19, 9), new Point(16, 17) });
            }
            g.Restore(state);
        }

        sealed class ActionButton : Button
        {
            readonly bool accent;
            public ActionButton(string text, bool accent)
            {
                this.accent = accent;
                Text = text;
                FlatStyle = FlatStyle.Flat;
                FlatAppearance.BorderSize = 0;
                UseVisualStyleBackColor = false;
                DoubleBuffered = true;
            }

            protected override void OnPaint(PaintEventArgs e)
            {
                var g = e.Graphics;
                g.Clear(Parent.BackColor);
                bool hover = Enabled && ClientRectangle.Contains(PointToClient(MousePosition));
                Color color = accent ? (hover ? Color.FromArgb(24, 124, 213) : Blue) :
                    (hover ? Color.FromArgb(242, 246, 250) : Color.White);
                if (Capture && hover) color = ControlPaint.Dark(color, .06f);
                Rounded(g, Width, Height, Height / 6f, color, accent ? Blue : Edge);
                Color ink = Enabled ? (accent ? Color.White : Ink) : SystemColors.GrayText;
                var rect = ClientRectangle;
                if (Text == "浏览")
                {
                    DrawFolder(g, Height / 3, Height / 4, Height / 2, ink);
                    rect.X += Height * 2 / 3;
                    rect.Width -= rect.X;
                }
                TextRenderer.DrawText(g, Text, Font, rect, ink, TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter);
                if (Focused && ShowFocusCues)
                    ControlPaint.DrawFocusRectangle(g, Rectangle.Inflate(ClientRectangle, -4, -4), ink, color);
            }
        }

        sealed class Option : CheckBox
        {
            public Option(string text, bool value)
            {
                Text = text;
                Checked = value;
                DoubleBuffered = true;
            }
            protected override void OnPaint(PaintEventArgs e)
            {
                var g = e.Graphics;
                int size = (int)Math.Round(Height * .72);
                g.Clear(BackColor);
                g.TranslateTransform(0, (Height - size) / 2);
                Rounded(g, size, size, size / 5f, Checked ? Blue : Color.White, Checked ? Blue : Color.SlateGray);
                if (Checked) DrawTick(g, 0, 0, size);
                g.ResetTransform();
                var rect = new Rectangle(size + Height * 2 / 5, 0, Width - size - Height * 2 / 5, Height);
                TextRenderer.DrawText(g, Text, Font, rect, Ink, TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
                if (Focused && ShowFocusCues) ControlPaint.DrawFocusRectangle(g, rect);
            }
        }

        sealed class Meter : Control
        {
            public int Value;
            public Meter() { DoubleBuffered = true; AccessibleRole = AccessibleRole.ProgressBar; AccessibleName = "安装进度"; }
            protected override void OnPaint(PaintEventArgs e)
            {
                var g = e.Graphics;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                foreach (int percent in new[] { 100, Value })
                {
                    if (percent <= 0) continue;
                    var color = percent == Value ? Blue : Color.FromArgb(229, 235, 241);
                    using (var pen = new Pen(color, Height - 1) { StartCap = LineCap.Round, EndCap = LineCap.Round })
                        g.DrawLine(pen, Height / 2f, Height / 2f, Height / 2f + (Width - Height) * percent / 100f, Height / 2f);
                }
            }
        }
    }
}
