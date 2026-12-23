# Prints the loudest sound that a process and its children gave to Windows in a while.
param([int]$Process, [int]$Milliseconds = 1500)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Enumerator {}
[ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IEnumerator { int A(); [PreserveSig] int GetDefault(int flow, int role, out IDevice device); }
[ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IDevice { [PreserveSig] int Activate(ref Guid id, int context, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); }
[ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IManager { int A(); int B(); [PreserveSig] int GetSessions(out ISessions list); }
[ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface ISessions { [PreserveSig] int GetCount(out int n); [PreserveSig] int GetSession(int i, [MarshalAs(UnmanagedType.IUnknown)] out object s); }
[ComImport, Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface ISession { int a(); int b(); int c(); int d(); int e(); int f(); int g(); int h(); int i(); int j(); int k(); [PreserveSig] int GetProcess(out uint id); }
[ComImport, Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMeter { [PreserveSig] int GetPeak(out float peak); }
public static class Peak { public static float Of(uint[] ids) {
  IDevice device; ((IEnumerator)new Enumerator()).GetDefault(0, 1, out device); if (device == null) return -1;
  var guid = typeof(IManager).GUID; object o; device.Activate(ref guid, 23, IntPtr.Zero, out o);
  ISessions list; ((IManager)o).GetSessions(out list); int n; list.GetCount(out n); float best = 0;
  for (int i = 0; i < n; i++) { object s; list.GetSession(i, out s); uint p; ((ISession)s).GetProcess(out p);
    if (Array.IndexOf(ids, p) >= 0) { float v; ((IMeter)s).GetPeak(out v); best = Math.Max(best, v); } }
  return best; } }
'@
$all = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId)
[uint32[]]$ids = @($Process) + @($all | Where-Object ParentProcessId -eq $Process | ForEach-Object ProcessId)
$end = (Get-Date).AddMilliseconds($Milliseconds); [double]$best = 0
while ((Get-Date) -lt $end) { $best = [Math]::Max($best, [double][Peak]::Of($ids)); Start-Sleep -Milliseconds 30 }
'{0:F4}' -f $best
