param([string]$Exe, [string]$Ico = "$PSScriptRoot\pshop.ico")
# 用 Windows 官方 API (UpdateResource) 把 pshop.ico 写入 exe 资源（RT_ICON + RT_GROUP_ICON），无需 rc.exe
Add-Type @"
using System; using System.Runtime.InteropServices; using System.IO;
public static class IconEmbed {
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr BeginUpdateResourceW(string file, bool del);
  [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool UpdateResourceW(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] data, int size);
  [DllImport("kernel32.dll", SetLastError=true)] static extern bool EndUpdateResourceW(IntPtr h, bool discard);
  public static string Run(string exe, string ico) {
    byte[] b = File.ReadAllBytes(ico);
    int n = BitConverter.ToUInt16(b, 4);
    var imgs = new byte[n][];
    var grp = new MemoryStream();
    var w = new BinaryWriter(grp);
    w.Write((ushort)0); w.Write((ushort)1); w.Write((ushort)n);
    for (int i = 0; i < n; i++) {
      int o = 6 + i * 16;
      uint bytes = BitConverter.ToUInt32(b, o + 8);
      uint off = BitConverter.ToUInt32(b, o + 12);
      byte[] img = new byte[bytes];
      Array.Copy(b, off, img, 0, bytes);
      imgs[i] = img;
      w.Write(b[o]); w.Write(b[o+1]); w.Write(b[o+2]); w.Write(b[o+3]);
      w.Write(BitConverter.ToUInt16(b, o+4)); w.Write(BitConverter.ToUInt16(b, o+6));
      w.Write(bytes); w.Write((ushort)(i + 1));
    }
    w.Flush();
    IntPtr h = BeginUpdateResourceW(exe, false);
    if (h == IntPtr.Zero) return "BeginUpdateResource failed " + Marshal.GetLastWin32Error();
    for (int i = 0; i < n; i++) {
      if (!UpdateResourceW(h, (IntPtr)3, (IntPtr)(i + 1), 1033, imgs[i], imgs[i].Length)) { EndUpdateResourceW(h, true); return "UpdateResource icon failed " + Marshal.GetLastWin32Error(); }
    }
    byte[] g = grp.ToArray();
    if (!UpdateResourceW(h, (IntPtr)14, (IntPtr)1, 1033, g, g.Length)) { EndUpdateResourceW(h, true); return "UpdateResource group failed " + Marshal.GetLastWin32Error(); }
    if (!EndUpdateResourceW(h, false)) return "EndUpdateResource failed " + Marshal.GetLastWin32Error();
    return "ok " + n + " icons";
  }
}
"@
Write-Output ([IconEmbed]::Run($Exe, $Ico))