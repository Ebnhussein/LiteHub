# Draws the logo into assets\logo.ico and stamps it into the exe given (the Rust toolchain here has no resource compiler).
param([string]$Exe)
Add-Type -AssemblyName System.Drawing
$root = Split-Path $PSScriptRoot
$sizes = 16, 24, 32, 48, 64, 256
$pngs = foreach ($n in $sizes) {
    $b = New-Object Drawing.Bitmap $n, $n
    $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'; $g.ScaleTransform($n / 40, $n / 40)
    function Get-Round($x, $y, $w, $h, $r) {
        $p = New-Object Drawing.Drawing2D.GraphicsPath; $d = 2 * $r
        $p.AddArc($x, $y, $d, $d, 180, 90); $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
        $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90); $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90); $p.CloseFigure(); $p
    }
    $grad = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.PointF 0, 0), (New-Object Drawing.PointF 40, 40), ([Drawing.Color]::FromArgb(91, 91, 230)), ([Drawing.Color]::FromArgb(168, 85, 247))
    $g.FillPath($grad, (Get-Round 0 0 40 40 10))
    foreach ($q in @(8.5, 9, 14, 22, 255), @(25, 9, 7, 9.5, 191), @(25, 21.5, 7, 9.5, 115)) {
        $white = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb($q[4], 255, 255, 255))
        $g.FillPath($white, (Get-Round $q[0] $q[1] $q[2] $q[3] 3))
    }
    $ms = New-Object IO.MemoryStream; $b.Save($ms, [Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $b.Dispose()
    , $ms.ToArray()
}
# .ico file and the RT_GROUP_ICON resource share a header; entries end in a file offset or a resource id.
function Get-Directory([switch]$Resource) {
    $ms = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $ms
    $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $w.Write([byte]($sizes[$i] % 256)); $w.Write([byte]($sizes[$i] % 256)); $w.Write([byte]0); $w.Write([byte]0)
        $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]$pngs[$i].Length)
        if ($Resource) { $w.Write([uint16]($i + 1)) } else { $w.Write([uint32]$offset); $offset += $pngs[$i].Length }
    }
    , $ms.ToArray()
}
$ico = New-Object IO.MemoryStream
$head = Get-Directory; $ico.Write($head, 0, $head.Length); foreach ($p in $pngs) { $ico.Write($p, 0, $p.Length) }
[IO.File]::WriteAllBytes("$root\assets\logo.ico", $ico.ToArray())
if (-not $Exe) { return }
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Res {
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr BeginUpdateResource(string file, bool delete);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] data, int len);
  [DllImport("kernel32.dll", SetLastError=true)] public static extern bool EndUpdateResource(IntPtr h, bool discard);
}
'@
$h = [Res]::BeginUpdateResource((Resolve-Path $Exe).Path, $false)
$ok = $h -ne [IntPtr]::Zero
for ($i = 0; $i -lt $sizes.Count; $i++) { $ok = $ok -and [Res]::UpdateResource($h, [IntPtr]3, [IntPtr]($i + 1), 0x409, $pngs[$i], $pngs[$i].Length) }
$group = Get-Directory -Resource
$ok = $ok -and [Res]::UpdateResource($h, [IntPtr]14, [IntPtr]1, 0x409, $group, $group.Length)
if (-not ($ok -and [Res]::EndUpdateResource($h, $false))) { throw "Could not stamp the icon into $Exe" }
