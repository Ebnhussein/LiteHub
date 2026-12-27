using System;
using System.IO;

// Run by build.ps1: uninstall removes what was installed and nothing else.
static class SetupTest
{
    static int Main()
    {
        string dir = Path.Combine(Path.GetTempPath(), "litehub-setup-test-" + Guid.NewGuid().ToString("N"));
        foreach (string f in new string[] { "LiteHub.exe", "assets\\ui.html", "assets\\mine.txt", "holiday.jpg", "data\\apps.txt" })
        {
            Directory.CreateDirectory(Path.GetDirectoryName(Path.Combine(dir, f)));
            File.WriteAllText(Path.Combine(dir, f), "x");
        }
        Directory.CreateDirectory(Path.Combine(dir, "empty"));
        Setup.RemoveFiles(dir, new string[] { "LiteHub.exe", "assets\\ui.html", "empty\\", "..\\outside.txt" }, null);
        bool ok = !File.Exists(Path.Combine(dir, "LiteHub.exe")) && !File.Exists(Path.Combine(dir, "assets\\ui.html")) && !Directory.Exists(Path.Combine(dir, "empty"))
            && File.Exists(Path.Combine(dir, "assets\\mine.txt")) && File.Exists(Path.Combine(dir, "holiday.jpg")) && File.Exists(Path.Combine(dir, "data\\apps.txt"));
        Directory.Delete(dir, true);
        Console.WriteLine(ok ? "setup test ok" : "setup test FAILED");
        return ok ? 0 : 1;
    }
}
