using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Windows.Forms;
using Microsoft.Win32;

// LiteHub-Setup.exe: per-user installer (no admin). The release zip is embedded as the resource "payload.zip".
//   Setup.exe            install with a small window
//   Setup.exe /S         silent install        (/D=C:\path picks the folder, /NODESKTOP skips the desktop shortcut)
//   Setup.exe /uninstall remove it             (add /S to skip questions; /KEEPDATA is the default in silent mode)
static class Setup
{
    const string App = "LiteHub";
    static readonly string UninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\" + App;

    static string Arg(string[] a, string prefix)
    {
        foreach (string s in a) if (s.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) return s.Substring(prefix.Length).Trim('"');
        return null;
    }
    static bool Has(string[] a, string flag) { return Array.Exists(a, delegate(string s) { return s.Equals(flag, StringComparison.OrdinalIgnoreCase); }); }

    static string DefaultDir { get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", App); } }
    static string StartMenuLink { get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), App + ".lnk"); } }
    static string DesktopLink { get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), App + ".lnk"); } }

    [STAThread]
    static int Main(string[] args)
    {
        bool silent = Has(args, "/S");
        if (!silent) Application.EnableVisualStyles();
        try
        {
            if (Has(args, "/uninstall")) return Uninstall(silent);
            string dir = SafeDir(Arg(args, "/D=") ?? DefaultDir);
            if (silent)
            {
                Install(dir, !Has(args, "/NODESKTOP"));
                if (Has(args, "/RUN")) Process.Start(Path.Combine(dir, App + ".exe"));   // used by the in-app updater
                return 0;
            }
            Application.EnableVisualStyles();
            Application.Run(new SetupForm(dir));
            return 0;
        }
        catch (Exception ex)
        {
            if (!silent) MessageBox.Show(ex.Message, App + " Setup");
            return 1;
        }
    }

    // Never install straight into a folder that already holds other files:
    // an existing LiteHub install (update) or an empty folder is used as it is, anything else gets a "LiteHub" subfolder.
    public static string SafeDir(string dir)
    {
        dir = Path.GetFullPath(dir);
        if (!Directory.Exists(dir) || File.Exists(Path.Combine(dir, App + ".exe")) || Directory.GetFileSystemEntries(dir).Length == 0) return dir;
        return Path.Combine(dir, App);
    }

    public static void Install(string dir, bool desktop)
    {
        foreach (Process p in Process.GetProcessesByName(App)) { try { p.Kill(); p.WaitForExit(5000); } catch (Exception) { } }
        Directory.CreateDirectory(dir);
        string root = Path.GetFullPath(dir) + Path.DirectorySeparatorChar;
        using (Stream res = Assembly.GetExecutingAssembly().GetManifestResourceStream("payload.zip"))
        using (ZipArchive zip = new ZipArchive(res))
            foreach (ZipArchiveEntry e in zip.Entries)
            {
                string target = Path.GetFullPath(Path.Combine(dir, e.FullName));
                if (!target.StartsWith(root, StringComparison.OrdinalIgnoreCase)) continue;   // never write outside the install folder
                if (e.FullName.EndsWith("/")) { Directory.CreateDirectory(target); continue; }
                Directory.CreateDirectory(Path.GetDirectoryName(target));
                using (Stream src = e.Open()) using (FileStream dst = File.Create(target)) src.CopyTo(dst);
            }
        // left behind by LiteHub 1.x when updating over it
        foreach (string old in new string[] { "Microsoft.Web.WebView2.Core.dll", "Microsoft.Web.WebView2.WinForms.dll" }) { try { File.Delete(Path.Combine(dir, old)); } catch (Exception) { } }
        string exe = Path.Combine(dir, App + ".exe");
        string uninstaller = Path.Combine(dir, "Uninstall.exe");
        File.Copy(Assembly.GetExecutingAssembly().Location, uninstaller, true);
        Link(StartMenuLink, exe, dir);
        if (desktop) Link(DesktopLink, exe, dir);
        string ver = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);   // the exe carries no version resource
        using (RegistryKey k = Registry.CurrentUser.CreateSubKey(UninstallKey))
        {
            k.SetValue("DisplayName", App); k.SetValue("DisplayVersion", ver); k.SetValue("Publisher", "Ahmed Hussein"); k.SetValue("URLInfoAbout", "https://github.com/Ebnhussein/LiteHub");
            k.SetValue("InstallLocation", dir); k.SetValue("DisplayIcon", exe);
            k.SetValue("UninstallString", "\"" + uninstaller + "\" /uninstall");
            k.SetValue("NoModify", 1, RegistryValueKind.DWord); k.SetValue("NoRepair", 1, RegistryValueKind.DWord);
        }
    }

    static void Link(string path, string target, string workDir)
    {
        Type t = Type.GetTypeFromProgID("WScript.Shell");
        object sh = Activator.CreateInstance(t);
        object lnk = t.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, sh, new object[] { path });
        Type lt = lnk.GetType();
        lt.InvokeMember("TargetPath", BindingFlags.SetProperty, null, lnk, new object[] { target });
        lt.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, lnk, new object[] { workDir });
        lt.InvokeMember("IconLocation", BindingFlags.SetProperty, null, lnk, new object[] { target + ",0" });
        lt.InvokeMember("Save", BindingFlags.InvokeMethod, null, lnk, null);
    }

    static bool LinkInto(string path, string dir)
    {
        if (!File.Exists(path)) return false;
        Type t = Type.GetTypeFromProgID("WScript.Shell");
        object lnk = t.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, Activator.CreateInstance(t), new object[] { path });
        string target = lnk.GetType().InvokeMember("TargetPath", BindingFlags.GetProperty, null, lnk, null) as string;
        return !string.IsNullOrEmpty(target) && target.StartsWith(Path.GetFullPath(dir), StringComparison.OrdinalIgnoreCase);
    }

    // Undo what LiteHub itself registered (only if it still points into this install folder): start with Windows and the WhatsApp link handler.
    static void Unregister(string dir)
    {
        string full = Path.GetFullPath(dir);
        using (RegistryKey run = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run", true))
            if (run != null && (run.GetValue(App) as string ?? "").IndexOf(full, StringComparison.OrdinalIgnoreCase) >= 0) run.DeleteValue(App, false);
        const string wa = @"Software\Classes\whatsapp";
        string cmd, prev;
        using (RegistryKey k = Registry.CurrentUser.OpenSubKey(wa + @"\shell\open\command")) cmd = k == null ? null : k.GetValue("") as string;
        if (cmd == null || cmd.IndexOf(full, StringComparison.OrdinalIgnoreCase) < 0) return;
        using (RegistryKey k = Registry.CurrentUser.OpenSubKey(wa)) prev = k.GetValue("LiteHubPrev") as string;
        if (prev == null || prev.IndexOf(App, StringComparison.OrdinalIgnoreCase) >= 0) { Registry.CurrentUser.DeleteSubKeyTree(wa, false); return; }   // nothing (or only another LiteHub copy) was there before us
        using (RegistryKey k = Registry.CurrentUser.OpenSubKey(wa, true))
        {
            using (RegistryKey c = k.CreateSubKey(@"shell\open\command")) c.SetValue("", prev);
            k.DeleteValue("LiteHubPrev");
        }
    }

    // Deletes only the named files under dir, then the folders that left empty. Anything else stays.
    public static void RemoveFiles(string dir, System.Collections.Generic.IEnumerable<string> names, string skip)
    {
        string root = Path.GetFullPath(dir).TrimEnd('\\') + "\\";
        var folders = new System.Collections.Generic.List<string>();
        foreach (string name in names)
        {
            string f = Path.GetFullPath(Path.Combine(root, name));
            if (!f.StartsWith(root, StringComparison.OrdinalIgnoreCase)) continue;
            for (string d = Path.GetDirectoryName(f); d.Length > root.Length; d = Path.GetDirectoryName(d)) if (!folders.Contains(d)) folders.Add(d);
            if (f.Equals(skip, StringComparison.OrdinalIgnoreCase) || f.EndsWith("\\")) continue;
            try { File.Delete(f); } catch (Exception) { }
        }
        folders.Sort(delegate(string a, string b) { return b.Length - a.Length; });   // deepest first
        folders.Add(root);
        foreach (string d in folders) { try { Directory.Delete(d, false); } catch (Exception) { } }   // fails unless empty
    }

    // What Install put there: the payload, plus Uninstall.exe.
    static System.Collections.Generic.List<string> Installed()
    {
        var names = new System.Collections.Generic.List<string> { "Uninstall.exe" };
        using (Stream res = Assembly.GetExecutingAssembly().GetManifestResourceStream("payload.zip"))
        using (ZipArchive zip = new ZipArchive(res))
            foreach (ZipArchiveEntry e in zip.Entries) names.Add(e.FullName);
        return names;
    }

    static int Uninstall(bool silent)
    {
        string dir = null;
        using (RegistryKey k = Registry.CurrentUser.OpenSubKey(UninstallKey)) if (k != null) dir = k.GetValue("InstallLocation") as string;
        if (string.IsNullOrEmpty(dir)) dir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
        bool wipe = false;
        if (!silent)
            using (SetupDialog q = new SetupDialog("Remove " + App, "Remove " + App + " from this PC?", "Also delete my accounts, logins and settings (this cannot be undone)", "Remove", "Cancel"))
            {
                if (q.ShowDialog() != DialogResult.OK) return 0;
                wipe = q.Checked;
            }
        foreach (Process p in Process.GetProcessesByName(App)) { try { p.Kill(); p.WaitForExit(5000); } catch (Exception) { } }
        foreach (string f in new string[] { StartMenuLink, DesktopLink }) { try { if (LinkInto(f, dir)) File.Delete(f); } catch (Exception) { } }   // only our own shortcuts
        Registry.CurrentUser.DeleteSubKeyTree(UninstallKey, false);
        try { Unregister(dir); } catch (Exception) { }
        if (wipe)
        {
            try { Directory.Delete(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), App), true); } catch (Exception) { }
            if (File.Exists(Path.Combine(dir, "portable.txt"))) { try { Directory.Delete(Path.Combine(dir, "data"), true); File.Delete(Path.Combine(dir, "portable.txt")); } catch (Exception) { } }
        }
        // this exe lives in the folder being cleared: let a helper delete it once we have exited
        string me = Assembly.GetExecutingAssembly().Location;
        RemoveFiles(dir, Installed(), me);
        if (me.StartsWith(Path.GetFullPath(dir), StringComparison.OrdinalIgnoreCase))
            Process.Start(new ProcessStartInfo("cmd.exe", "/c ping -n 3 127.0.0.1 >nul & del /f /q \"" + me + "\" & rmdir \"" + dir + "\"") { CreateNoWindow = true, UseShellExecute = false, WorkingDirectory = Path.GetTempPath() });
        if (!silent) using (SetupDialog done = new SetupDialog(App + " removed", App + " was removed from this PC." + (wipe ? "" : Environment.NewLine + "Your accounts and settings were kept for a later install."), null, "Close", null)) done.ShowDialog();
        return 0;
    }
}

class SetupForm : Form
{
    public SetupForm(string dir)
    {
        Text = "LiteHub Setup"; ClientSize = new Size(460, 250); FormBorderStyle = FormBorderStyle.FixedDialog; MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen; Font = new Font("Segoe UI", 9.5f);
        BackColor = Color.FromArgb(29, 28, 41); ForeColor = Color.White;
        try { Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); } catch (Exception) { }
        PictureBox logo = new PictureBox(); logo.SetBounds(24, 22, 48, 48); logo.SizeMode = PictureBoxSizeMode.Zoom;
        try { logo.Image = new Icon(Icon, 48, 48).ToBitmap(); } catch (Exception) { }
        Label t = new Label(); t.Text = "LiteHub"; t.Font = new Font("Segoe UI Semibold", 18f); t.SetBounds(84, 22, 340, 34); t.AutoSize = false;
        Label sub = new Label(); sub.Text = "All your web accounts in one light window."; sub.ForeColor = Color.FromArgb(176, 174, 196); sub.SetBounds(86, 56, 340, 22);
        Label where = new Label(); where.Text = "Install to:  " + dir; where.SetBounds(24, 98, 330, 22); where.AutoEllipsis = true;
        Button browse = new Button(); browse.Text = "Browse..."; browse.SetBounds(356, 94, 80, 28); browse.FlatStyle = FlatStyle.Flat; browse.BackColor = Color.FromArgb(52, 50, 72); browse.ForeColor = Color.White;
        browse.FlatAppearance.BorderSize = 0; browse.Cursor = Cursors.Hand;
        browse.Click += delegate
        {
            using (FolderBrowserDialog fb = new FolderBrowserDialog())
            {
                fb.Description = "Choose where to install LiteHub"; fb.SelectedPath = dir;
                if (fb.ShowDialog(this) == DialogResult.OK) { dir = Setup.SafeDir(fb.SelectedPath); where.Text = "Install to:  " + dir; }
            }
        };
        CheckBox desk = new CheckBox(); desk.Text = "Create a desktop shortcut"; desk.Checked = true; desk.SetBounds(24, 126, 300, 24);
        CheckBox run = new CheckBox(); run.Text = "Start LiteHub when setup finishes"; run.Checked = true; run.SetBounds(24, 152, 300, 24);
        Button go = new Button(); go.Text = "Install"; go.SetBounds(330, 200, 106, 32); go.FlatStyle = FlatStyle.Flat; go.BackColor = Color.FromArgb(91, 84, 232); go.ForeColor = Color.White;
        go.FlatAppearance.BorderSize = 0; go.Cursor = Cursors.Hand;
        go.Click += delegate
        {
            go.Enabled = false; go.Text = "Installing...";
            try
            {
                Setup.Install(dir, desk.Checked);
                if (run.Checked) Process.Start(Path.Combine(dir, "LiteHub.exe"));
                Close();
            }
            catch (Exception ex) { MessageBox.Show(ex.Message, "LiteHub Setup"); go.Enabled = true; go.Text = "Install"; }
        };
        Controls.AddRange(new Control[] { logo, t, sub, where, browse, desk, run, go });
    }
}

// Message box in the same look as the installer window: logo, text, an optional tick box and one or two buttons.
class SetupDialog : Form
{
    readonly CheckBox box;
    public bool Checked { get { return box != null && box.Checked; } }

    public SetupDialog(string title, string text, string check, string ok, string cancel)
    {
        Text = title; FormBorderStyle = FormBorderStyle.FixedDialog; MaximizeBox = false; MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen; Font = new Font("Segoe UI", 9.5f);
        BackColor = Color.FromArgb(29, 28, 41); ForeColor = Color.White;
        ClientSize = new Size(440, check == null ? 170 : 226);
        try { Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); } catch (Exception) { }
        PictureBox logo = new PictureBox(); logo.SetBounds(24, 24, 44, 44); logo.SizeMode = PictureBoxSizeMode.Zoom;
        try { logo.Image = new Icon(Icon, 48, 48).ToBitmap(); } catch (Exception) { }
        Label msg = new Label(); msg.Text = text; msg.Font = new Font("Segoe UI Semibold", 11.5f); msg.SetBounds(86, 24, 334, 70); msg.AutoSize = false;
        Controls.Add(logo); Controls.Add(msg);
        if (check != null)
        {
            box = new CheckBox(); box.Text = check; box.SetBounds(86, 104, 334, 48); box.ForeColor = Color.FromArgb(255, 176, 128);
            Controls.Add(box);
        }
        int y = ClientSize.Height - 54;
        Button yes = new Button(); yes.Text = ok; yes.SetBounds(ClientSize.Width - 24 - 112, y, 112, 34); yes.FlatStyle = FlatStyle.Flat;
        yes.BackColor = check != null ? Color.FromArgb(214, 69, 65) : Color.FromArgb(91, 84, 232); yes.ForeColor = Color.White;
        yes.FlatAppearance.BorderSize = 0; yes.Cursor = Cursors.Hand; yes.DialogResult = DialogResult.OK;
        Controls.Add(yes); AcceptButton = yes;
        if (cancel != null)
        {
            Button no = new Button(); no.Text = cancel; no.SetBounds(yes.Left - 10 - 100, y, 100, 34); no.FlatStyle = FlatStyle.Flat;
            no.BackColor = Color.FromArgb(52, 50, 72); no.ForeColor = Color.White; no.FlatAppearance.BorderSize = 0; no.Cursor = Cursors.Hand; no.DialogResult = DialogResult.Cancel;
            Controls.Add(no); CancelButton = no;
        }
    }
}
