# Regenerates crates/np-app/assets/icons/icon.ico and icon_small.ico from a
# square-ish master logo image. The mark (everything above the wordmark) is
# auto-cropped to its content bounds with a small margin, then downscaled into
# classic 32bpp ICO frames that CreateIconFromResourceEx can load directly.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/make_app_icons.ps1 `
#       -Source assets/branding/neatpane-logo.jpg
param(
    [string]$Source = "assets/branding/neatpane-logo.jpg",
    [string]$OutDir = "crates/np-app/assets/icons",
    [string]$PreviewPath = ""
)
$ErrorActionPreference = "Stop"

Add-Type -ReferencedAssemblies System.Drawing @"
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

public static class AppIconGen
{
    // A pixel belongs to the artwork when it is bright or clearly saturated;
    // the dark backdrop and its vignette stay below both thresholds.
    private static bool IsContent(byte r, byte g, byte b)
    {
        int max = Math.Max(r, Math.Max(g, b));
        int min = Math.Min(r, Math.Min(g, b));
        int sat = max - min;
        // Only the colored glass mark counts; the light-gray "NeatPane"
        // wordmark below it is nearly achromatic and must stay out.
        return max >= 110 && sat >= 35;
    }

    public static Rectangle FindMarkBounds(string path)
    {
        using (var bmp = new Bitmap(path))
        {
            int w = bmp.Width;
            int h = bmp.Height;
            // The wordmark sits at the bottom; keep it out of the icon crop.
            int limit = (int)(h * 0.92);
            var rect = new Rectangle(0, 0, w, h);
            var data = bmp.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format24bppRgb);
            try
            {
                int stride = data.Stride;
                byte[] row = new byte[stride];
                int minX = w, minY = h, maxX = -1, maxY = -1;
                for (int y = 0; y < limit; y++)
                {
                    Marshal.Copy(IntPtr.Add(data.Scan0, y * stride), row, 0, stride);
                    for (int x = 0; x < w; x++)
                    {
                        int o = x * 3;
                        if (!IsContent(row[o + 2], row[o + 1], row[o]))
                            continue;
                        if (x < minX) minX = x;
                        if (x > maxX) maxX = x;
                        if (y < minY) minY = y;
                        if (y > maxY) maxY = y;
                    }
                }
                if (maxX < 0)
                    throw new InvalidOperationException("no logo content found");
                return Rectangle.FromLTRB(minX, minY, maxX + 1, maxY + 1);
            }
            finally
            {
                bmp.UnlockBits(data);
            }
        }
    }

    public static Rectangle SquareCrop(Rectangle bounds, int width, int height, double marginRatio)
    {
        int side = (int)Math.Ceiling(Math.Max(bounds.Width, bounds.Height) * (1.0 + marginRatio));
        side = Math.Min(side, Math.Min(width, height));
        int cx = bounds.Left + bounds.Width / 2;
        int cy = bounds.Top + bounds.Height / 2;
        int left = cx - side / 2;
        int top = cy - side / 2;
        left = Math.Max(0, Math.Min(left, width - side));
        top = Math.Max(0, Math.Min(top, height - side));
        return new Rectangle(left, top, side, side);
    }

    public static Bitmap LoadCrop(string path, Rectangle crop)
    {
        using (var src = new Bitmap(path))
        {
            var bmp = new Bitmap(crop.Width, crop.Height, PixelFormat.Format32bppArgb);
            using (var g = Graphics.FromImage(bmp))
            {
                g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.CompositingQuality = CompositingQuality.HighQuality;
                g.DrawImage(src, new Rectangle(0, 0, crop.Width, crop.Height), crop, GraphicsUnit.Pixel);
            }
            return bmp;
        }
    }

    public static Bitmap Resize(Bitmap src, int size)
    {
        var bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.CompositingQuality = CompositingQuality.HighQuality;
            g.Clear(Color.Transparent);
            g.DrawImage(src, new Rectangle(0, 0, size, size));
        }
        if (size <= 64)
            Sharpen(bmp);
        return bmp;
    }

    // Small downscales of a soft, glowy logo turn mushy; a mild unsharp mask
    // keeps the N/P strokes readable in tray and title-bar sizes.
    private static void Sharpen(Bitmap bmp)
    {
        int w = bmp.Width;
        int h = bmp.Height;
        var rect = new Rectangle(0, 0, w, h);
        var data = bmp.LockBits(rect, ImageLockMode.ReadWrite, PixelFormat.Format32bppArgb);
        try
        {
            int stride = data.Stride;
            byte[] src = new byte[stride * h];
            Marshal.Copy(data.Scan0, src, 0, src.Length);
            byte[] dst = (byte[])src.Clone();
            for (int y = 1; y < h - 1; y++)
            {
                for (int x = 1; x < w - 1; x++)
                {
                    int o = y * stride + x * 4;
                    for (int c = 0; c < 3; c++)
                    {
                        int center = src[o + c];
                        int sum = src[o + c - stride] + src[o + c + stride]
                                + src[o + c - 4] + src[o + c + 4];
                        int v = center * 5 - sum;
                        dst[o + c] = (byte)(v < 0 ? 0 : (v > 255 ? 255 : v));
                    }
                }
            }
            Marshal.Copy(dst, 0, data.Scan0, dst.Length);
        }
        finally
        {
            bmp.UnlockBits(data);
        }
    }

    private static byte[] BuildDibFrame(Bitmap bmp)
    {
        int w = bmp.Width;
        int h = bmp.Height;
        int xorSize = w * h * 4;
        int maskStride = ((w + 31) / 32) * 4;
        int maskSize = maskStride * h;
        var ms = new MemoryStream();
        var bw = new BinaryWriter(ms);
        bw.Write((uint)40);              // biSize
        bw.Write(w);                     // biWidth
        bw.Write(h * 2);                 // biHeight: XOR + AND
        bw.Write((ushort)1);             // biPlanes
        bw.Write((ushort)32);            // biBitCount
        bw.Write((uint)0);               // biCompression = BI_RGB
        bw.Write((uint)(xorSize + maskSize));
        bw.Write(0); bw.Write(0); bw.Write(0); bw.Write(0);
        var data = bmp.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try
        {
            byte[] row = new byte[w * 4];
            for (int y = h - 1; y >= 0; y--)
            {
                Marshal.Copy(IntPtr.Add(data.Scan0, y * data.Stride), row, 0, row.Length);
                bw.Write(row);
            }
        }
        finally
        {
            bmp.UnlockBits(data);
        }
        bw.Write(new byte[maskSize]);    // 1bpp AND mask: alpha channel does the work
        bw.Flush();
        return ms.ToArray();
    }

    public static void WriteIco(Bitmap master, int[] sizes, string path)
    {
        var frames = new List<byte[]>();
        foreach (int size in sizes)
        {
            using (var frame = Resize(master, size))
                frames.Add(BuildDibFrame(frame));
        }
        using (var fs = File.Create(path))
        using (var bw = new BinaryWriter(fs))
        {
            bw.Write((ushort)0);
            bw.Write((ushort)1);
            bw.Write((ushort)frames.Count);
            int offset = 6 + 16 * frames.Count;
            for (int i = 0; i < frames.Count; i++)
            {
                int size = sizes[i];
                bw.Write((byte)(size >= 256 ? 0 : size));
                bw.Write((byte)(size >= 256 ? 0 : size));
                bw.Write((byte)0);
                bw.Write((byte)0);
                bw.Write((ushort)1);
                bw.Write((ushort)32);
                bw.Write((uint)frames[i].Length);
                bw.Write((uint)offset);
                offset += frames[i].Length;
            }
            foreach (var frame in frames)
                bw.Write(frame);
        }
    }
}
"@

$sourcePath = (Resolve-Path $Source).Path
$outPath = Join-Path (Get-Location) $OutDir
New-Item -ItemType Directory -Force -Path $outPath | Out-Null

Add-Type -AssemblyName System.Drawing
$img = New-Object System.Drawing.Bitmap $sourcePath
$width = $img.Width
$height = $img.Height
$img.Dispose()

$bounds = [AppIconGen]::FindMarkBounds($sourcePath)
$crop = [AppIconGen]::SquareCrop($bounds, $width, $height, 0.08)
"source: ${width}x${height}"
"mark bounds: $($bounds.Left),$($bounds.Top),$($bounds.Right),$($bounds.Bottom)"
"crop: $($crop.Left),$($crop.Top),$($crop.Width)x$($crop.Height)"

$master = [AppIconGen]::LoadCrop($sourcePath, $crop)
try {
    [AppIconGen]::WriteIco($master, [int[]]@(16, 20, 24, 32, 40, 48, 64, 128, 256), (Join-Path $outPath "icon.ico"))
    [AppIconGen]::WriteIco($master, [int[]]@(16, 20, 24, 32, 40, 48, 64), (Join-Path $outPath "icon_small.ico"))
    if ($PreviewPath -ne "") {
        $preview = [AppIconGen]::Resize($master, 256)
        $preview.Save((Join-Path (Get-Location) $PreviewPath), [System.Drawing.Imaging.ImageFormat]::Png)
        $preview.Dispose()
    }
}
finally {
    $master.Dispose()
}

Get-ChildItem $outPath | Select-Object Name, Length | Format-Table -AutoSize
