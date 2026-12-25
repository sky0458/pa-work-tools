# Real USER32 pointer qualification of a disposable, ordinary release process.
# This script is deliberately never run on a user's or a self-hosted desktop.
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ARCH -ne 'X64' -or $env:GITHUB_REPOSITORY -cne 'sky0458/pa-work-tools' -or !$env:RUNNER_TEMP) {
    throw 'Pointer qualification is restricted to this repository on a GitHub-hosted Windows runner.'
}

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$summary = Join-Path $repo 'workbench-input-summary.txt'
$lines = [Collections.Generic.List[string]]::new()
function Note([string]$Text) { $lines.Add($Text); Write-Host $Text }
$baseSha = '04ec1c02657648a793a574532d31d6ff12513c4f46da2138da46b7aa6f08fa8f'
$baseZipSha = 'e4761c9cb0d05517e7f69bd90aebc92bea473e4099546212d11a306d989271bc'
$baseExpires = [DateTimeOffset]::Parse('2026-12-30T03:09:36Z')
$baseArtifact = '16957841896'
$siteSha = 'c834bbdeb08238a562114da96a3db24a942f58874df425003d56089c32e1f0ae'
$siteZip = '1023cb311044cbcb663946d6a8ebc7813dbbc6cbd0380ea236a01ed15e44a524'
$siteExpires = [DateTimeOffset]::Parse('2026-12-30T04:50:10Z')
$siteArtifact = '16964400825'
$root = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ("pa-pointer-" + [Guid]::NewGuid().ToString('N')))).FullName

Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class PaColdPointer {
    [StructLayout(LayoutKind.Sequential)] public struct Point {
        public int X, Y;
        public Point(int x, int y) { X=x; Y=y; }
    }
    [StructLayout(LayoutKind.Sequential)] public struct Rect {
        public int Left, Top, Right, Bottom;
        public int Width { get { return Right-Left; } }
        public int Height { get { return Bottom-Top; } }
        public override string ToString() { return String.Format("{0},{1} {2}x{3}", Left, Top, Width, Height); }
    }
    [StructLayout(LayoutKind.Sequential)] public struct Gui {
        public uint Size, Flags;
        public IntPtr Active, Focus, Capture, Menu, MoveSize, Caret;
        public Rect CaretRect;
    }
    [StructLayout(LayoutKind.Sequential)] private struct Mouse {
        public int X, Y;
        public uint Data, Flags, Time;
        public UIntPtr Extra;
    }
    [StructLayout(LayoutKind.Sequential)] private struct Input { public uint Type; public Mouse Mouse; }
    // x64 native INPUT union (keyboard payload at offset 8). CI-only.
    [StructLayout(LayoutKind.Explicit, Size=40)] private struct KeyInput {
        [FieldOffset(0)] public uint Type;
        [FieldOffset(8)] public ushort VirtualKey;
        [FieldOffset(10)] public ushort ScanCode;
        [FieldOffset(12)] public uint Flags;
    }
    [StructLayout(LayoutKind.Explicit, Size=40)] private struct ReleaseInput {
        [FieldOffset(0)] public uint Type;
        [FieldOffset(8)] public ushort VirtualKey;
        [FieldOffset(12)] public uint KeyFlags;
        [FieldOffset(20)] public uint MouseFlags;
    }
    [StructLayout(LayoutKind.Sequential)] private struct Msg {
        public IntPtr Hwnd;
        public uint Message;
        public UIntPtr Wparam;
        public IntPtr Lparam;
        public uint Time;
        public Point Point;
        public uint Private;
    }
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate IntPtr WindowProc(IntPtr hwnd, uint message, UIntPtr w, IntPtr l);
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate bool Enumerate(IntPtr hwnd, IntPtr data);
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] private struct WndClass {
        public uint Style;
        public WindowProc Proc;
        public int ClassExtra, WindowExtra;
        public IntPtr Instance, Icon, Cursor, Brush;
        public string Menu, Name;
    }
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr GetModuleHandle(string name);
    [DllImport("user32.dll")] private static extern IntPtr GetProcessWindowStation();
    [DllImport("user32.dll")] private static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("user32.dll")] private static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] private static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern bool GetUserObjectInformation(IntPtr obj, int index, StringBuilder text, int bytes, out uint needed);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] private static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Enumerate visit, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int cap);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetClassName(IntPtr hwnd, StringBuilder text, int cap);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll", EntryPoint="GetWindowLongPtrW")] private static extern IntPtr WindowFlags(IntPtr hwnd, int index);

    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] private static extern bool ClientToScreen(IntPtr hwnd, ref Point p);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern uint GetDoubleClickTime();
    [DllImport("user32.dll")] private static extern bool GetGUIThreadInfo(uint thread, ref Gui info);
    [DllImport("user32.dll")] private static extern bool GetCursorPos(out Point p);
    [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll", SetLastError=true)]
    private static extern uint SendInput(uint count, Input[] inputs, int bytes);
    [DllImport("user32.dll", EntryPoint="SendInput", SetLastError=true)]
    private static extern uint SendKeyboard(uint count, KeyInput[] inputs, int bytes);
    [DllImport("user32.dll", EntryPoint="SendInput", SetLastError=true)]
    private static extern uint SendReleaseSequence(uint count, ReleaseInput[] inputs, int bytes);
    [DllImport("user32.dll")] private static extern IntPtr GetDC(IntPtr window);
    [DllImport("user32.dll")] private static extern int ReleaseDC(IntPtr window, IntPtr dc);
    [DllImport("gdi32.dll")] private static extern uint GetPixel(IntPtr dc, int x, int y);
    [DllImport("user32.dll")] private static extern int FillRect(IntPtr dc, ref Rect rect, IntPtr brush);
    [DllImport("user32.dll")] private static extern bool ValidateRect(IntPtr hwnd, IntPtr area);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateSolidBrush(uint rgb);
    [DllImport("gdi32.dll")] private static extern bool DeleteObject(IntPtr brush);
    [StructLayout(LayoutKind.Sequential)] private struct ObserveBitmap {
        public uint HeaderSize;
        public int Width,Height;
        public ushort Planes,Bits;
        public uint Compression,SizeImage;
        public int X,Y;
        public uint Used,Important,Colour;
    }
    [DllImport("gdi32.dll")] private static extern IntPtr CreateCompatibleDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern IntPtr CreateDIBSection(IntPtr dc,ref ObserveBitmap info,uint usage,out IntPtr bits,IntPtr section,uint offset);
    [DllImport("gdi32.dll")] private static extern IntPtr SelectObject(IntPtr dc,IntPtr item);
    [DllImport("gdi32.dll")] private static extern bool DeleteDC(IntPtr dc);
    [DllImport("gdi32.dll")] private static extern bool BitBlt(IntPtr dest,int x,int y,int w,int h,IntPtr src,int sx,int sy,uint mode);
    [DllImport("gdi32.dll")] private static extern bool GdiFlush();

    [DllImport("user32.dll",SetLastError=true)] private static extern bool OpenClipboard(IntPtr hwnd);
    [DllImport("user32.dll",SetLastError=true)] private static extern bool EmptyClipboard();
    [DllImport("user32.dll",SetLastError=true)] private static extern bool CloseClipboard();
    [DllImport("user32.dll",SetLastError=true)] private static extern IntPtr SetClipboardData(uint format,IntPtr mem);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] private static extern uint RegisterClipboardFormat(string name);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern IntPtr GlobalAlloc(uint flags,UIntPtr size);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern IntPtr GlobalLock(IntPtr ptr);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern bool GlobalUnlock(IntPtr ptr);
    [DllImport("kernel32.dll",SetLastError=true)] private static extern IntPtr GlobalFree(IntPtr ptr);

    [StructLayout(LayoutKind.Sequential)] private struct ProcessMemoryEx2 {
        public uint Size, Faults;
        public UIntPtr Peak, Resident, PagedPeak, Paged, NonPagedPeak, NonPaged, PageFile, PageFilePeak, Commit, PrivateResident;
        public ulong SharedCommit;
    }
    [DllImport("kernel32.dll", EntryPoint="K32GetProcessMemoryInfo")]
    private static extern bool GetProcessMemoryInfo(IntPtr process, ref ProcessMemoryEx2 info, uint size);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint RegisterWindowMessage(string name);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, UIntPtr w, IntPtr l, uint flags, uint millis, out UIntPtr answer);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern bool PostMessage(IntPtr hwnd, uint msg, UIntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern ushort RegisterClass(ref WndClass cls);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern bool UnregisterClass(string name, IntPtr instance);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr CreateWindowEx(
        uint exStyle, string cls, string name, uint style, int x, int y, int w, int h,
        IntPtr parent, IntPtr menu, IntPtr instance, IntPtr data);
    [DllImport("user32.dll")] private static extern bool DestroyWindow(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern int GetMessage(out Msg msg, IntPtr hwnd, uint min, uint max);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern IntPtr DefWindowProc(IntPtr hwnd, uint msg, UIntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    private static extern bool PeekMessage(out Msg msg, IntPtr hwnd, uint min, uint max, uint remove);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] private static extern IntPtr DispatchMessage(ref Msg msg);

    private static string UserObjectName(IntPtr obj) {
        var name=new StringBuilder(256);
        uint needed;
        return obj!=IntPtr.Zero && GetUserObjectInformation(obj,2,name,512,out needed) ? name.ToString() : "";
    }
    public static void Desktop() {
        using (var self=Process.GetCurrentProcess()) {
            if (self.SessionId==0) throw new InvalidOperationException("session zero has no interactive desktop");
        }
        var input=OpenInputDesktop(0,false,0x0081); // READOBJECTS | WRITEOBJECTS, no desktop switching
        if (input==IntPtr.Zero) throw new InvalidOperationException("input desktop is not available");
        try {
            string own=UserObjectName(GetThreadDesktop(GetCurrentThreadId()));
            string target=UserObjectName(input);
            if (!String.Equals(UserObjectName(GetProcessWindowStation()),"WinSta0",StringComparison.OrdinalIgnoreCase)
                || !String.Equals(own,"Default",StringComparison.OrdinalIgnoreCase) ||
                !String.Equals(own,target,StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("runner thread is not on the default input desktop");
        } finally { CloseDesktop(input); }
    }
    public static IntPtr Find(uint pid, string name, bool byClass, bool visible) {
        IntPtr found=IntPtr.Zero;
        EnumWindows(delegate(IntPtr hwnd,IntPtr _) {
            uint owner;
            if (GetWindowThreadProcessId(hwnd,out owner)==0 || owner!=pid || (visible && !IsWindowVisible(hwnd))) return true;
            var s=new StringBuilder(180);
            int n=byClass?GetClassName(hwnd,s,s.Capacity):GetWindowText(hwnd,s,s.Capacity);
            if(n>0 && s.ToString()==name) { found=hwnd; return false; }
            return true;
        },IntPtr.Zero);
        return found;
    }

    public static IntPtr[] Notes(uint pid) {
        var found=new System.Collections.Generic.List<IntPtr>();
        EnumWindows(delegate(IntPtr hwnd, IntPtr ignored) {
            uint owner;
            if (GetWindowThreadProcessId(hwnd,out owner)==0 || owner!=pid || !IsWindowVisible(hwnd)) return true;
            var text=new StringBuilder(160);
            GetWindowText(hwnd,text,text.Capacity);
            if(text.ToString()=="PA Work Tools · 独立便签") found.Add(hwnd);
            return true;
        },IntPtr.Zero);
        return found.ToArray();
    }
    public static bool Pinned(uint pid, IntPtr hwnd) {
        OwnerThread(pid,hwnd);
        return (WindowFlags(hwnd,-20).ToInt64() & 8L)!=0;
    }
    public static void NotesClick(uint pid, IntPtr hwnd, int x, int y) {
        OwnerThread(pid,hwnd);
        uint dpi=GetDpiForWindow(hwnd);
        if(dpi==0) throw new InvalidOperationException("Notes DPI unavailable");
        Rect client;
        if(!GetClientRect(hwnd,out client)) throw new InvalidOperationException("Notes client unavailable");
        int scaledX=(int)Math.Round(x*dpi/96.0);
        Point p=new Point(x<0 ? client.Right+scaledX:scaledX,(int)Math.Round(y*dpi/96.0));
        if(!ClientToScreen(hwnd,ref p) || WindowFromPoint(p)!=hwnd || Hint(pid,hwnd,p)!=1 || Held())
            throw new InvalidOperationException("Notes gesture must reach the isolated HWND's client area");
        Move(p);
        Thread.Sleep(35);
        var actual=Cursor();
        if(WindowFromPoint(actual)!=hwnd || Hint(pid,hwnd,actual)!=1) throw new InvalidOperationException("Notes cursor did not reach its isolated target");
        bool held=false;
        try { Button(true);held=true;Thread.Sleep(42);Button(false);held=false; }
        finally { if(held) Button(false); }
    }
    public static void ClickOwnedPoint(uint pid,IntPtr hwnd,Point p) {
        OwnerThread(pid,hwnd);
        if(WindowFromPoint(p)!=hwnd || Hint(pid,hwnd,p)!=1 || Held())
            throw new InvalidOperationException("accessible control is not a verified owned client hit");
        Move(p);
        Thread.Sleep(26);
        if(WindowFromPoint(Cursor())!=hwnd || Hint(pid,hwnd,Cursor())!=1)
            throw new InvalidOperationException("pointer no longer reaches the owned control");
        bool down=false;
        try { Button(true);down=true;Thread.Sleep(36);Button(false);down=false; }
        finally { if(down) Button(false); }
    }
    public static void DragBar(uint pid,IntPtr hwnd,string spot) {
        uint dpi=GetDpiForWindow(hwnd);
        Rect client;
        if(dpi==0 || !GetClientRect(hwnd,out client)) throw new InvalidOperationException("bar client missing");
        int x=spot=="left"?4:spot=="right"?client.Right-4:client.Right*2/3;
        var p=ClientPoint(pid,hwnd,x,(int)Math.Round(22*dpi/96.0));
        bool owns=WindowFromPoint(p)==hwnd;
        int hit=Hint(pid,hwnd,p);
        if(!owns || hit!=2 || Held())
            throw new InvalidOperationException(String.Format("bar blank native destination: {0} screen-owner={1} hit={2} dpi={3} client={4} at={5},{6}",
                spot,owns,hit,dpi,client,x,(int)Math.Round(22*dpi/96.0)));
        var before=Frame(hwnd);
        var end=new Point(p.X+(spot=="right"?-22:16),p.Y+12);
        Move(p);
        Thread.Sleep(25);
        if(WindowFromPoint(Cursor())!=hwnd || Hint(pid,hwnd,Cursor())!=2)
            throw new InvalidOperationException("bar drag preflight changed target");
        bool down=false;
        try { Button(true);down=true;Thread.Sleep(42);Move(end);Thread.Sleep(70);Button(false);down=false; }
        finally { if(down) Button(false); }
        var timeout=Stopwatch.StartNew();
        do {
            var after=Frame(hwnd);
            if(Math.Abs(after.Left-before.Left)>8 && Math.Abs(after.Top-before.Top)>5 &&
                after.Width==before.Width && after.Height==before.Height) return;
            Thread.Sleep(12);
        } while(timeout.ElapsedMilliseconds<700);
        throw new InvalidOperationException("real bar movement did not displace the native rect: "+spot);
    }
    public static void TypeNotesWitness(uint pid,IntPtr hwnd) {
        OwnerThread(pid,hwnd);
        if(GetForegroundWindow()!=hwnd || Held()) throw new InvalidOperationException("unowned typing target");
        // Exact inert fixture text on the normal UTF-16 Windows input path.
        foreach(char ch in "**BoldProbe**"){
            var ends=new[]{new KeyInput{Type=1,VirtualKey=0,Flags=4},
                new KeyInput{Type=1,VirtualKey=0,Flags=6}};
            ends[0].ScanCode=(ushort)ch;
            ends[1].ScanCode=(ushort)ch;
            if(SendKeyboard(2,ends,40)!=2) throw new InvalidOperationException("Notes witness input was not enqueued");
        }
    }
    public static void NotesTyping(uint pid,IntPtr hwnd,string text) {
        OwnerThread(pid,hwnd);
        if(GetForegroundWindow()!=hwnd || Held() || KeyHeld(0x11) || text.Length>64)
            throw new InvalidOperationException("unowned or non-neutral Notes typing target");
        foreach(char ch in text){
            if(ch<' ' || ch>'~') throw new InvalidOperationException("fixture ASCII typing only");
            var pair=new[]{new KeyInput{Type=1,ScanCode=(ushort)ch,Flags=4},
                new KeyInput{Type=1,ScanCode=(ushort)ch,Flags=6}};
            if(SendKeyboard(2,pair,40)!=2)throw new InvalidOperationException("fixture character was not sent");
        }
    }
    public static void NotesMenuKey(uint pid,IntPtr hwnd,int vk) {
        OwnerThread(pid,hwnd);
        if(GetForegroundWindow()!=hwnd || Held() || (vk!=0x26&&vk!=0x28&&vk!=0x0d&&vk!=0x1b))
            throw new InvalidOperationException("menu key must target its foreground synthetic HWND");
        if(SendKeyboard(2,new[]{new KeyInput{Type=1,VirtualKey=(ushort)vk},
            new KeyInput{Type=1,VirtualKey=(ushort)vk,Flags=2}},40)!=2)
            throw new InvalidOperationException("actual menu key was not enqueued");
    }
    public static void NotesSpecial(uint pid,IntPtr hwnd,string action) {
        OwnerThread(pid,hwnd);
        if(GetForegroundWindow()!=hwnd || Held() || KeyHeld(0x10) || KeyHeld(0x11) || KeyHeld(0x12))
            throw new InvalidOperationException("unowned or non-neutral Notes key target");
        ushort vk; ushort modifier=0;
        switch(action){
          case "tab": vk=0x09; break;
          case "back-tab": vk=0x09; modifier=0xa0; break;
          case "literal-enter": vk=0x0d; modifier=0xa0; break;
          case "select-left": vk=0x25; modifier=0xa0; break;
          case "select-all": vk=0x41; modifier=0xa2; break;
          case "end": vk=0x23; modifier=0xa2; break;
          case "undo": vk=0x5a; modifier=0xa2; break;
          case "redo": vk=0x59; modifier=0xa2; break;
          case "delete-line": vk=0x44; modifier=0xa2; break;
          default: throw new InvalidOperationException("invalid isolated Notes key");
        }
        var key=new KeyInput{Type=1,VirtualKey=vk};
        var up=new KeyInput{Type=1,VirtualKey=vk,Flags=2};
        var mod=new KeyInput{Type=1,VirtualKey=modifier};
        var modUp=new KeyInput{Type=1,VirtualKey=modifier,Flags=2};
        var batch=modifier==0?new[]{key,up}:new[]{mod,key,up,modUp};
        if(SendKeyboard((uint)batch.Length,batch,40)==batch.Length){
            var settle=Stopwatch.StartNew();
            while(modifier!=0 && KeyHeld(modifier) && settle.ElapsedMilliseconds<250) Thread.Sleep(4);
            if(modifier==0 || !KeyHeld(modifier)) return;
        }
        SendKeyboard((uint)(modifier==0?1:2),modifier==0?new[]{up}:new[]{up,modUp},40);
        throw new InvalidOperationException("Notes key sequence could not complete");
    }
    public static void NotesDrag(uint pid,IntPtr hwnd) {
        OwnerThread(pid,hwnd);
        uint dpi=GetDpiForWindow(hwnd);
        if(dpi==0) throw new InvalidOperationException("Notes DPI unavailable");
        Point p=new Point((int)Math.Round(43*dpi/96.0),(int)Math.Round(21*dpi/96.0));
        if(!ClientToScreen(hwnd,ref p) || WindowFromPoint(p)!=hwnd || Hint(pid,hwnd,p)!=2 || Held())
            throw new InvalidOperationException("Fresh Notes title must be owned USER32 HTCAPTION");
        Rect before=Frame(hwnd);
        Point end=new Point(p.X+31,p.Y+26);
        Move(p);
        Thread.Sleep(32);
        if(WindowFromPoint(Cursor())!=hwnd || Hint(pid,hwnd,Cursor())!=2)
            throw new InvalidOperationException("Notes caption ownership changed before press");
        bool held=false;
        try {
            Button(true); held=true; Thread.Sleep(45); Move(end); Thread.Sleep(85); Button(false); held=false;
        } finally { if(held) Button(false); }
        var wait=Stopwatch.StartNew();
        do {
            var after=Frame(hwnd);
            if (Math.Abs(before.Left-after.Left)>=8 && Math.Abs(before.Top-after.Top)>=8 &&
                before.Width==after.Width && before.Height==after.Height) return;
            Thread.Sleep(8);
        } while(wait.ElapsedMilliseconds<700);
        throw new InvalidOperationException("The Notes title did not enter real native mouse movement");
    }
    public static uint OwnerThread(uint expected, IntPtr hwnd) {
        uint owner;
        uint thread=GetWindowThreadProcessId(hwnd,out owner);
        if (expected==0 || thread==0 || owner!=expected) throw new InvalidOperationException("test HWND is not owned by the isolated child");
        return thread;
    }
    public static Rect Frame(IntPtr hwnd) {
        Rect r;
        if (!GetWindowRect(hwnd,out r)) throw new InvalidOperationException("cannot measure window");
        return r;
    }
    public static Gui Queue(uint thread) {
        var gui=new Gui {Size=(uint)Marshal.SizeOf<Gui>()};
        if(!GetGUIThreadInfo(thread,ref gui)) throw new InvalidOperationException("cannot read owned GUI queue");
        return gui;
    }
    public static UIntPtr Request(uint pid, IntPtr hwnd, uint msg, IntPtr l) {
        return RequestWith(pid,hwnd,msg,0,l);
    }
    public static UIntPtr RequestWith(uint pid, IntPtr hwnd, uint msg, ulong w, IntPtr l) {
        OwnerThread(pid,hwnd);
        UIntPtr answer;
        if (SendMessageTimeout(hwnd,msg,(UIntPtr)w,l,0x0002,900,out answer)==IntPtr.Zero)
            throw new InvalidOperationException("bounded message to owned GUI did not complete");
        return answer;
    }
    public static Point ClientPoint(uint pid, IntPtr hwnd, int x, int y) {
        OwnerThread(pid,hwnd);
        Point p=new Point(x,y);
        Rect client;
        if (!GetClientRect(hwnd,out client) || x<0 || y<0 || x>=client.Right || y>=client.Bottom ||
            !ClientToScreen(hwnd,ref p))
            throw new InvalidOperationException("synthetic client point outside its owned window");
        return p;
    }
    public static void ReleaseInOrder(bool altFirst) {
        if (!Held() || !KeyHeld(0xa4)) throw new InvalidOperationException("expected both fixture inputs held");
        var alt=new ReleaseInput{Type=1,VirtualKey=0xa4,KeyFlags=2};
        var up=new ReleaseInput{Type=0,MouseFlags=4};
        if (SendReleaseSequence(2,altFirst ? new[]{alt,up} : new[]{up,alt},Marshal.SizeOf<ReleaseInput>())!=2)
            throw new InvalidOperationException("batched releases were not accepted");
    }
    public static bool OwnedPixel(uint pid, IntPtr hwnd, int x, int y, int red, int green, int blue) {
        uint dpi=GetDpiForWindow(hwnd);
        if (!IsWindowVisible(hwnd) || dpi==0) return false;
        var p=ClientPoint(pid,hwnd,(int)Math.Round(x*dpi/96.0),(int)Math.Round(y*dpi/96.0));
        if (WindowFromPoint(p)!=hwnd) return false;
        var dc=GetDC(IntPtr.Zero);
        if (dc==IntPtr.Zero) return false;
        uint c;
        try { c=GetPixel(dc,p.X,p.Y); }
        finally { ReleaseDC(IntPtr.Zero,dc); }
        return c!=UInt32.MaxValue && WindowFromPoint(p)==hwnd &&
            Math.Abs((int)(c&255)-red)<=7 && Math.Abs((int)((c>>8)&255)-green)<=7 &&
            Math.Abs((int)((c>>16)&255)-blue)<=7;
    }
    public static string ReadNotesFixture(string path) {
        // The application's autosave uses an atomic rename on Windows.
        // File.ReadAllText / default PS readers deny delete-sharing and
        // can MAKE the autosave fail while this harness polls its result.
        // Keep the same strict content assertion with a non-blocking
        // observer handle. Retry ONLY a transient read-sharing conflict.
        for(int attempt=0;;attempt++){
            try{
                using(var file=new FileStream(path,FileMode.Open,FileAccess.Read,FileShare.ReadWrite|FileShare.Delete))
                using(var reader=new StreamReader(file,new System.Text.UTF8Encoding(false,true),true)){
                    return reader.ReadToEnd();
                }
            }catch(IOException error){
                int reason=error.HResult&65535;
                if(attempt>=3 || (reason!=32&&reason!=33))throw;
                Thread.Sleep(4);
            }
        }
    }
    public static string NotesObserverProof(string directory){
        string original=Path.Combine(directory,"observer-current.txt");
        string next=Path.Combine(directory,"observer-next.txt");
        bool[] blocked=new bool[2];
        try{
            for(int pass=0;pass<2;pass++){
                File.WriteAllText(original,"old");File.WriteAllText(next,"new");
                FileShare share=pass==0?FileShare.Read:FileShare.ReadWrite|FileShare.Delete;
                using(var held=new FileStream(original,FileMode.Open,FileAccess.Read,share))
                using(var reader=new StreamReader(held)){
                    try { File.Move(next,original,true); }
                    catch(Exception error) when(error is IOException || error is UnauthorizedAccessException){
                        int reason=error.HResult&65535;
                        if(reason!=5&&reason!=32&&reason!=33)throw;
                        blocked[pass]=true;
                    }
                    if(reader.ReadToEnd()!="old")throw new InvalidOperationException("open snapshot was modified during replacement");
                    if(!blocked[pass] && ReadNotesFixture(original)!="new")
                        throw new InvalidOperationException("shared observation did not open the new pathname");
                }
                // Legacy Windows rename semantics can reject replacement
                // even when delete-sharing is requested. We never require
                // overriding an existing reader/user's sharing rights.
                if(blocked[pass])File.Move(next,original,true);
                if(ReadNotesFixture(original)!="new")
                    throw new InvalidOperationException("atomic replacement after observer release did not commit the new bytes");
            }
            return "ordinary reader blocks="+blocked[0]+"; delete-shared reader blocks="+blocked[1]+
                "; atomic old/new snapshots and replace after observer release verified";
        }finally{
            if(File.Exists(next))File.Delete(next);
            if(File.Exists(original))File.Delete(original);
        }
    }
    public static int CheckboxInk(uint pid,IntPtr hwnd,int x,int y,int width,int height) {
        OwnerThread(pid,hwnd);
        if(width<12||height<12||width>64||height>64)throw new InvalidOperationException("invalid owned checkbox geometry");
        var dc=GetDC(IntPtr.Zero);
        if(dc==IntPtr.Zero)return -1;
        int value=0;
        try {
            // Only the inner checkbox, excluding border, on our own
            // synthetic note. A real painted tick introduces dark pixels.
            for(int v=height*3/10;v<height*8/10;v++)
                for(int u=width*2/10;u<width*8/10;u++){
                    var p=ClientPoint(pid,hwnd,x+u,y+v);
                    if(WindowFromPoint(p)!=hwnd)return -1;
                    uint c=GetPixel(dc,p.X,p.Y);
                    if(c==UInt32.MaxValue)return -1;
                    int sum=(int)(c&255)+(int)((c>>8)&255)+(int)((c>>16)&255);
                    if(sum<400)value++;
                }
            return value;
        } finally { ReleaseDC(IntPtr.Zero,dc); }
    }
    public static bool PaperColour(uint pid,IntPtr hwnd,byte r,byte g,byte b) {
        OwnerThread(pid,hwnd);
        if(!IsWindowVisible(hwnd)) return false;
        Rect rect;
        var screenOrigin=new Point(0,0);
        if(!GetClientRect(hwnd,out rect) || !ClientToScreen(hwnd,ref screenOrigin) ||
            rect.Width<40 || rect.Height<65 || rect.Width>1536 || rect.Height>1536) return false;
        var witness=new Point(screenOrigin.X+20,screenOrigin.Y+52);
        if(WindowFromPoint(witness)!=hwnd) return false;
        var screen=GetDC(IntPtr.Zero);
        if(screen==IntPtr.Zero) return false;
        IntPtr dc=IntPtr.Zero,bitmap=IntPtr.Zero,previous=IntPtr.Zero;
        try{
            dc=CreateCompatibleDC(screen);
            if(dc==IntPtr.Zero) return false;
            var info=new ObserveBitmap{HeaderSize=40,Width=rect.Width,Height=-rect.Height,Planes=1,Bits=32};
            IntPtr bits;
            bitmap=CreateDIBSection(dc,ref info,0,out bits,IntPtr.Zero,0);
            if(bitmap==IntPtr.Zero || bits==IntPtr.Zero) return false;
            previous=SelectObject(dc,bitmap);
            if(previous==IntPtr.Zero || previous==new IntPtr(-1)) return false;
            // One bounded screen read, then in-memory samples. The previous
            // hundreds of serial GetPixel calls distorted first-paint timing.
            if(!BitBlt(dc,0,0,rect.Width,rect.Height,screen,screenOrigin.X,screenOrigin.Y,0x40cc0020) || !GdiFlush())
                return false;
            int rgb=(r<<16)|(g<<8)|b;
            for(int y=52;y<rect.Bottom-10;y+=11)
                for(int x=20;x<rect.Right-12;x+=13)
                    if((Marshal.ReadInt32(bits,(y*rect.Width+x)*4)&0x00ffffff)==rgb &&
                        WindowFromPoint(new Point(screenOrigin.X+x,screenOrigin.Y+y))==hwnd) return true;
            return false;
        } finally{
            if(previous!=IntPtr.Zero && previous!=new IntPtr(-1)) SelectObject(dc,previous);
            if(bitmap!=IntPtr.Zero) DeleteObject(bitmap);
            if(dc!=IntPtr.Zero) DeleteDC(dc);
            ReleaseDC(IntPtr.Zero,screen);
        }
    }
    public static void PasteInOwnedNote(uint pid,IntPtr note) {
        OwnerThread(pid,note);
        if(GetForegroundWindow()!=note || Held() || KeyHeld(0x11) || KeyHeld(0x23) || KeyHeld(0x56))
            throw new InvalidOperationException("owned Notes clipboard action did not start from neutral focused input");
        var sequence=new[]{
            new KeyInput{Type=1,VirtualKey=0xa2},
            new KeyInput{Type=1,VirtualKey=0x23},
            new KeyInput{Type=1,VirtualKey=0x23,Flags=2},
            new KeyInput{Type=1,VirtualKey=0x56},
            new KeyInput{Type=1,VirtualKey=0x56,Flags=2},
            new KeyInput{Type=1,VirtualKey=0xa2,Flags=2},
        };
        if(SendKeyboard((uint)sequence.Length,sequence,40)==sequence.Length) return;
        SendKeyboard(3,new[]{
            new KeyInput{Type=1,VirtualKey=0x56,Flags=2},
            new KeyInput{Type=1,VirtualKey=0x23,Flags=2},
            new KeyInput{Type=1,VirtualKey=0xa2,Flags=2},
        },40);
        throw new InvalidOperationException("Notes Ctrl+V SendInput failed on its owned HWND");
    }
    private static void ClipboardChunk(uint format,byte[] bytes) {
        IntPtr block=GlobalAlloc(2,(UIntPtr)bytes.Length);
        if(block==IntPtr.Zero) throw new InvalidOperationException("fixture clipboard allocation failed");
        bool owned=false;
        try{
            var data=GlobalLock(block);
            if(data==IntPtr.Zero) throw new InvalidOperationException("fixture clipboard lock failed");
            try { Marshal.Copy(bytes,0,data,bytes.Length); } finally { GlobalUnlock(block); }
            owned=SetClipboardData(format,block)!=IntPtr.Zero;
            if(!owned) throw new InvalidOperationException("fixture clipboard format could not be set: "+format);
        }finally{ if(!owned) GlobalFree(block); }
    }
    private static byte[] Dib(bool alpha) {
        int header=alpha?124:40,width=2,height=1;
        byte[] p=new byte[header+8];
        Array.Copy(BitConverter.GetBytes(header),0,p,0,4);
        Array.Copy(BitConverter.GetBytes(width),0,p,4,4);
        Array.Copy(BitConverter.GetBytes(alpha?-height:height),0,p,8,4);
        p[12]=1; p[14]=(byte)(alpha?32:24);
        p[16]=(byte)(alpha?3:0); p[20]=8;
        if(alpha) {
            Array.Copy(BitConverter.GetBytes(0x00ff0000u),0,p,40,4);
            Array.Copy(BitConverter.GetBytes(0x0000ff00u),0,p,44,4);
            Array.Copy(BitConverter.GetBytes(0x000000ffu),0,p,48,4);
            Array.Copy(BitConverter.GetBytes(0xff000000u),0,p,52,4);
            Array.Copy(BitConverter.GetBytes(0x73524742u),0,p,56,4);
            Array.Copy(new byte[]{23,67,132,73,31,90,140,191},0,p,header,8);
        }else{
            Array.Copy(new byte[]{16,86,156,182,72,23,0,0},0,p,header,8);
        }
        return p;
    }
    public static void ProvideClipboard(IntPtr owner,string mode,byte[] png,string path) {
        OwnerThread((uint)Process.GetCurrentProcess().Id,owner);
        var sw=Stopwatch.StartNew();
        while(!OpenClipboard(owner)) {
            if(sw.ElapsedMilliseconds>600) throw new InvalidOperationException("isolated clipboard owner busy");
            Thread.Sleep(10);
        }
        try{
            if(!EmptyClipboard()) throw new InvalidOperationException("fixture clipboard could not empty");
            if(mode=="png" || mode=="dib"){ ClipboardChunk(8,Dib(false)); }
            if(mode=="png"){ ClipboardChunk(RegisterClipboardFormat("PNG"),png); }
            if(mode=="v5"){ ClipboardChunk(17,Dib(true)); }
            if(mode=="text"){ ClipboardChunk(13,Encoding.Unicode.GetBytes(path+"\0")); }
            if(mode=="file"){
                byte[] name=Encoding.Unicode.GetBytes(path+"\0\0"), payload=new byte[20+name.Length];
                payload[0]=20; payload[16]=1;
                Array.Copy(name,0,payload,20,name.Length);
                ClipboardChunk(15,payload);
            }
        }finally{ CloseClipboard(); }
    }

    public sealed class CapturePattern : IDisposable {
        // An owned, inert 160x96 test window. Never inspect or select an
        // unrelated process, the taskbar, or a user's desktop.
        public IntPtr Hwnd;
        private readonly Thread worker;
        private readonly ManualResetEventSlim ready=new ManualResetEventSlim();
        private static readonly uint[] colours={0x00c97748,0x00265ace,0x003bd570,0x00b54e9b};
        public CapturePattern(Rect avoid) {
            int l=GetSystemMetrics(76), t=GetSystemMetrics(77), r=l+GetSystemMetrics(78), b=t+GetSystemMetrics(79);
            Point at=new Point(r-192,t+132);
            if(r-l<360 || b-t<320 || (at.X<avoid.Right && at.X+160>avoid.Left && at.Y<avoid.Bottom && at.Y+96>avoid.Top)) {
                at=new Point(r-184,b-156);
                if(r-l<320 || b-t<276 || (at.X<avoid.Right && at.X+160>avoid.Left && at.Y<avoid.Bottom && at.Y+96>avoid.Top))
                    throw new InvalidOperationException("cannot place a disjoint synthetic capture surface");
            }
            worker=new Thread(() => Run(at)){IsBackground=true};
            worker.Start();
            if(!ready.Wait(1600) || Hwnd==IntPtr.Zero){ Dispose(); throw new InvalidOperationException("synthetic capture window was not created"); }
        }
        private static IntPtr PatternProc(IntPtr hwnd,uint message,UIntPtr w,IntPtr l) {
            if(message==0x000f){
                IntPtr dc=GetDC(hwnd);
                try{
                    if(dc!=IntPtr.Zero){
                        for(int i=0;i<4;i++){
                            int x=(i%2)*80,y=(i/2)*48;
                            var rect=new Rect{Left=x,Top=y,Right=x+80,Bottom=y+48};
                            var brush=CreateSolidBrush(colours[i]);
                            if(brush!=IntPtr.Zero){FillRect(dc,ref rect,brush);DeleteObject(brush);}
                        }
                    }
                }finally{if(dc!=IntPtr.Zero) ReleaseDC(hwnd,dc); ValidateRect(hwnd,IntPtr.Zero);}
                return IntPtr.Zero;
            }
            return DefWindowProc(hwnd,message,w,l);
        }
        private void Run(Point at) {
            SetThreadDpiAwarenessContext(new IntPtr(-4));
            var instance=GetModuleHandle(null);
            string name="PaNotesSynthetic-"+Guid.NewGuid().ToString("N");
            var cls=new WndClass{Name=name,Instance=instance,Proc=PatternProc};
            if(RegisterClass(ref cls)==0){ready.Set();return;}
            try{
                Hwnd=CreateWindowEx(0x08000088,name,"Pa synthetic colour witness",0x90000000,at.X,at.Y,160,96,
                    IntPtr.Zero,IntPtr.Zero,instance,IntPtr.Zero);
                ready.Set();
                Msg msg;
                while(Hwnd!=IntPtr.Zero && IsWindow(Hwnd) && GetMessage(out msg,Hwnd,0,0)>0) DispatchMessage(ref msg);
                if(Hwnd!=IntPtr.Zero && IsWindow(Hwnd)) DestroyWindow(Hwnd);
            }finally{GC.KeepAlive(cls.Proc);UnregisterClass(name,instance);}
        }
        public void Dispose() {
            if(Hwnd!=IntPtr.Zero) PostMessage(Hwnd,0x0010,UIntPtr.Zero,IntPtr.Zero);
            if(worker!=null) worker.Join(1200);
        }
    }
    public static long PrivateWorkingSet(IntPtr process) {
        var len=(uint)Marshal.SizeOf<ProcessMemoryEx2>();
        var stats=new ProcessMemoryEx2{Size=len};
        return GetProcessMemoryInfo(process,ref stats,len) && stats.Size>=len &&
            stats.PrivateResident.ToUInt64()>0 && stats.PrivateResident.ToUInt64()<=stats.Resident.ToUInt64()
            ? (long)stats.PrivateResident.ToUInt64() : -1;
    }
    public static void Post(uint pid, IntPtr hwnd, uint msg) {
        OwnerThread(pid,hwnd);
        if(!PostMessage(hwnd,msg,UIntPtr.Zero,IntPtr.Zero))
            throw new InvalidOperationException("cannot post to isolated GUI");
    }
    public static Point Start(IntPtr hwnd, string areaName, bool custom) {
        Point o=new Point(0,0);
        Rect area, frame=Frame(hwnd);
        if (!GetClientRect(hwnd,out area) || !ClientToScreen(hwnd,ref o) || GetDpiForWindow(hwnd)==0)
            throw new InvalidOperationException("client geometry is missing");
        int dpi=(int)GetDpiForWindow(hwnd);
        switch (areaName) {
            case "page-header": return new Point(o.X+area.Width*58/100,o.Y+(custom?72:32)*dpi/96);
            case "body": return new Point(o.X+area.Width*64/100,o.Y+area.Height*72/100);
            case "menu": return new Point(o.X+20*dpi/96,o.Y+24*dpi/96);
            case "minimize": return new Point(o.X+area.Width-108*dpi/96,o.Y+24*dpi/96);
            case "maximize": return new Point(o.X+area.Width-64*dpi/96,o.Y+24*dpi/96);
            case "close": return new Point(o.X+area.Width-21*dpi/96,o.Y+24*dpi/96);
        }
        if (custom) return new Point(o.X+area.Width/2,o.Y+24*dpi/96);
        return new Point(frame.Left+frame.Width/2,frame.Top+(o.Y-frame.Top)*2/3);
    }

    public sealed class Peer : IDisposable {
        public IntPtr Hwnd;
        private readonly Thread worker;
        private readonly ManualResetEventSlim ready=new ManualResetEventSlim();
        public Peer(Rect avoid) {
            int l=GetSystemMetrics(76), t=GetSystemMetrics(77), r=l+GetSystemMetrics(78), b=t+GetSystemMetrics(79);
            var spots=new [] {
                new Point(avoid.Left+34,avoid.Bottom+8),
                new Point(avoid.Right+2,avoid.Top+34),
                new Point(avoid.Left-28,avoid.Top+34),
                new Point(avoid.Left+34,avoid.Top-12)
            };
            Point chosen=new Point();
            bool found=false;
            foreach (var s in spots) {
                if(s.X>=l && s.X+24<r && s.Y>=t && s.Y+10<b &&
                    (s.X>=avoid.Right || s.X+24<=avoid.Left || s.Y>=avoid.Bottom || s.Y+10<=avoid.Top)) {
                    chosen=s; found=true; break;
                }
            }
            if(!found) throw new InvalidOperationException("no non-overlapping space for the foreground fixture");
            var at=chosen;
            worker=new Thread(delegate() { Run(at); });
            worker.IsBackground=true; worker.Start();
            if(!ready.Wait(1600) || Hwnd==IntPtr.Zero) {
                Dispose(); throw new InvalidOperationException("foreground fixture could not create its own HWND");
            }
            var saved=Cursor();
            var target=new Point(chosen.X+10,chosen.Y+4);
            bool down=false;
            try {
                if(WindowFromPoint(target)!=Hwnd) throw new InvalidOperationException("foreground fixture point obstructed");
                Move(target);
                Thread.Sleep(30);
                if(WindowFromPoint(Cursor())!=Hwnd || Held()) throw new InvalidOperationException("unsafe peer input state");
                down=true; Button(true); Thread.Sleep(60); Button(false); down=false;
                var clock=Stopwatch.StartNew();
                while (GetForegroundWindow()!=Hwnd && clock.ElapsedMilliseconds<650) Thread.Sleep(12);
                if(GetForegroundWindow()!=Hwnd) throw new InvalidOperationException("paired window did not acquire foreground");
            } catch {
                Dispose(); throw;
            } finally {
                if(down) Button(false);
                Move(saved);
            }
        }
        private void Run(Point at) {
            SetThreadDpiAwarenessContext(new IntPtr(-4));
            var instance=GetModuleHandle(null);
            string name="PaPairedForeground-"+Guid.NewGuid().ToString("N");
            var cls=new WndClass { Name=name, Instance=instance, Proc=ProbeProc };
            if(RegisterClass(ref cls)==0) { ready.Set(); return; }
            try {
                Hwnd=CreateWindowEx(0x00000088,name,"",0x90000000,at.X,at.Y,24,10,
                    IntPtr.Zero,IntPtr.Zero,instance,IntPtr.Zero);
                ready.Set();
                Msg msg;
                while(Hwnd!=IntPtr.Zero && IsWindow(Hwnd) && GetMessage(out msg,Hwnd,0,0)>0)
                    DispatchMessage(ref msg);
                if(Hwnd!=IntPtr.Zero && IsWindow(Hwnd)) DestroyWindow(Hwnd);
            } finally { UnregisterClass(name,instance); }
        }
        public void Dispose() {
            if(Hwnd!=IntPtr.Zero) PostMessage(Hwnd,0x0010,UIntPtr.Zero,IntPtr.Zero);
            if(worker!=null) worker.Join(1200);
        }
    }
    public static int Hint(uint pid, IntPtr hwnd, Point p) {
        return unchecked((int)Request(pid,hwnd,0x0084, // WM_NCHITTEST
            new IntPtr(unchecked((int)(((uint)(ushort)p.Y<<16) | (uint)(ushort)p.X)))).ToUInt64());
    }
    public static bool Held() { return GetAsyncKeyState(1)<0; }
    public static Point Cursor() {
        Point p;
        if(!GetCursorPos(out p)) throw new InvalidOperationException("cursor position unavailable");
        return p;
    }
    public static void Click(uint pid, IntPtr hwnd, string area, int expected) {
        ClickCore(pid,hwnd,area,expected,false);
    }
    public static string ClickCloseWithEvidence(uint pid, IntPtr hwnd) {
        return ClickCore(pid,hwnd,"close",1,true);
    }
    private static string ControlState(IntPtr hwnd, uint thread, Point at) {
        var gui=Queue(thread);
        var foreground=GetForegroundWindow();
        string role=foreground==hwnd ? "workbench" : foreground==IntPtr.Zero ? "none" : "other";
        return String.Format("foreground={0} active={1} focus={2} capture={3} flags={4:x} pointOwner={5} held={6}",
            role,gui.Active==hwnd,gui.Focus==hwnd,gui.Capture==hwnd,gui.Flags,
            WindowFromPoint(at)==hwnd,Held());
    }
    private static string ClickCore(uint pid, IntPtr hwnd, string area, int expected, bool evidence) {
        uint owner=OwnerThread(pid,hwnd);
        var clock=Stopwatch.StartNew();
        Point p;
        bool own;
        int hit;
        // Show/resize/menu transitions are asynchronous. Wait on exact hit
        // ownership and actual released mouse state, never click through.
        do {
            p=Start(hwnd,area,true);
            own=WindowFromPoint(p)==hwnd;
            hit=own?Hint(pid,hwnd,p):Int32.MinValue;
            if(own && hit==expected && !Held()) break;
            if(clock.ElapsedMilliseconds>=650) throw new InvalidOperationException(String.Format(
                "control {0} target does not accept requested hit: owned={1} hit={2} expected={3} held={4} point={5},{6} frame={7} zoomed={8}",
                area,own,hit,expected,Held(),p.X,p.Y,Frame(hwnd),IsZoomed(hwnd)));
            Thread.Sleep(8);
        } while(true);
        Move(p);
        var motion=Stopwatch.StartNew();
        Point actual;
        do {
            actual=Cursor();
            if(Math.Abs(actual.X-p.X)<=2 && Math.Abs(actual.Y-p.Y)<=2 && WindowFromPoint(actual)==hwnd) break;
            if(motion.ElapsedMilliseconds>=350) throw new InvalidOperationException("cursor missed owned "+area+" control");
            Thread.Sleep(8);
        } while(true);
        if(Hint(pid,hwnd,actual)!=expected || Held()) throw new InvalidOperationException(area+" was no longer an eligible control");
        string before=evidence ? ControlState(hwnd,owner,actual) : "";
        if(evidence && WindowFromPoint(actual)!=hwnd)
            throw new InvalidOperationException("restored close point changed owner before the actual press: "+before);
        bool held=false;
        try {
            held=true; Button(true); Thread.Sleep(40);
            string during=evidence ? ControlState(hwnd,owner,actual) : "";
            Button(false);
            var release=Stopwatch.StartNew();
            while(Held() && release.ElapsedMilliseconds<250) Thread.Sleep(5);
            if(Held()) throw new InvalidOperationException("actual mouse release not observed at "+area);
            held=false;
            return evidence ? "before ["+before+"] down ["+during+"] up ["+ControlState(hwnd,owner,actual)+"]" : "";
        } finally { if(held) Button(false); }
    }
    private static void MouseInput(Mouse move) {
        int length=Marshal.SizeOf<Input>();
        if (length!=40 || SendInput(1,new[] {new Input {Type=0,Mouse=move}},length)!=1)
            throw new InvalidOperationException("SendInput did not enqueue the mouse event (Win32 "+Marshal.GetLastWin32Error()+")");
    }
    public static void Move(Point p) {
        int l=GetSystemMetrics(76), t=GetSystemMetrics(77), w=GetSystemMetrics(78), h=GetSystemMetrics(79);
        if(w<2 || h<2 || p.X<l || p.X>=l+w || p.Y<t || p.Y>=t+h)
            throw new InvalidOperationException("pointer point outside the test desktop");
        MouseInput(new Mouse {X=(int)Math.Round((p.X-l)*65535.0/(w-1)),Y=(int)Math.Round((p.Y-t)*65535.0/(h-1)),
            Flags=0xe001}); // ABSOLUTE | VIRTUALDESK | MOVE_NOCOALESCE | MOVE
    }
    public static void Button(bool down) { MouseInput(new Mouse {Flags=down?2u:4u}); }
    public static bool KeyHeld(int key) { return GetAsyncKeyState(key)<0; }
    public static void Key(int key,bool down) {
        if(key!=0xa0 && key!=0xa2 && key!=0xa4 && key!=0x77 && key!=0x70 && key!=0x2e && key!=0x5a && key!=0x20 && key!=0x0d && key!=0x23 && key!=0x25 && key!=0x27 && key!=0x1b)
            throw new InvalidOperationException("not an isolated test chord");
        if(SendKeyboard(1,new[] {new KeyInput {Type=1,VirtualKey=(ushort)key,Flags=down?0u:2u}},40)!=1)
            throw new InvalidOperationException("SendInput did not enqueue isolated test key (Win32 "+Marshal.GetLastWin32Error()+")");
    }
    private static bool sawDown,sawUp;
    private static readonly WindowProc ProbeProc=delegate(IntPtr h,uint m,UIntPtr w,IntPtr l) {
        if (m==0x0201) sawDown=Held();
        if (m==0x0202) sawUp=true;
        return DefWindowProc(h,m,w,l);
    };
    private static bool PumpUntil(IntPtr hwnd,Func<bool> check) {
        var elapsed=Stopwatch.StartNew();
        while(elapsed.ElapsedMilliseconds<600) {
            Msg msg;
            for(int n=0;n<128 && PeekMessage(out msg,hwnd,0,0,1);n++) DispatchMessage(ref msg);
            if(check()) return true;
            Thread.Sleep(10);
        }
        return false;
    }
    public static void ProveInput() {
        Desktop();
        if(Held()) throw new InvalidOperationException("left button already down before qualification");
        Point original=Cursor();
        var instance=GetModuleHandle(null);
        string name="PaPointerProbe-"+Guid.NewGuid().ToString("N");
        var cls=new WndClass { Name=name, Instance=instance, Proc=ProbeProc };
        if(RegisterClass(ref cls)==0) throw new InvalidOperationException("scratch window class unavailable");
        IntPtr h=IntPtr.Zero;
        bool down=false;
        try {
            var p=new Point(GetSystemMetrics(0)/2,GetSystemMetrics(1)/2);
            // Scratch is the only recipient; no activation or foreground change.
            h=CreateWindowEx(0x08000088,name,"",0x90000000,p.X-30,p.Y-30,60,60,
                IntPtr.Zero,IntPtr.Zero,instance,IntPtr.Zero);
            if(h==IntPtr.Zero || WindowFromPoint(p)!=h)
                throw new InvalidOperationException("scratch window is not on the input surface");
            Move(p);
            if(!PumpUntil(h,delegate {return WindowFromPoint(Cursor())==h;}))
                throw new InvalidOperationException("cursor did not reach the owned scratch window");
            sawDown=false; sawUp=false;
            down=true; Button(true);
            if(!PumpUntil(h,delegate {return sawDown;}))
                throw new InvalidOperationException("desktop did not deliver a real left down");
            Button(false); down=false;
            if(!PumpUntil(h,delegate {return sawUp;}) || Held())
                throw new InvalidOperationException("desktop did not deliver a real left up");
        } finally {
            try { if(down) Button(false); }
            finally {
                if(h!=IntPtr.Zero) DestroyWindow(h);
                UnregisterClass(name,instance);
                Move(original);
            }
        }
    }
}
'@

function Read-PackageExe([string]$Directory) {
    $exe = (Resolve-Path (Join-Path $Directory 'pa-work-tools.exe')).Path
    $checksum = (Get-Content -Raw (Join-Path $Directory 'SHA256SUMS')).Trim()
    if ($checksum -cmatch '^([0-9a-f]{64})  pa-work-tools\.exe$') { $expected = $Matches[1] }
    else { throw 'Package EXE SHA256SUMS is not well formed.' }
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $expected) {
        throw 'Package EXE SHA256SUMS failed verification.'
    }
    return $exe
}
function Read-Baseline([string]$baseSha,[string]$baseZipSha,[DateTimeOffset]$baseExpires,[string]$baseArtifact) {
    if ([DateTimeOffset]::UtcNow -ge $baseExpires) {
        Note "BASELINE NOT-TESTED: pinned artifact expired; revision=$baseSha"
        return
    }
    if (!$env:PA_POINTER_ACTIONS_TOKEN) { throw 'Missing Actions read token for #33 baseline.' }
    $headers = @{Authorization="Bearer $env:PA_POINTER_ACTIONS_TOKEN"; 'X-GitHub-Api-Version'='2022-11-28'}
    $url = "https://api.github.com/repos/sky0458/pa-work-tools/actions/artifacts/$baseArtifact"
    $meta = Invoke-RestMethod -Uri $url -Headers $headers -TimeoutSec 25
    if ($meta.expired -or $meta.workflow_run.head_sha -cne $baseSha -or $meta.digest -cne "sha256:$baseZipSha") {
        throw 'Pinned #33 artifact metadata failed verification.'
    }
    $zip = Join-Path $root "$baseArtifact.zip"
    Invoke-WebRequest -Uri "$url/zip" -Headers $headers -OutFile $zip -TimeoutSec 45
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant() -cne $baseZipSha) {
        throw 'Pinned #33 ZIP bytes failed verification.'
    }
    $dest = Join-Path $root $baseArtifact
    Expand-Archive -LiteralPath $zip -DestinationPath $dest
    return (Read-PackageExe $dest)
}
function Wait-Owned([Diagnostics.Process]$Child,[string]$Name,[bool]$ByClass,[bool]$Visible) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($Child.HasExited) { throw "Isolated release process exited: $($Child.ExitCode)." }
        $hwnd = [PaColdPointer]::Find([uint32]$Child.Id,$Name,$ByClass,$Visible)
        if ($hwnd -ne [IntPtr]::Zero) { return $hwnd }
        Start-Sleep -Milliseconds 12
    } while ($clock.ElapsedMilliseconds -lt 8000)
    throw "Owned window did not become available: $Name"
}
function New-Fixture([string]$Name,[bool]$Hotkey=$false) {
    $folder = Join-Path $root $Name
    $local = Join-Path $folder 'Local'
    $roam = Join-Path $folder 'Roaming'
    $profile = Join-Path $local 'io.github.sky0458.pa-work-tools/gpui-v2'
    $launcher = Join-Path $profile 'Launcher'
    $null = New-Item -ItemType Directory -Path $launcher,$roam -Force
    $config = @{
        version=1; glass=$true; floating=$true; keys=@{};
        modules=@{launcher=@{enabled=$true;login=$false}; remote=@{enabled=$true;login=$false}
            wheel=@{enabled=$false;login=$false}; power=@{enabled=$false;login=$false}};
        plan=@{periods=@();display=$false}; library=@{groups=@('Synthetic');items=@();locked=$false;compact=$false};
        controller=@{global_hotkeys=$false;always_show_tabs=$false;floating_opacity_percent=50};
        login_visible=$false; remember_page=$false; last_page=''
    }
    if ($Hotkey) { $config.keys['launcher']='Ctrl+Alt+Shift+F8' }
    $config | ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath (Join-Path $profile 'settings.json') -Encoding utf8NoBOM
    $db = @{
        schemaVersion=1; platform='windows'; selectedGroup='pointer-fixture'; lastWriteAt=0
        settings=@{onboardingDone=$true;search=@{searchInstalledApps=$false};
            general=@{fetchFavicons=$false;launchAtLogin=$false};summon=@{desktopEntry=$true}}
        groups=@(@{id='pointer-fixture';name='Synthetic';items=@()})
    }
    $db | ConvertTo-Json -Depth 9 -Compress | Set-Content -LiteralPath (Join-Path $launcher 'data.json') -Encoding utf8NoBOM
    return @{folder=$folder;local=$local;roam=$roam;profile=$profile}
}

function Invoke-Gesture([uint32]$PidUnderTest,[IntPtr]$Hwnd,[string]$Area,[bool]$Custom,[string]$Case,[IntPtr]$Peer) {
    [PaColdPointer]::Desktop()
    $ownerThread = [PaColdPointer]::OwnerThread($PidUnderTest,$Hwnd)
    $p = [PaColdPointer]::Start($Hwnd,$Area,$Custom)
    $drag = $Area -ne 'body'
    $before = [PaColdPointer]::Frame($Hwnd)
    $initial = [PaColdPointer]::Queue($ownerThread)
    if (![PaColdPointer]::IsWindowEnabled($Hwnd) -or [PaColdPointer]::IsIconic($Hwnd) -or
        [PaColdPointer]::IsZoomed($Hwnd) -or [PaColdPointer]::Held()) { throw 'Cold workbench is not in the normal, enabled input state.' }
    $saved = [PaColdPointer]::Cursor()
    $down = $false
    $inMove = $false
    $captured = $false
    $held = $false
    $flagsDuring = [uint32]0
    $during = $before
    try {
        if ([PaColdPointer]::WindowFromPoint($p) -ne $Hwnd) { throw 'Cold gesture point does not identify the exact Workbench HWND.' }
        [PaColdPointer]::Move($p)
        $wait = [Diagnostics.Stopwatch]::StartNew()
        do {
            $at = [PaColdPointer]::Cursor()
            if ([Math]::Abs($at.X-$p.X) -le 2 -and [Math]::Abs($at.Y-$p.Y) -le 2) { break }
            Start-Sleep -Milliseconds 8
        } while ($wait.ElapsedMilliseconds -lt 450)
        if ([Math]::Abs($at.X-$p.X) -gt 2 -or [Math]::Abs($at.Y-$p.Y) -gt 2 -or
            [PaColdPointer]::WindowFromPoint($at) -ne $Hwnd) { throw 'Injected cursor did not reach the verified Workbench point.' }
        $hint = [PaColdPointer]::Hint($PidUnderTest,$Hwnd,$at)
        if ($hint -notin 1,2) { throw "Unsafe test area hit code: $hint" }  # only passive client or caption
        $beforeFg = [PaColdPointer]::GetForegroundWindow()
        $activeBefore = $beforeFg -eq $Hwnd
        if ($Peer -ne [IntPtr]::Zero -and $beforeFg -ne $Peer) { throw 'Required foreground peer lost activation before press' }
        Note "$Case down-destination hit=$hint dpi=$([PaColdPointer]::GetDpiForWindow($Hwnd)) foreground-before=$activeBefore flags-before=$($initial.Flags) capture-before=$($initial.Capture -eq $Hwnd) rect-before=$before"
        $down = $true
        [PaColdPointer]::Button($true)
        # Hold long enough for USER32 to dispatch physical state and the NC press.
        # Do not wait for a move loop here: the OS may require crossing drag threshold.
        Start-Sleep -Milliseconds 65
        $held = [PaColdPointer]::Held()
        $activeDown = [PaColdPointer]::GetForegroundWindow() -eq $Hwnd
        for ($step=1; $drag -and $step -le 8; $step++) {
            $end = [PaColdPointer+Point]::new($p.X+$step*8,$p.Y+$step*3)
            [PaColdPointer]::Move($end)
            Start-Sleep -Milliseconds 22
            $gui = [PaColdPointer]::Queue($ownerThread)
            $flagsDuring = $flagsDuring -bor $gui.Flags
            $inMove = $inMove -or $gui.MoveSize -eq $Hwnd -or
                (($gui.Flags -band 2) -ne 0 -and ($gui.Active -eq $Hwnd -or $gui.Capture -eq $Hwnd))
            $captured = $captured -or $gui.Capture -eq $Hwnd
            $during = [PaColdPointer]::Frame($Hwnd)
        }
        [PaColdPointer]::Button($false)
        $down = $false
        $elapsed = [Diagnostics.Stopwatch]::StartNew()
        do {
            $last = [PaColdPointer]::Queue($ownerThread)
            $after = [PaColdPointer]::Frame($Hwnd)
            if (![PaColdPointer]::Held() -and $last.MoveSize -eq [IntPtr]::Zero -and $last.Capture -eq [IntPtr]::Zero) { break }
            Start-Sleep -Milliseconds 12
        } while ($elapsed.ElapsedMilliseconds -lt 700)
        $dx = $after.Left-$before.Left
        $dy = $after.Top-$before.Top
        $released = ![PaColdPointer]::Held() -and $last.MoveSize -eq [IntPtr]::Zero -and $last.Capture -eq [IntPtr]::Zero
        $activeAfter = [PaColdPointer]::GetForegroundWindow() -eq $Hwnd
        $focusAfter = $last.Focus -eq $Hwnd
        $pass = $activeAfter -and ($last.Active -eq $Hwnd) -and $focusAfter -and $held -and $released -and
            $after.Width -eq $before.Width -and $after.Height -eq $before.Height
        if ($drag) { $pass = $pass -and $hint -eq 2 -and $inMove -and $dx -ge 24 -and $dy -ge 8 }
        else { $pass = $pass -and $hint -eq 1 -and !$inMove -and $dx -eq 0 -and $dy -eq 0 }
        Note "$Case same-HWND move=$inMove capture=$captured flags-during=$flagsDuring flags-after=$($last.Flags) button-held=$held released=$released delta=($dx,$dy) foreground-down=$activeDown foreground-after=$activeAfter active-after=$($last.Active -eq $Hwnd) focus-after=$focusAfter result=$pass"
        return $pass
    } finally {
        try {
            if ($down -or [PaColdPointer]::Held()) { [PaColdPointer]::Button($false) }
            $last = [PaColdPointer]::Queue($ownerThread)
            if ($last.MoveSize -eq $Hwnd -or $last.Capture -eq $Hwnd) {
                [PaColdPointer]::Post($PidUnderTest,$Hwnd,0x001f)  # WM_CANCELMODE only to this test HWND
            }
        } finally {
            [PaColdPointer]::Desktop()
            [PaColdPointer]::Move($saved)
        }
    }
}
function Confirm-Condition([scriptblock]$Ready,[string]$Failure) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if (& $Ready) { return }
        Start-Sleep -Milliseconds 16
    } while ($clock.ElapsedMilliseconds -lt 1200)
    throw $Failure
}
function Test-CaptionControls([uint32]$Id,[IntPtr]$Hwnd,[IntPtr]$Tray) {
    $saved=[PaColdPointer]::Cursor()
    $owner=[PaColdPointer]::OwnerThread($Id,$Hwnd)
    $wake=[PaColdPointer]::RegisterWindowMessage('PaWorkTools.Gpui.Wake')
    try {
        $clickTime = [int][PaColdPointer]::GetDoubleClickTime()
        if ($clickTime -gt 5000 -or $clickTime -lt 110) { throw 'Unexpected double-click configuration' }
        # Avoid making a third press with the earlier restored drag.
        Start-Sleep -Milliseconds ($clickTime+25)
        [PaColdPointer]::Click($Id,$Hwnd,'top-caption',2)
        [PaColdPointer]::Click($Id,$Hwnd,'top-caption',2)
        Confirm-Condition { [PaColdPointer]::IsZoomed($Hwnd) } 'Native double-click did not maximize the custom title'
        Note "CUSTOM CHROME: real double-click maximized; frame=$([PaColdPointer]::Frame($Hwnd))"
        [PaColdPointer]::Click($Id,$Hwnd,'maximize',1)
        Confirm-Condition { ![PaColdPointer]::IsZoomed($Hwnd) } 'GPUI maximize button did not restore'
        Note "CUSTOM CHROME: restored; frame=$([PaColdPointer]::Frame($Hwnd))"
        Start-Sleep -Milliseconds ($clickTime+25)
        [PaColdPointer]::Click($Id,$Hwnd,'maximize',1)
        Confirm-Condition { [PaColdPointer]::IsZoomed($Hwnd) } 'GPUI maximize button failed'
        Start-Sleep -Milliseconds ($clickTime+25)
        [PaColdPointer]::Click($Id,$Hwnd,'maximize',1)
        Confirm-Condition { ![PaColdPointer]::IsZoomed($Hwnd) } 'GPUI restore button failed'
        [PaColdPointer]::Click($Id,$Hwnd,'menu',1)
        Confirm-Condition { ([PaColdPointer]::Queue($owner).Flags -band 28) -ne 0 } 'Window menu did not enter USER32 menu mode'
        Note 'CUSTOM CHROME: native window system menu open'
        [PaColdPointer]::Post($Id,$Hwnd,0x001F)
        Confirm-Condition { ([PaColdPointer]::Queue($owner).Flags -band 28) -eq 0 } 'System menu did not dismiss'
        [PaColdPointer]::Click($Id,$Hwnd,'minimize',1)
        Confirm-Condition { [PaColdPointer]::IsIconic($Hwnd) } 'Custom minimize button failed'
        [PaColdPointer]::Post($Id,$Tray,$wake)
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($Hwnd) -and ![PaColdPointer]::IsIconic($Hwnd) } 'Tray did not restore minimized Workbench'
        # IsIconic=false alone may occur inside SW_RESTORE, before the
        # desktop has settled. Observe the original restore with no input,
        # no activation request and no second restore. If it never settles,
        # fail instead of clicking into an unverified input destination.
        $clock=[Diagnostics.Stopwatch]::StartNew()
        $stable=[Diagnostics.Stopwatch]::new()
        $previous=''
        do {
            $queue=[PaColdPointer]::Queue($owner)
            $fg=[PaColdPointer]::GetForegroundWindow()
            $role=if ($fg -eq $Hwnd){'workbench'}elseif ($fg -eq [IntPtr]::Zero){'none'}else{'other'}
            $isVisible=[PaColdPointer]::IsWindowVisible($Hwnd)
            $normal=$isVisible -and ![PaColdPointer]::IsIconic($Hwnd) -and [PaColdPointer]::IsWindowEnabled($Hwnd)
            $pointOwner=$false
            if ($normal) { $pointOwner=[PaColdPointer]::WindowFromPoint([PaColdPointer]::Start($Hwnd,'close',$true)) -eq $Hwnd }
            $status="fg=$role active=$($queue.Active -eq $Hwnd) focus=$($queue.Focus -eq $Hwnd) normal=$normal pointOwner=$pointOwner queueFlags=$($queue.Flags) capture=$($queue.Capture -ne [IntPtr]::Zero)"
            if ($previous -cne $status) { Note "CUSTOM CHROME: restore observation +$($clock.ElapsedMilliseconds)ms before input: $status"; $previous=$status }
            if ($normal -and $pointOwner -and $fg -eq $Hwnd -and $queue.Active -eq $Hwnd -and $queue.Focus -eq $Hwnd -and
                ($queue.Flags -band 30) -eq 0 -and $queue.Capture -eq [IntPtr]::Zero -and ![PaColdPointer]::Held()) {
                if (!$stable.IsRunning) { $stable.Start() }
                if ($stable.ElapsedMilliseconds -ge 100) { break }
            } else { $stable.Reset() }
            Start-Sleep -Milliseconds 10
        } while ($clock.ElapsedMilliseconds -lt 1200)
        if ($stable.ElapsedMilliseconds -lt 100) { throw "Tray restore did not naturally settle for close input: $previous" }
        Note "CUSTOM CHROME: original restore settled in $($clock.ElapsedMilliseconds)ms; no input during observation"
        Note "CUSTOM CHROME: actual close SendInput $([PaColdPointer]::ClickCloseWithEvidence($Id,$Hwnd))"
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($Hwnd) -and ![PaColdPointer]::IsIconic($Hwnd) } 'Custom close did not park the same Workbench in the tray'
        Note 'CUSTOM CHROME PASS: real double-click, GPUI maximize/restore, USER32 window menu, minimize/tray restore and close-to-tray'
    } finally {
        if ([PaColdPointer]::Held()) { [PaColdPointer]::Button($false) }
        [PaColdPointer]::Move($saved)
    }
}

function Test-LauncherHotkey([uint32]$Id,[IntPtr]$WorkbenchWindow,[IntPtr]$Launcher,[IntPtr]$Peer) {
    [PaColdPointer]::Desktop()
    $null=[PaColdPointer]::OwnerThread($Id,$WorkbenchWindow)
    $null=[PaColdPointer]::OwnerThread($Id,$Launcher)
    $keys=@(0xa2,0xa4,0xa0,0x77) # left Ctrl/Alt/Shift + F8, owned synthetic fixture only
    if (@(0x11,0x12,0x10,0x77 | Where-Object { [PaColdPointer]::KeyHeld($_) }).Count -ne 0) {
        throw 'The isolated hotkey is already physically pressed'
    }
    [PaColdPointer]::Post($Id,$WorkbenchWindow,0x0010)
    Confirm-Condition {
        ![PaColdPointer]::IsWindowVisible($WorkbenchWindow) -and ![PaColdPointer]::IsWindowVisible($Launcher) -and
            [PaColdPointer]::GetForegroundWindow() -eq $Peer
    } 'Launcher hotkey did not start with both PA windows hidden and known peer foreground'
    try {
        foreach ($key in $keys) { [PaColdPointer]::Key($key,$true) }
        Confirm-Condition {
            [PaColdPointer]::IsWindowVisible($Launcher) -and [PaColdPointer]::GetForegroundWindow() -eq $Launcher
        } 'First OS-generated WM_HOTKEY did not display the independent launcher from the saved profile'
        for ($n=0;$n -lt 6;$n++) {
            if ([PaColdPointer]::GetForegroundWindow() -ne $Launcher) { throw 'Unverified foreground during held hotkey' }
            [PaColdPointer]::Key(0x77,$true) # same pressed key, no intervening keyup
            Start-Sleep -Milliseconds 60
            if (![PaColdPointer]::IsWindowVisible($Launcher) -or [PaColdPointer]::IsWindowVisible($WorkbenchWindow)) {
                throw 'Repeated down of the held key toggled the window or opened Workbench'
            }
        }
        [PaColdPointer]::Key(0x77,$false)
        Confirm-Condition { ![PaColdPointer]::KeyHeld(0x77) } 'Windows did not observe the first key release'
        if ([PaColdPointer]::GetForegroundWindow() -ne $Launcher) { throw 'Unverified foreground before second hotkey' }
        [PaColdPointer]::Key(0x77,$true)
        Confirm-Condition {
            ![PaColdPointer]::IsWindowVisible($Launcher) -and ![PaColdPointer]::IsWindowVisible($WorkbenchWindow) -and
                [PaColdPointer]::GetForegroundWindow() -eq $Peer
        } 'Second OS-generated WM_HOTKEY did not hide just the independent launcher'
        Note 'HOTKEY PASS: normally started packaged app read its configured Ctrl+Alt+Shift+F8; real USER32 input showed, six held down events did not toggle, release and fresh press hid and restored focus to the owned peer'
    } finally {
        foreach ($key in @(0x77,0xa0,0xa4,0xa2)) {
            if ([PaColdPointer]::KeyHeld($key)) { [PaColdPointer]::Key($key,$false) }
        }
    }
}

function Get-RolanFixtureState([uint32]$Id,[IntPtr]$HomeWindow,[string]$Profile) {
    $report=Join-Path $Profile 'launcher-fixture.json'
    if (Test-Path -LiteralPath $report) { Remove-Item -LiteralPath $report }
    if ([PaColdPointer]::RequestWith($Id,$HomeWindow,0x83d1,1,[IntPtr]::Zero).ToUInt64() -ne 1) {
        throw 'Owned launcher fixture snapshot request was not accepted'
    }
    Confirm-Condition { Test-Path -LiteralPath $report } 'GPUI did not return the requested launcher fixture state'
    return (Get-Content -LiteralPath $report -Raw | ConvertFrom-Json -AsHashtable)
}
function Invoke-DefaultRolanChord([IntPtr]$ExpectedForeground) {
    if ([PaColdPointer]::GetForegroundWindow() -ne $ExpectedForeground -or [PaColdPointer]::KeyHeld(0x20)) {
        throw 'Unsafe or unexpected foreground for isolated Rolan keyboard input'
    }
    $setAlt=![PaColdPointer]::KeyHeld(0xa4)
    if ($setAlt) { [PaColdPointer]::Key(0xa4,$true) }
    try{
        [PaColdPointer]::Key(0x20,$true)
        [PaColdPointer]::Key(0x20,$false)
    }finally{if ($setAlt) { [PaColdPointer]::Key(0xa4,$false) }}
}
function Start-RolanReorder([uint32]$Id,[IntPtr]$Work,[IntPtr]$Rolan,[uint32]$Thread,[string]$Profile) {
    if ([PaColdPointer]::GetForegroundWindow() -ne $Rolan -or [PaColdPointer]::Held() -or [PaColdPointer]::KeyHeld(0x12)) {
        throw 'Launcher drag must begin with foreground and both inputs released'
    }
    Confirm-Condition {
        $ready=Get-RolanFixtureState $Id $Work $Profile
        $ready.settled -and $null -ne $ready.cells
    } 'Launcher did not render its normal Browse grid before the next press'
    $state=Get-RolanFixtureState $Id $Work $Profile
    if (!$state.cells -or !$state.pinned -or !$state.settled) { throw 'Pinned Rolan was not ready in Browse before fresh Down' }
    $a=[PaColdPointer]::ClientPoint($Id,$Rolan,$state.cells[0][0],$state.cells[0][1])
    $b=[PaColdPointer]::ClientPoint($Id,$Rolan,$state.cells[1][0],$state.cells[1][1])
    if ([PaColdPointer]::WindowFromPoint($a) -ne $Rolan -or [PaColdPointer]::WindowFromPoint($b) -ne $Rolan -or
        [PaColdPointer]::Hint($Id,$Rolan,$a) -ne 1 -or [PaColdPointer]::Hint($Id,$Rolan,$b) -ne 1) {
        throw 'Painted tile coordinates are not owned client hits'
    }
    [PaColdPointer]::Move($a)
    if ([PaColdPointer]::WindowFromPoint([PaColdPointer]::Cursor()) -ne $Rolan) { throw 'Mouse moved off the isolated fixture' }
    [PaColdPointer]::Key(0xa4,$true)
    [PaColdPointer]::Button($true)
    Confirm-Condition { ([PaColdPointer]::Queue($Thread)).Capture -eq $Rolan } 'Actual tile down did not take its own Win32 capture'
    [PaColdPointer]::Move($b)
    Confirm-Condition { (Get-RolanFixtureState $Id $Work $Profile).dragging } 'Actual Alt+mouse move did not start a drag at the painted tile'
    Note 'ROLAN INPUT: active real Alt tile drag with Win32 capture on the same launcher HWND'
    return $a
}
function Confirm-RolanSettled([uint32]$Id,[IntPtr]$Work,[IntPtr]$Rolan,[uint32]$Thread,[string]$Profile) {
    Confirm-Condition {
        $end=Get-RolanFixtureState $Id $Work $Profile
        $end.settled -and !$end.dragging -and $end.pinned -and !$end.launch_pending -and
            ([PaColdPointer]::Queue($Thread)).Capture -eq [IntPtr]::Zero
    } 'The old press left the launcher frozen, lost its pin, launched a tile or retained capture'
}
function Read-RolanOrder([string]$File) {
    return (((Get-Content -LiteralPath $File -Raw | ConvertFrom-Json).groups[0].items | ForEach-Object { $_.id }) -join ',')
}
function Test-RolanGesture([string]$Exe) {
    $fixture=New-Fixture 'candidate-rolan-alt' $false
    $hostFile=Join-Path $fixture.profile 'settings.json'
    $hostPrefs=Get-Content -LiteralPath $hostFile -Raw | ConvertFrom-Json -AsHashtable
    $hostPrefs.keys.launcher='Alt+Space'
    $hostPrefs | ConvertTo-Json -Depth 9 -Compress | Set-Content -LiteralPath $hostFile -Encoding utf8NoBOM
    $file=Join-Path $fixture.profile 'Launcher/data.json'
    $database=Get-Content -LiteralPath $file -Raw | ConvertFrom-Json -AsHashtable
    $database.settings.summon.pinned=$true
    $database.settings.summon.alwaysOnTop=$false
    $database.settings.summon.desktopEntry=$false
    $database.groups[0].items=@(
        @{id='fixture-a'; name='Fixture A';kind='file';target=(Join-Path $fixture.folder 'missing-a')},
        @{id='fixture-b'; name='Fixture B';kind='file';target=(Join-Path $fixture.folder 'missing-b')},
        @{id='fixture-c'; name='Fixture C';kind='file';target=(Join-Path $fixture.folder 'missing-c')}
    )
    $database | ConvertTo-Json -Depth 12 -Compress | Set-Content -LiteralPath $file -Encoding utf8NoBOM
    $old='fixture-a,fixture-b,fixture-c'
    $committed='fixture-b,fixture-a,fixture-c'
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$fixture.folder
    $psi.Environment['LOCALAPPDATA']=$fixture.local
    $psi.Environment['APPDATA']=$fixture.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $app=[Diagnostics.Process]::Start($psi)
    $saved=[PaColdPointer]::Cursor()
    $peer=$null
    $work=[IntPtr]::Zero
    try{
        if ($app.SessionId -eq 0 -or $app.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { throw 'Launcher child not on verified input desktop' }
        $id=[uint32]$app.Id
        $work=Wait-Owned $app 'PA Work Tools' $false $true
        $rolan=Wait-Owned $app 'Rolan · 快速启动台' $false $false
        $thread=[PaColdPointer]::OwnerThread($id,$rolan)
        $peer=[PaColdPointer+Peer]::new([PaColdPointer]::Frame($work))
        [PaColdPointer]::Post($id,$work,0x0010)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($work) -and ![PaColdPointer]::IsWindowVisible($rolan) -and
            [PaColdPointer]::GetForegroundWindow() -eq $peer.Hwnd } 'Normal-entry fixture did not start in the tray'
        Invoke-DefaultRolanChord $peer.Hwnd
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $rolan -and
            [PaColdPointer]::Pinned($id,$rolan) } 'Default Alt+Space did not show the pinned independent launcher'

        $null=Start-RolanReorder $id $work $rolan $thread $fixture.profile
        [PaColdPointer]::ReleaseInOrder($true)
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        if ((Read-RolanOrder $file) -cne $old) { throw 'Alt-up before button-up changed the stored layout' }
        Note 'ROLAN INPUT: actual Alt-up then mouse-up in one USER32 batch, no commit'

        $null=Start-RolanReorder $id $work $rolan $thread $fixture.profile
        if ([PaColdPointer]::Request($id,$rolan,0x83d2,[IntPtr]::Zero).ToUInt64() -ne 1) {
            throw 'The held fixture capture was not actually released by its owner thread'
        }
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        if (![PaColdPointer]::Held() -or ![PaColdPointer]::KeyHeld(0xa4)) {
            throw 'Lost-capture test must keep both real inputs held'
        }
        $state=Get-RolanFixtureState $id $work $fixture.profile
        $spot=[PaColdPointer]::ClientPoint($id,$rolan,$state.cells[0][0],$state.cells[0][1])
        [PaColdPointer]::Move($spot)
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        [PaColdPointer]::ReleaseInOrder($false)
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        if ((Read-RolanOrder $file) -cne $old) { throw 'Lost-capture following move/up changed the layout' }
        Note 'ROLAN INPUT: actual owner ReleaseCapture/WM_CAPTURECHANGED while left and Alt held, move did not rearm or commit'

        $null=Start-RolanReorder $id $work $rolan $thread $fixture.profile
        Invoke-DefaultRolanChord $rolan
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($rolan) -and ![PaColdPointer]::IsWindowVisible($work) -and
            ([PaColdPointer]::Queue($thread)).Capture -eq [IntPtr]::Zero -and [PaColdPointer]::GetForegroundWindow() -eq $peer.Hwnd } 'Registered hotkey did not hide the active pinned drag and release its native capture'
        if (![PaColdPointer]::Held() -or ![PaColdPointer]::KeyHeld(0xa4)) { throw 'The hotkey was not tested mid-gesture' }
        Invoke-DefaultRolanChord $peer.Hwnd
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $rolan -and
            ![PaColdPointer]::IsWindowVisible($work) -and [PaColdPointer]::Pinned($id,$rolan) } 'Second registered hotkey did not reopen the same launcher while the old left press was held'
        [PaColdPointer]::Move($spot)
        if ((Get-RolanFixtureState $id $work $fixture.profile).dragging) { throw 'Late move rebuilt the cancelled drag after reopen' }
        [PaColdPointer]::ReleaseInOrder($false)
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        if ((Read-RolanOrder $file) -cne $old) { throw 'Late mouse-up committed a drag invalidated by the hotkey' }
        Note 'ROLAN INPUT: real registered Alt+Space hid+reopened the same pinned HWND while old left stayed held; no Workbench restore or late commit'

        $null=Start-RolanReorder $id $work $rolan $thread $fixture.profile
        [PaColdPointer]::ReleaseInOrder($false)
        Confirm-RolanSettled $id $work $rolan $thread $fixture.profile
        Confirm-Condition { (Read-RolanOrder $file) -ceq $committed } 'Valid mouse-up before Alt-up did not persist exactly the expected order'
        for ($i=0;$i -lt 3;$i++){
            Invoke-DefaultRolanChord $rolan
            Confirm-Condition { ![PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $peer.Hwnd } 'A later fresh hotkey did not hide after a valid drop'
            Invoke-DefaultRolanChord $peer.Hwnd
            Confirm-Condition { [PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $rolan } 'A later fresh hotkey did not reopen after a valid drop'
        }
        Note 'ROLAN INPUT: actual mouse-up then Alt-up in the same batch committed once; 3 fresh hide/show cycles succeeded'

        Invoke-DefaultRolanChord $rolan
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $peer.Hwnd } 'Could not park launcher before reentrant modal'
        Note 'ROLAN GESTURE PASS: explicit real-input paths keep pin, release capture and commit only a valid drop'
        return $true
    }finally{
        if ($work -ne [IntPtr]::Zero -and !$app.HasExited){
            try{ $null=Export-CandidateTrace ([uint32]$app.Id) $work $fixture.profile 'candidate-rolan-alt' $false 0 }
            catch { Note "ROLAN trace archive unavailable: $($_.Exception.Message)" }
        }
        if ([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        foreach ($key in @(0x20,0xa4)){if ([PaColdPointer]::KeyHeld($key)){[PaColdPointer]::Key($key,$false)}}
        if ($peer){$peer.Dispose()}
        [PaColdPointer]::Move($saved)
        if (!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}
function Invoke-WakeFixtureChord([IntPtr]$ExpectedForeground) {
    if ([PaColdPointer]::GetForegroundWindow() -ne $ExpectedForeground -or
        @(@(0x11,0x10,0x77) | Where-Object { [PaColdPointer]::KeyHeld($_) }).Count -ne 0) {
        throw 'Unexpected foreground or key state in the native menu fixture'
    }
    try {
        foreach ($k in @(0xa2,0xa0,0x77)){ [PaColdPointer]::Key($k,$true) }
    }finally{
        foreach ($k in @(0x77,0xa0,0xa2)){ if ([PaColdPointer]::KeyHeld($k)){ [PaColdPointer]::Key($k,$false) } }
    }
}
function Test-DesktopWakeReentrant([string]$Exe) {
    # Use a configured non-Alt chord, so the native SYSTEMMENU stays open
    # until the test's Escape, not until a mnemonic/Alt release.
    $fixture=New-Fixture 'candidate-rolan-reentry' $false
    $hostFile=Join-Path $fixture.profile 'settings.json'
    $prefs=Get-Content -LiteralPath $hostFile -Raw | ConvertFrom-Json -AsHashtable
    $prefs.keys.launcher='Ctrl+Shift+F8'
    $prefs | ConvertTo-Json -Depth 9 -Compress | Set-Content -LiteralPath $hostFile -Encoding utf8NoBOM
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$fixture.folder
    $psi.Environment['LOCALAPPDATA']=$fixture.local
    $psi.Environment['APPDATA']=$fixture.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $app=[Diagnostics.Process]::Start($psi)
    $work=[IntPtr]::Zero
    try{
        if ($app.SessionId -eq 0 -or $app.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { throw 'Modal fixture is not on the verified input desktop' }
        $id=[uint32]$app.Id
        $work=Wait-Owned $app 'PA Work Tools' $false $true
        $rolan=Wait-Owned $app 'Rolan · 快速启动台' $false $false
        $thread=[PaColdPointer]::OwnerThread($id,$work)
        # First prove the chord is registered and the pump works outside the modal loop.
        Invoke-WakeFixtureChord $work
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $rolan } 'Reentry fixture chord was not registered in the normal entry'
        Invoke-WakeFixtureChord $rolan
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $work } 'Could not park launcher before reentrant modal'
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($work) -and [PaColdPointer]::GetForegroundWindow() -eq $work } 'Could not restore the owned Workbench for its menu fixture'
        if ([PaColdPointer]::RequestWith($id,$work,0x83d1,2,[IntPtr]::Zero).ToUInt64() -ne 1) {
            throw 'Reentrant system menu fixture was not accepted'
        }
        Confirm-Condition { (([PaColdPointer]::Queue($thread)).Flags -band 0x1c) -ne 0 } 'The real USER32 system menu never entered its nested loop'
        Invoke-WakeFixtureChord $work
        $tracePath=Join-Path $fixture.profile 'workbench-input-ci.txt'
        try{
            Confirm-Condition {
                $null=[PaColdPointer]::Request($id,$work,0x83d0,[IntPtr]::Zero)
                (Get-Content -LiteralPath $tracePath -Raw).Contains('stage=desktop-wake-deferred-borrow')
            } 'No actual GPUI AsyncApp borrow conflict occurred inside the native loop'
            if ([PaColdPointer]::IsWindowVisible($rolan) -or (([PaColdPointer]::Queue($thread)).Flags -band 0x1c) -eq 0) {
                throw 'Modal test did not defer the registered launcher action while borrowed'
            }
        }finally{
            $during=[PaColdPointer]::Queue($thread)
            Note "ROLAN PUMP: owned native menu before EndMenu; flags=$($during.Flags); menu-owner-is-workbench=$($during.Menu -eq $work)"
            # Both the menu and EndMenu run within the owned UI thread.
            # Do not fake activation, shortcut consumption or queue recovery.
            if ([PaColdPointer]::RequestWith($id,$work,0x83d1,3,[IntPtr]::Zero).ToUInt64() -ne 1) {
                throw 'Owner-thread EndMenu did not accept the Workbench fixture menu'
            }
        }
        Confirm-Condition { (([PaColdPointer]::Queue($thread)).Flags -band 0x1c) -eq 0 } 'WorkBench native menu did not unwind'
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $rolan } 'Queued WM_HOTKEY lost its delivery when the borrow conflict ended'
        Confirm-Condition {
            $null=[PaColdPointer]::Request($id,$work,0x83d0,[IntPtr]::Zero)
            (Get-Content -LiteralPath $tracePath -Raw).Contains('stage=desktop-wake-recovered')
        } 'The reentrant desktop wake never completed its recovered delivery'
        $report=Get-Content -LiteralPath $tracePath -Raw
        $begin=$report.LastIndexOf('stage=fixture-menu-enter')
        $deferred=$report.LastIndexOf('stage=desktop-wake-deferred-borrow')
        $pending=$report.LastIndexOf('stage=fixture-wm-hotkey-pending-before-unwind')
        $unwind=$report.LastIndexOf('stage=fixture-menu-returned')
        $dispatch=$report.LastIndexOf('stage=rolan-registered-hotkey-dispatch')
        $recovered=$report.LastIndexOf('stage=desktop-wake-recovered')
        if ($begin -lt 0 -or $deferred -le $begin -or $pending -le $deferred -or $unwind -le $pending -or
            $dispatch -le $unwind -or $recovered -le $dispatch -or
            ([regex]::Matches($report.Substring($unwind),'stage=rolan-registered-hotkey-dispatch')).Count -ne 1) {
            throw 'Missing native menu → borrow conflict → queued WM_HOTKEY → one recovered dispatch order'
        }
        Invoke-WakeFixtureChord $rolan
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($rolan) -and [PaColdPointer]::GetForegroundWindow() -eq $work } 'No second toggle after genuine busy-pump recovery'
        Note 'ROLAN PUMP PASS: a USER32-registered keyboard event queued while the App borrow was held, then delivered once after the real menu returned; second toggle succeeded'
        return $true
    }finally{
        if ($work -ne [IntPtr]::Zero -and !$app.HasExited){
            try{ $null=Export-CandidateTrace ([uint32]$app.Id) $work $fixture.profile 'candidate-rolan-reentry' $false 0 }
            catch { Note "ROLAN pump trace archive unavailable: $($_.Exception.Message)" }
        }
        foreach ($key in @(0x77,0xa0,0xa2)){if ([PaColdPointer]::KeyHeld($key)){[PaColdPointer]::Key($key,$false)}}
        if (!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}
function Export-CandidateTrace([uint32]$PidUnderTest,[IntPtr]$Hwnd,[string]$Profile,[string]$Case,
                               [bool]$NativePassed,[int]$MinimumGestures) {
    if ([PaColdPointer]::Request($PidUnderTest,$Hwnd,0x83d0,[IntPtr]::Zero).ToUInt64() -ne 1) {
        throw 'Owned candidate did not acknowledge its CI trace export.'
    }
    $src = Join-Path $Profile 'workbench-input-ci.txt'
    $dst = Join-Path $repo "workbench-input-$Case.txt"
    Copy-Item -LiteralPath $src -Destination $dst
    if (!$NativePassed) { return $false }
    $t = Get-Content -LiteralPath $dst -Raw
    if (!$t.Contains('stage=first-show-returned') -or
        ([regex]::Matches($t,'event=nc-left-down hit=2 ')).Count -lt $MinimumGestures -or
        ($MinimumGestures -eq 1 -and $t.Contains('stage=hide-to-tray')) -or
        ($MinimumGestures -eq 2 -and !$t.Contains('stage=workbench-show-returned'))) { return $false }
    $start = $t.LastIndexOf('event=nc-left-down hit=2 ')
    if ($start -lt 0) { return $false }
    $gesture = $t.Substring($start)
    $first = ($gesture -split '\r?\n',2)[0]
    $origin = $first -match '^event=nc-left-down hit=2 origin=Injected mouse=true left_down=true\b' -or
        $first -match '^event=nc-left-down hit=2 origin=Unavailable mouse=(?:true|false) left_down=true\b'
    if ($first.Contains('origin=Unavailable')) { Note "$Case InputOrigin unavailable; owned HWND/move-loop/position evidence required." }
    $a = $gesture.IndexOf('event=enter-size-move')
    $b = $gesture.IndexOf('event=moving')
    $c = $gesture.IndexOf('event=exit-size-move')
    return ($origin -and $a -ge 0 -and $b -gt $a -and $c -gt $b)
}
function Find-AccessibleControl([IntPtr]$Hwnd,[string]$Name,[bool]$Prefix=$false) {
    try {
        $root=[Windows.Automation.AutomationElement]::FromHandle($Hwnd)
        if (!$root) { return }
        if (!$Prefix) {
            $condition=[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$Name)
            return $root.FindFirst([Windows.Automation.TreeScope]::Descendants,$condition)
        }
        foreach ($element in $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
            if ($element.Current.Name.StartsWith($Name) -and !$element.Current.IsOffscreen){return $element}
        }
    }catch{}
}
function Get-NotesMenuEvidence([uint32]$Id,[IntPtr]$Popup) {
    $labels=@()
    try{
        $root=[Windows.Automation.AutomationElement]::FromHandle($Popup)
        foreach($el in $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
            $name=$el.Current.Name
            if($name){$labels+=$name}
        }
    }catch{}
    $bits=Notes-State $Id $Popup
    Note "NOTES MENU: owned-visible=$([PaColdPointer]::IsWindowVisible($Popup)) foreground=$([PaColdPointer]::GetForegroundWindow() -eq $Popup) painted-pane=$($bits -band 15) expanded=$([bool]($bits -band 16)) semantic-rows=$($bits -shr 8) frame=$([PaColdPointer]::Frame($Popup)) accessible-fixture=$($labels -join '|')"
}
function Click-AccessibleControl([uint32]$Id,[IntPtr]$Hwnd,[string]$Name,[bool]$Prefix=$false) {
    Confirm-Condition {
        $control=Find-AccessibleControl $Hwnd $Name $Prefix
        $control -and !$control.Current.IsOffscreen
    } "Missing accessible Notes control: $Name"
    $control=Find-AccessibleControl $Hwnd $Name $Prefix
    $b=$control.Current.BoundingRectangle
    if ($b.IsEmpty -or $b.Width -le 0 -or $b.Height -le 0){throw "Invalid UI Automation bounds for $Name"}
    $at=[PaColdPointer+Point]::new([int]($b.Left+$b.Width/2),[int]($b.Top+$b.Height/2))
    [PaColdPointer]::ClickOwnedPoint($Id,$Hwnd,$at)
}
function Notes-Hotkey {
    if ([PaColdPointer]::KeyHeld(0x10) -or [PaColdPointer]::KeyHeld(0x70)) { throw 'Notes hotkey state not neutral' }
    [PaColdPointer]::Key(0xa0,$true)
    try {
        [PaColdPointer]::Key(0x70,$true)
        [PaColdPointer]::Key(0x70,$false)
    }finally{[PaColdPointer]::Key(0xa0,$false)}
}
function Notes-State([uint32]$Id,[IntPtr]$Hwnd){
    return [PaColdPointer]::Request($Id,$Hwnd,0x83d3,[IntPtr]::Zero).ToUInt64()
}
function Notes-Durable([uint32]$Id,[IntPtr]$Hwnd){
    return ((Notes-State $Id $Hwnd) -band 0x400000) -ne 0
}
function Test-Notes([string]$Exe) {
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    $notesFixture = New-Fixture 'candidate-notes' $false
    $dir = Join-Path $notesFixture.folder 'workspace'
    $drafts = Join-Path $dir 'notes'
    $files = Join-Path $dir 'assets'
    $null = New-Item -ItemType Directory -Path $drafts,$files,(Join-Path $dir '.recovery') -Force
    $ws = '9681a67e-5e0f-4036-b7e6-2f349cb87e17'
    $fixed = '80935a74-16a0-4e8d-9677-fe6611655cb9'
    $normal = '9a735032-8389-4a8c-ace0-19a98eebe09a'
    $marks = @{}
    $group='a04b430c-ad66-4965-b980-60ca50ac5d1f'
    $testGroups=@{};$testGroups[$group]='Fixture Group'
    $marks[$fixed] = @{ title='Synthetic fixed'; open=$true; pinned=$true; group=$group }
    $marks[$normal] = @{ title='Synthetic ordinary'; open=$true; pinned=$false; group=$group }
    $third='ccad1394-1b37-461c-94cc-9d04bbe92014'
    $marks[$third]=@{title='Synthetic second ordinary';open=$true;pinned=$false}
    for ($record=0;$record -lt 497;$record++){
        $closed=[Guid]::NewGuid().ToString()
        $marks[$closed]=@{title="Synthetic closed $record";open=$false;pinned=$false}
        [IO.File]::WriteAllText((Join-Path $drafts "$closed.md"),"Closed synthetic note $record")
    }
    $index = Join-Path $dir 'workspace.json'
    @{version=1;id=$ws;name='Isolated Notes';groups=$testGroups;notes=$marks} | ConvertTo-Json -Depth 8 -Compress |
        Set-Content -LiteralPath $index -Encoding utf8NoBOM
    $prefs = Join-Path $notesFixture.profile 'notes-prefs.json'
    $frames=@{}
    $frames[$ws]=@{}
    $frames[$ws][$fixed]=@{monitor='fixture-primary-fallback';x=22;y=96;width=310;height=250}
    $frames[$ws][$normal]=@{monitor='fixture-primary-fallback';x=367;y=96;width=302;height=244}
    $frames[$ws][$third]=@{monitor='fixture-primary-fallback';x=378;y=370;width=296;height=225}
    @{version=1;enabled=$true;login=$false;hotkey='Shift+F1';opacity=90;auto_collapse_bar=$false;current=$ws;workspaces=@(@{id=$ws;path=$dir});note_frames=$frames} |
        ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $prefs -Encoding utf8NoBOM
    $md = Join-Path $drafts "$fixed.md"
    $before = "first`n![synthetic](../assets/source.png)`nlast"
    [IO.File]::WriteAllText($md,$before)
    [IO.File]::WriteAllText((Join-Path $drafts "$normal.md"),"first`n![witness](../assets/witness.png)`nlast")
    [IO.File]::WriteAllText((Join-Path $drafts "$third.md"),'second ordinary')
    $pic = Join-Path $files 'source.png'
    # Synthetic 4K pixels; no capture and no user data.
    $makeSyntheticPng=@'
import pathlib, struct, sys, zlib
def chunk(kind, payload):
    return struct.pack(">I", len(payload))+kind+payload+struct.pack(">I", zlib.crc32(kind+payload))
def build(w,h,rgb,path):
    pixels=(bytes([0])+bytes(rgb)*w)*h
    png=bytes([137,80,78,71,13,10,26,10])+chunk(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))
    png+=chunk(b"IDAT",zlib.compress(pixels))+chunk(b"IEND",b"")
    pathlib.Path(path).write_bytes(png)
build(3840,2160,[83,129,197],sys.argv[1])
build(96,64,[211,67,131],sys.argv[2])
'@
    & python -c $makeSyntheticPng $pic (Join-Path $files 'witness.png')
    if ($LASTEXITCODE -ne 0) { throw 'Could not generate the synthetic 4K image' }
    $hash = (Get-FileHash -LiteralPath $pic -Algorithm SHA256).Hash
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$notesFixture.folder
    $psi.Environment['LOCALAPPDATA']=$notesFixture.local
    $psi.Environment['APPDATA']=$notesFixture.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $app=[Diagnostics.Process]::Start($psi)
    $cursor=[PaColdPointer]::Cursor()
    try {
        if ($app.SessionId -eq 0 -or $app.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) { throw 'Notes child not on verified input desktop' }
        $id=[uint32]$app.Id
        $workbench=Wait-Owned $app 'PA Work Tools' $false $true
        $title='PA Work Tools · 便签工具栏'
        $popupTitle='PA Work Tools · 便签菜单'
        $tray=Wait-Owned $app 'RolanTrayWindow' $true $false
        $null=[PaColdPointer]::OwnerThread($id,$workbench)
        Click-AccessibleControl $id $workbench '便签'
        Confirm-Condition { $null -ne (Find-AccessibleControl $workbench '显示便签') } 'Workbench Notes module did not render after its navigation click'
        if (@([PaColdPointer]::Notes($id)).Count -ne 0 -or [PaColdPointer]::Find($id,$title,$false,$true) -ne [IntPtr]::Zero){
            throw 'Entering the Workbench module exposed saved notes without a Show action'
        }
        [PaColdPointer]::Post($id,$workbench,0x0010)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($workbench) } 'Workbench did not park in tray'
        $beforeWS=[PaColdPointer]::PrivateWorkingSet($app.Handle)
        $clock=[Diagnostics.Stopwatch]::StartNew()
        [PaColdPointer]::Key(0xa0,$true)
        [PaColdPointer]::Key(0x70,$true)
        $bar=Wait-Owned $app $title $false $true
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 3 } 'Registered Shift+F1 did not show saved notes'
        $coldVisible=$clock.Elapsed.TotalMilliseconds
        $all=@([PaColdPointer]::Notes($id))
        $fixedH=@($all | Where-Object {[PaColdPointer]::Pinned($id,$_)})[0]
        $ordinary=@($all | Where-Object {![PaColdPointer]::Pinned($id,$_)} | Sort-Object {([PaColdPointer]::Frame($_)).Top})[0]
        if (!$fixedH -or !$ordinary){throw 'The fixture must contain ordinary and pinned note windows'}
        $coldPixels=$null
        try{
            Confirm-Condition { [PaColdPointer]::OwnedPixel($id,$fixedH,32,108,83,129,197) -and
                [PaColdPointer]::OwnedPixel($id,$ordinary,32,95,211,67,131) } 'Cold composed note witnesses absent'
            $coldPixels=$clock.Elapsed.TotalMilliseconds
        }catch{ Note 'NOTES COMPOSITED: cold pixel observation unavailable (not an interaction timestamp)' }
        for ($repeat=0;$repeat -lt 3;$repeat++){
            [PaColdPointer]::Key(0x70,$true)
            Start-Sleep -Milliseconds 35
            if (@([PaColdPointer]::Notes($id)).Count -ne 3){throw 'Held Shift+F1 repeated'}
        }
        [PaColdPointer]::Key(0x70,$false)
        [PaColdPointer]::Key(0xa0,$false)

        $warm=[Collections.Generic.List[double]]::new()
        $pixels=[Collections.Generic.List[double]]::new()
        for($cycle=0;$cycle -lt 30;$cycle++){
            Notes-Hotkey
            Confirm-Condition { ![PaColdPointer]::IsWindowVisible($bar) -and
                @([PaColdPointer]::Notes($id)).Count -eq 0 } 'Global hide left a pinned/normal HWND or the bar visible'
            $clock.Restart()
            Notes-Hotkey
            Confirm-Condition { [PaColdPointer]::IsWindowVisible($bar) -and @([PaColdPointer]::Notes($id)).Count -eq 3 -and
                [PaColdPointer]::IsWindowVisible($fixedH) -and [PaColdPointer]::IsWindowVisible($ordinary) -and
                [PaColdPointer]::Pinned($id,$fixedH) } 'Global show did not restore the same pinned and ordinary HWNDs'
            $warm.Add($clock.Elapsed.TotalMilliseconds)
            if ($null -ne $coldPixels) {
                try{
                    Confirm-Condition { [PaColdPointer]::OwnedPixel($id,$fixedH,32,108,83,129,197) -and
                        [PaColdPointer]::OwnedPixel($id,$ordinary,32,95,211,67,131) } 'Composed note witnesses absent'
                    $pixels.Add($clock.Elapsed.TotalMilliseconds)
                }catch{ Note "NOTES COMPOSITED warm cycle missing: $cycle" }
            }
        }
        $memory=[PaColdPointer]::PrivateWorkingSet($app.Handle)
        $app.Refresh()
        $ordered=@($warm | Sort-Object)
        $wsStart=if ($beforeWS -lt 0){'unavailable'}else{'{0:N2}' -f ($beforeWS/1MB)}
        $wsEnd=if ($memory -lt 0){'unavailable'}else{'{0:N2}' -f ($memory/1MB)}
        Note ('NOTES FULL HIDE 30 (500 indexed / 3 open / pinned UHD is actually hidden): cold visible {0:N1} ms; warm visible P50/P95 {1:N1}/{2:N1} ms; process private working set MiB {3} to {4}; private commit now {5:N2} MiB' -f
            $coldVisible,$ordered[14],$ordered[28],$wsStart,$wsEnd,($app.PrivateMemorySize64/1MB))
        if ($pixels.Count -eq 30) {
            $values=@($pixels | Sort-Object)
            Note ('NOTES COMPOSITED: cold sampled {0:N1} ms; warm P50/P95 {1:N1}/{2:N1} ms; no physical or first-edit claim' -f $coldPixels,$values[14],$values[28])
        }else{Note "NOTES COMPOSITED: $($pixels.Count)/30 samples; no percentile claim"}

        $reference=(@($all | ForEach-Object {$_.ToInt64()} | Sort-Object) -join ',')
        $handlesStart=$app.HandleCount
        for($extra=30;$extra -lt 100;$extra++){
            Notes-Hotkey
            Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 0 -and ![PaColdPointer]::IsWindowVisible($bar) } '100-round hide retained a paper'
            Notes-Hotkey
            Confirm-Condition {
                ((@([PaColdPointer]::Notes($id) | ForEach-Object {$_.ToInt64()} | Sort-Object)) -join ',') -eq $reference -and
                    [PaColdPointer]::IsWindowVisible($bar) -and [PaColdPointer]::Pinned($id,$fixedH)
            } '100-round show changed an HWND or its restored pin'
        }
        $app.Refresh()
        Note "NOTES STABILITY: 100 all-hide/show cycles preserved the same three paper HWNDs, fixed topmost, and the same bar; process handles after round 30/100 = $handlesStart/$($app.HandleCount)"
        foreach($place in @('left','center','right')){ [PaColdPointer]::DragBar($id,$bar,$place) }
        $frame=[PaColdPointer]::Frame($bar).ToString()
        Click-AccessibleControl $id $bar '查看便签'
        $popup=Wait-Owned $app $popupTitle $false $true
        if ([PaColdPointer]::Frame($bar).ToString() -cne $frame){throw 'View expanded or moved the bar instead of an independent popup'}
        Click-AccessibleControl $id $popup 'Fixture Group' $true
        try{
            Confirm-Condition { $null -ne (Find-AccessibleControl $popup 'Synthetic ordinary' $true) } 'Second menu level did not show the selected group'
        }catch{Get-NotesMenuEvidence $id $popup;throw}
        if ($null -ne (Find-AccessibleControl $popup 'Synthetic second ordinary' $true)){throw 'Other groups leaked into the submenu'}
        Click-AccessibleControl $id $popup 'Synthetic ordinary' $true
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($popup) -and [PaColdPointer]::GetForegroundWindow() -eq $ordinary } 'Clicking a note submenu row did not focus the same note'
        Click-AccessibleControl $id $bar '查看便签'
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($popup) -and [PaColdPointer]::GetForegroundWindow() -eq $popup } 'View popup did not own keyboard navigation'
        [PaColdPointer]::Key(0x27,$true);[PaColdPointer]::Key(0x27,$false)
        Confirm-Condition { $null -ne (Find-AccessibleControl $popup 'Synthetic fixed' $true) } 'Right Arrow did not enter the second level'
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($popup) -and $null -eq (Find-AccessibleControl $popup 'Synthetic fixed' $true) } 'First Escape did not close only the submenu'
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($popup) -and [PaColdPointer]::IsWindowVisible($bar) } 'Second Escape did not close the independent menu'
        Note 'NOTES INPUT: left/middle/right actual native bar drags, owned two-level compact menu, pointer row and keyboard navigation'

        Click-AccessibleControl $id $bar '便签设置'
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($popup) } 'Settings did not open on the bar'
        Click-AccessibleControl $id $popup '降低背景不透明度'
        Confirm-Condition { (Notes-State $id $bar) -eq 85 -and ((Notes-State $id $fixedH) -band 255) -eq 85 -and
            ((Notes-State $id $ordinary) -band 255) -eq 85 } 'Bar and both note windows did not paint the same live opacity'
        $saveBefore=Notes-State $id $popup
        $saveRect=(Find-AccessibleControl $popup '保存设置').Current.BoundingRectangle
        Click-AccessibleControl $id $popup '保存设置'
        try {
            Confirm-Condition { (((Notes-State $id $popup) -shr 16) -band 255) -eq 85 -and ([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).opacity -eq 85 } 'Global opacity did not persist in the one preferences file'
        }catch{
            $saveAfter=Notes-State $id $popup
            $afterControl=Find-AccessibleControl $popup '保存设置'
            $afterRect=if($afterControl){$afterControl.Current.BoundingRectangle.ToString()}else{'none'}
            $stored=([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).opacity
            Note "NOTES SETTINGS EVIDENCE: before=$saveBefore after=$saveAfter click-count=$(($saveAfter -shr 24) -band 15) draft=$(($saveAfter -shr 8) -band 255) saved=$(($saveAfter -shr 16) -band 255) result=$(($saveAfter -shr 28) -band 3) disk=$stored before-rect=$saveRect after-rect=$afterRect foreground=$([PaColdPointer]::GetForegroundWindow() -eq $popup) visible=$([PaColdPointer]::IsWindowVisible($popup)) frame=$([PaColdPointer]::Frame($popup))"
            throw
        }
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($popup) } 'Settings could not dismiss'
        if ([PaColdPointer]::ReadNotesFixture($md) -cne $before) { throw 'Display preferences rewrote Markdown' }

        [PaColdPointer]::NotesDrag($id,$fixedH)
        [PaColdPointer]::NotesClick($id,$fixedH,32,108)
        Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $fixedH } 'Editing did not take native focus'
        [PaColdPointer]::Key(0x2e,$true);[PaColdPointer]::Key(0x2e,$false)
        Confirm-Condition { (Notes-Durable $id $fixedH) -and [PaColdPointer]::ReadNotesFixture($md) -ceq "first`n`nlast" } 'Delete did not remove exactly the entire image reference'
        [PaColdPointer]::Key(0xa2,$true);[PaColdPointer]::Key(0x5a,$true);[PaColdPointer]::Key(0x5a,$false);[PaColdPointer]::Key(0xa2,$false)
        Confirm-Condition { (Notes-Durable $id $fixedH) -and [PaColdPointer]::ReadNotesFixture($md) -ceq $before } 'Undo did not restore the original image reference'
        if ((Get-FileHash -LiteralPath $pic -Algorithm SHA256).Hash -cne $hash){throw 'Image editing modified the original asset'}

        Notes-Hotkey
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 0 } 'Could not begin separate hot edit probe in fully hidden state'
        $editClock=[Diagnostics.Stopwatch]::StartNew()
        Notes-Hotkey
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($fixedH) } 'Original fixed paper did not return for editing'
        [PaColdPointer]::NotesClick($id,$fixedH,24,59)
        [PaColdPointer]::Key(0xa2,$true);[PaColdPointer]::Key(0x23,$true);[PaColdPointer]::Key(0x23,$false);[PaColdPointer]::Key(0xa2,$false)
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::TypeNotesWitness($id,$fixedH)
        Confirm-Condition { ((Notes-State $id $fixedH) -band 0x700) -eq 0x700 } 'Completing Markdown hid syntax while the caret was in the edited source node'
        Note ('NOTES EDIT PROBE: first verified typed Markdown paint after a warm reveal {0:N1} ms, includes synthetic mouse/key workflow and observer; not physical first-frame latency' -f $editClock.Elapsed.TotalMilliseconds)
        Confirm-Condition { (Notes-Durable $id $fixedH) -and [PaColdPointer]::ReadNotesFixture($md).EndsWith("last`n**BoldProbe**") } 'Typed Markdown was not persisted verbatim'
        [PaColdPointer]::NotesClick($id,$fixedH,28,56)
        Confirm-Condition { ((Notes-State $id $fixedH) -band 0x700) -eq 0x500 } 'Leaving the active node did not render its formatting'
        Note 'NOTES INPUT: typed Markdown markers visible at caret, then rendered after a real click elsewhere; original image Delete/Undo still passed'

        # This is the first UI Automation client on this paper HWND.
        # AccessKit initializes its tree asynchronously on WM_GETOBJECT.
        try{
            Confirm-Condition {
                $pinButton=Find-AccessibleControl $fixedH '置顶便签'
                if (!$pinButton) { return $false }
                $pattern=$null
                $pinButton.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$pattern) -and
                    $pattern.Current.ToggleState -eq [Windows.Automation.ToggleState]::On
            } 'The pinned note did not expose its named, On UIA TogglePattern'
        }catch{Get-NotesMenuEvidence $id $fixedH;throw}
        Click-AccessibleControl $id $fixedH '置顶便签'
        Confirm-Condition { ![PaColdPointer]::Pinned($id,$fixedH) } 'Pin icon did not release native topmost'
        Click-AccessibleControl $id $fixedH '置顶便签'
        Confirm-Condition { [PaColdPointer]::Pinned($id,$fixedH) } 'Pin icon did not restore topmost'
        Click-AccessibleControl $id $fixedH '关闭便签'
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($fixedH) } 'Close icon did not hide its own note'
        $saved=[PaColdPointer]::ReadNotesFixture($index) | ConvertFrom-Json -AsHashtable
        if ($saved.notes[$fixed].open -or !$saved.notes[$fixed].pinned -or !(Test-Path -LiteralPath $md)){
            throw 'Close deleted the note or its pin preference'
        }
        Click-AccessibleControl $id $bar '新建便签'
        Confirm-Condition { ([PaColdPointer]::ReadNotesFixture($index) | ConvertFrom-Json -AsHashtable).notes.Count -eq 501 } 'The new icon did not create one note'
        Click-AccessibleControl $id $bar '收起便签工具栏'
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 1 -and @([PaColdPointer]::Notes($id)).Count -eq 3 } 'Bar collapse changed an existing paper'
        Notes-Hotkey
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 0 -and ![PaColdPointer]::IsWindowVisible($bar) } 'Registered global hotkey did not hide the bar and all papers'
        $message=[PaColdPointer]::RegisterWindowMessage('PaWorkTools.Gpui.Wake')
        [PaColdPointer]::Post($id,$tray,$message)
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($workbench) -and [PaColdPointer]::GetForegroundWindow() -eq $workbench } 'Workbench did not restore'
        Click-AccessibleControl $id $workbench '便签'
        Click-AccessibleControl $id $workbench '显示便签'
        Confirm-Condition { [PaColdPointer]::IsWindowVisible($bar) -and @([PaColdPointer]::Notes($id)).Count -eq 3 -and
            ![PaColdPointer]::IsWindowVisible($fixedH) } 'Workbench module did not show only the original open/new windows'
        [PaColdPointer]::Click($id,$workbench,'top-caption',2)
        Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $workbench } 'Real Workbench caption did not foreground its page'
        Click-AccessibleControl $id $workbench '隐藏全部'
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($bar) -and @([PaColdPointer]::Notes($id)).Count -eq 0 -and
            [PaColdPointer]::IsWindowVisible($workbench) } 'Workbench hide did not keep its own independent page'
        Note 'NOTES PASS: real Workbench module, registered all-hide, same HWNDs and pin recovery, one shared opacity, compact native menus and draggable strip, live Markdown and image editing, named pin/new/close/hide controls'
        return $true
    }finally{
        foreach($key in @(0x70,0xa0,0x2e,0x5a,0xa2,0x23,0x0d,0x27,0x1b)){
            if([PaColdPointer]::KeyHeld($key)){[PaColdPointer]::Key($key,$false)}
        }
        if([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        [PaColdPointer]::Move($cursor)
        if(!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}

function Notes-CaptureReferences([string]$Doc) {
    foreach($match in [regex]::Matches([PaColdPointer]::ReadNotesFixture($Doc),'!\[[^\]]+\]\(\.\./assets/([a-f0-9]{64}\.png)\)')){
        $match.Groups[1].Value
    }
}
function Notes-PasteAtEnd([uint32]$Id,[IntPtr]$Paper) {
    [PaColdPointer]::NotesClick($Id,$Paper,31,62)
    Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $Paper } 'Image paste did not get focus in its own note'
    [PaColdPointer]::PasteInOwnedNote($Id,$Paper)
}
function New-NotesSelection([Diagnostics.Process]$App,[IntPtr]$Paper,[PaColdPointer+Point]$Point){
    $pidUnderTest=[uint32]$App.Id
    Confirm-Condition { ((Notes-State $pidUnderTest $Paper) -band 0x800) -eq 0 } 'Previous note import did not settle'
    [PaColdPointer]::NotesClick($pidUnderTest,$Paper,27,53)
    Click-AccessibleControl $pidUnderTest $Paper '框选截图'
    $overlay=Wait-Owned $App 'PAWorkTools.Notes.Capture' $true $true
    Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $overlay -and ![PaColdPointer]::IsWindowVisible($Paper) } 'Native region selector did not take the explicit focus and suspend its source note'
    [PaColdPointer]::Move($Point)
    Confirm-Condition { [PaColdPointer]::WindowFromPoint([PaColdPointer]::Cursor()) -eq $overlay } 'Cursor did not arrive in the owned capture surface'
    [PaColdPointer]::Button($true)
    $thread=[PaColdPointer]::OwnerThread($pidUnderTest,$overlay)
    Confirm-Condition { ([PaColdPointer]::Queue($thread)).Capture -eq $overlay } 'Region drag did not really obtain USER32 capture'
    return $overlay
}
function Test-NotesCapture([string]$Exe) {
    $fx=New-Fixture 'candidate-notes-capture' $false
    $folder=Join-Path $fx.folder 'workspace'
    $assets=Join-Path $folder 'assets'
    $notes=Join-Path $folder 'notes'
    $null=New-Item -ItemType Directory -Path $assets,$notes,(Join-Path $folder '.recovery') -Force
    $ws='9681a67e-5e0f-4036-b7e6-2f349cb87e17'
    $key='80935a74-16a0-4e8d-9677-fe6611655cb9'
    $index=@{};$index[$key]=@{title='Screen witness';open=$true;pinned=$true}
    @{version=1;id=$ws;name='Isolated screenshot';groups=@{};notes=$index} |
        ConvertTo-Json -Depth 6 -Compress | Set-Content -LiteralPath (Join-Path $folder 'workspace.json') -Encoding utf8NoBOM
    $frames=@{};$frames[$ws]=@{};$frames[$ws][$key]=@{monitor='fixture-primary-fallback';x=28;y=124;width=330;height=340}
    @{version=1;enabled=$true;login=$false;hotkey='Shift+F1';opacity=90;current=$ws;workspaces=@(@{id=$ws;path=$folder});note_frames=$frames} |
        ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath (Join-Path $fx.profile 'notes-prefs.json') -Encoding utf8NoBOM
    $doc=Join-Path $notes "$key.md"
    [IO.File]::WriteAllText($doc,('Capture witness'+[char]10))
    $testPng=Join-Path $fx.folder 'clipboard-source.png'
    $uhd=Join-Path $fx.folder 'clipboard-uhd.png'
    $generate=@'
import pathlib,struct,sys,zlib
def section(tag,b):
    return struct.pack(">I",len(b))+tag+b+struct.pack(">I",zlib.crc32(tag+b))
def make(w,h,rgba,path):
    header=struct.pack(">IIBBBBB",w,h,8,6,0,0,0)
    raw=(b"\x00"+bytes(rgba)*w)*h
    pathlib.Path(path).write_bytes(b"\x89PNG\r\n\x1a\n"+section(b"IHDR",header)+section(b"IDAT",zlib.compress(raw))+section(b"IEND",b""))
make(12,8,[19,213,123,105],sys.argv[1])
make(3840,2160,[33,172,217,255],sys.argv[2])
'@
    & python -c $generate $testPng $uhd
    if ($LASTEXITCODE) { throw 'Synthetic clipboard files failed' }
    $bytes=[IO.File]::ReadAllBytes($testPng)
    $sourceHash=(Get-FileHash -LiteralPath $testPng -Algorithm SHA256).Hash
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$fx.folder
    $psi.Environment['LOCALAPPDATA']=$fx.local
    $psi.Environment['APPDATA']=$fx.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $app=[Diagnostics.Process]::Start($psi)
    $pointer=[PaColdPointer]::Cursor()
    $pattern=$null
    try{
        $id=[uint32]$app.Id
        $null=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $paper=Wait-Owned $app 'PA Work Tools · 独立便签' $false $true
        $frame=[PaColdPointer]::Frame($paper).ToString()
        $pattern=[PaColdPointer+CapturePattern]::new([PaColdPointer]::Frame($paper))
        $testId=[uint32][Diagnostics.Process]::GetCurrentProcess().Id
        $left=[PaColdPointer]::ClientPoint($testId,$pattern.Hwnd,12,12)
        $right=[PaColdPointer]::ClientPoint($testId,$pattern.Hwnd,148,84)
        Confirm-Condition {
            [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,24,24,72,119,201) -and
            [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,136,24,206,90,38) -and
            [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,24,72,112,213,59) -and
            [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,136,72,155,78,181)
        } 'All four owned synthetic screen samples must be visibly drawn before capture'
        $overlay=New-NotesSelection $app $paper $left
        $from=[PaColdPointer]::Cursor()
        [PaColdPointer]::Move($right)
        Confirm-Condition {
            $at=[PaColdPointer]::Cursor()
            [Math]::Abs($right.X-$at.X) -le 1 -and [Math]::Abs($right.Y-$at.Y) -le 1
        } 'Owned physical drag did not reach the second corner'
        $to=[PaColdPointer]::Cursor()
        $timer=[Diagnostics.Stopwatch]::StartNew()
        [PaColdPointer]::Button($false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($overlay) -and [PaColdPointer]::IsWindowVisible($paper) } 'A completed screen selection did not restore its original paper'
        $restoreTime=$timer.Elapsed.TotalMilliseconds
        Confirm-Condition { [PaColdPointer]::PaperColour($id,$paper,72,119,201) } 'The screenshot did not actually paint its captured source colour on the same paper'
        $smallPaint=$timer.Elapsed.TotalMilliseconds
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 1 } 'Completed real screen selection did not persist one image'
        $clip=@(Notes-CaptureReferences $doc)[0]
        $w=$to.X-$from.X;$h=$to.Y-$from.Y
        & python (Join-Path $PSScriptRoot 'screenshot-pixels.py') (Join-Path $assets $clip) $w $h 12 12 72 119 201 255 ($w-12) 12 206 90 38 255 12 ($h-12) 112 213 59 255 ($w-12) ($h-12) 155 78 181 255
        if ($LASTEXITCODE -ne 0) {
            $corners=@(
                [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,24,24,72,119,201),
                [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,136,24,206,90,38),
                [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,24,72,112,213,59),
                [PaColdPointer]::OwnedPixel($testId,$pattern.Hwnd,136,72,155,78,181))
            Note "SCREEN SOURCE EVIDENCE: all four source corners were owned/painted before selection; after capture=$($corners -join ',') selected-size=${w}x${h} lower-right release=$($to.X),$($to.Y)"
            # This exact bounded image is from the verified synthetic
            # pattern fixture, never a real user's desktop.
            $witnessDir=Join-Path (Get-Location) 'isolated-views'
            $null=New-Item -Path $witnessDir -ItemType Directory -Force
            Copy-Item -LiteralPath (Join-Path $assets $clip) -Destination (Join-Path $witnessDir 'notes-synthetic-capture-failure.png')
            throw 'Stored rectangle pixels do not match the owned desktop source'
        }
        if (![PaColdPointer]::Pinned($id,$paper) -or [PaColdPointer]::Frame($paper).ToString() -ne $frame) { throw 'Screenshot changed paper position, size, or topmost' }
        Note ('SCREEN REGION: normal EXE, owned real mouse selection {0}x{1}; 4 stored source quadrants & opaque screen alpha verified; framed paper unchanged; mouse-up to native restoration {2:N1} ms and sampled composition {3:N1} ms' -f $w,$h,$restoreTime,$smallPaint)

        foreach($mode in @('escape','lost-capture','global-hide')){
            $before=[PaColdPointer]::ReadNotesFixture($doc)
            $count=@(Get-ChildItem -LiteralPath $assets -File).Count
            $overlay=New-NotesSelection $app $paper $left
            [PaColdPointer]::Move($right)
            if($mode -eq 'escape'){
                [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
            }elseif($mode -eq 'lost-capture'){
                if([PaColdPointer]::Request($id,$overlay,0x83d4,[IntPtr]::Zero).ToUInt64() -ne 1){throw 'True USER32 release fixture was rejected'}
            }else{
                Notes-Hotkey
                Confirm-Condition { ![PaColdPointer]::IsWindowVisible($paper) -and ![PaColdPointer]::IsWindowVisible($overlay) } 'Global hide did not cancel the active screenshot'
            }
            Confirm-Condition { ![PaColdPointer]::IsWindowVisible($overlay) } "Screenshot cancellation did not dismiss: $mode"
            [PaColdPointer]::Button($false)
            if($mode -eq 'global-hide'){Notes-Hotkey}
            Confirm-Condition { [PaColdPointer]::IsWindowVisible($paper) -and ((Notes-State $id $paper) -band 0x800) -eq 0 } "Cancelled interaction did not settle: $mode"
            if([PaColdPointer]::ReadNotesFixture($doc) -cne $before -or @(Get-ChildItem -LiteralPath $assets -File).Count -ne $count){
                throw "Cancelled screenshot wrote data: $mode"
            }
        }
        Note 'SCREEN CANCEL: Escape and real USER32 capture loss while left held, plus registered Notes hide; zero written assets/references.'

        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'png',$bytes,'')
        Notes-PasteAtEnd $id $paper
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 2 } 'Normal Ctrl+V did not accept a copied PNG'
        $nativePng=@(Notes-CaptureReferences $doc)[-1]
        if((Get-FileHash -LiteralPath (Join-Path $assets $nativePng) -Algorithm SHA256).Hash -cne $sourceHash){
            throw 'Clipboard did not choose the actual original PNG ahead of the competing DIB'
        }
        $count=@(Get-ChildItem -LiteralPath $assets -File).Count
        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'file',$null,$testPng)
        Notes-PasteAtEnd $id $paper
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 3 } 'Real CF_HDROP clipboard paste did not import the chosen PNG file'
        if(@(Notes-CaptureReferences $doc)[-1] -ne $nativePng -or @(Get-ChildItem -LiteralPath $assets -File).Count -ne $count){
            throw 'Same bytes from clipboard/file did not reuse the workspace attachment'
        }
        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'v5',$null,'')
        Notes-PasteAtEnd $id $paper
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 4 } 'Real Ctrl+V did not read Windows CF_DIBV5'
        $v5=@(Notes-CaptureReferences $doc)[-1]
        & python (Join-Path $PSScriptRoot 'screenshot-pixels.py') (Join-Path $assets $v5) 2 1 0 0 132 67 23 73 1 0 140 90 31 191
        if ($LASTEXITCODE -ne 0) { throw 'CF_DIBV5 explicit partial alpha or RGB was lost' }

        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'dib',$null,'')
        Notes-PasteAtEnd $id $paper
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 5 } 'Real Ctrl+V did not receive an ordinary CF_DIB'
        $dib=@(Notes-CaptureReferences $doc)[-1]
        & python (Join-Path $PSScriptRoot 'screenshot-pixels.py') (Join-Path $assets $dib) 2 1 0 0 156 86 16 255 1 0 23 72 182 255
        if ($LASTEXITCODE -ne 0) { throw '24-bit DIB padding or opaque alpha was misinterpreted' }

        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'text',$null,'plain clipboard text')
        Notes-PasteAtEnd $id $paper
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc).EndsWith('plain clipboard text') } 'Explicit native paste broke plain text'
        Note 'SCREEN CLIPBOARD: actual Ctrl+V PNG-first original bytes, CF_HDROP dedup, DIBV5 alpha, DIB opaque, and ordinary Unicode text verified.'

        $beforeFailure=[PaColdPointer]::ReadNotesFixture($doc)
        Rename-Item -LiteralPath $assets -NewName 'assets-moved-by-fixture'
        try{
            [IO.File]::WriteAllText($assets,'synthetic obstruction')
            [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'png',$bytes,'')
            Notes-PasteAtEnd $id $paper
            Confirm-Condition { ((Notes-State $id $paper) -band 0x1800) -eq 0x1000 } 'Blocked local storage did not produce an import error'
            if([PaColdPointer]::ReadNotesFixture($doc) -cne $beforeFailure){throw 'Storage failure left a dangling Markdown reference'}
        }finally{
            Remove-Item -LiteralPath $assets -Force
            Rename-Item -LiteralPath (Join-Path $folder 'assets-moved-by-fixture') -NewName 'assets'
        }
        [PaColdPointer]::ProvideClipboard($pattern.Hwnd,'png',[IO.File]::ReadAllBytes($uhd),'')
        $timer=[Diagnostics.Stopwatch]::StartNew()
        Notes-PasteAtEnd $id $paper
        try {
            Confirm-Condition { [PaColdPointer]::PaperColour($id,$paper,33,172,217) } '4K clipboard paste did not compose a real thumbnail'
        }catch{
            Note "SCREEN 4K EVIDENCE: committed-refs=$(@(Notes-CaptureReferences $doc).Count), bits=$(Notes-State $id $paper), foreground=$([PaColdPointer]::GetForegroundWindow() -eq $paper), pinned=$([PaColdPointer]::Pinned($id,$paper))"
            throw
        }
        $bigPaint=$timer.Elapsed.TotalMilliseconds
        Confirm-Condition { (Notes-Durable $id $paper) -and @(Notes-CaptureReferences $doc).Count -eq 6 } '4K clipboard image did not persist its reference'
        Note ('SCREEN 4K: one warm clipboard/input workflow to sampled visible thumbnail {0:N1} ms, incl. pointer, key and observer; not physical screen-capture P95' -f $bigPaint)
        $saved=[PaColdPointer]::ReadNotesFixture($doc)
        $app.Kill();$null=$app.WaitForExit(4000);$app.Dispose()
        $app=[Diagnostics.Process]::Start($psi)
        $null=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $paper=Wait-Owned $app 'PA Work Tools · 独立便签' $false $true
        if([PaColdPointer]::ReadNotesFixture($doc) -cne $saved -or ![PaColdPointer]::Pinned([uint32]$app.Id,$paper) -or
            @(Get-ChildItem -LiteralPath $assets -File).Count -ne 5){
            throw 'Restart did not preserve exact screenshot Markdown, deduped assets and pin'
        }
        Note 'SCREEN CAPTURE PASS: real region pixels, three cancellations, mixed clipboard/image/file/text, dedup, bounded storage failure and shipping EXE restart.'
        return $true
    }finally{
        if([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        foreach($k in @(0x1b,0xa2,0x23)){if([PaColdPointer]::KeyHeld($k)){[PaColdPointer]::Key($k,$false)}}
        if($pattern){
            try{[PaColdPointer]::ProvideClipboard($pattern.Hwnd,'clear',$null,'')}catch{}
            $pattern.Dispose()
        }
        [PaColdPointer]::Move($pointer)
        if(!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}

function Reveal-NotesBarByHover([uint32]$Id,[IntPtr]$Bar){
    $grip=[PaColdPointer]::Frame($Bar)
    $dpi=[PaColdPointer]::GetDpiForWindow($Bar)
    if($grip.Height -gt [Math]::Ceiling(13*$dpi/96) -or $grip.Width -gt [Math]::Ceiling(110*$dpi/96)){
        throw "Folded Bar is not the thin hover grip: $grip"
    }
    if($null -ne (Find-AccessibleControl $Bar '展开便签工具栏')){throw 'Obsolete labelled expansion button still exists'}
    Confirm-Condition { ([PaColdPointer]::Request($Id,$Bar,0x83d6,[IntPtr]::Zero).ToUInt64() -band 0x40) -ne 0 } 'New grip was not armed for a fresh entry'
    $style=[PaColdPointer]::Request($Id,$Bar,0x83d9,[IntPtr]::Zero).ToUInt64()
    if(($style -band 0x80000000L) -eq 0 -or ($style -band 0x00cc0000L) -ne 0){throw "Collapsed Bar still carries a native caption/resize frame: $style"}
    $before=[PaColdPointer]::GetForegroundWindow()
    $point=[PaColdPointer]::ClientPoint($Id,$Bar,[int]($grip.Width/2),[int]($grip.Height/2))
    if([PaColdPointer]::WindowFromPoint($point) -ne $Bar -or [PaColdPointer]::Held()){throw 'Grip is not an owned native input target'}
    $clock=[Diagnostics.Stopwatch]::StartNew()
    [PaColdPointer]::Move($point)
    Confirm-Condition { ((Notes-State $Id $Bar) -shr 8) -eq 0 -and [PaColdPointer]::IsWindowVisible($Bar) } 'Hover alone did not expand the same toolbar HWND'
    if([PaColdPointer]::GetForegroundWindow() -ne $before){throw 'Hover expansion stole foreground focus'}
    $expandedStyle=[PaColdPointer]::Request($Id,$Bar,0x83d9,[IntPtr]::Zero).ToUInt64()
    if(($expandedStyle -band 0x00c80000L) -ne 0x00c80000L -or ($expandedStyle -band 0x80000000L) -ne 0){throw 'Hover failed to restore the standard native caption on the same HWND'}
    Note ('NOTES BAR HOVER: {0}x{1} px grip; hover-only expansion {2:N1} ms, popup->caption native styles verified, foreground unchanged' -f $grip.Width,$grip.Height,$clock.Elapsed.TotalMilliseconds)
}

function Test-NotesFileMenu([Diagnostics.Process]$App,[IntPtr]$Bar){
    $id=[uint32]$App.Id
    Click-AccessibleControl $id $Bar '文件'
    $menu=Wait-Owned $App 'PA Work Tools · 便签菜单' $false $true
    $labels=@('新建工作区','打开／重新定位','打开目录','备份工作区')
    Confirm-Condition {
        @($labels|Where-Object {$null -ne (Find-AccessibleControl $menu $_)}).Count -eq 4
    } 'A vertical file action is missing'
    $rect=[PaColdPointer]::Frame($menu)
    $bounds=@($labels|ForEach-Object {(Find-AccessibleControl $menu $_).Current.BoundingRectangle})
    for($i=0;$i -lt 4;$i++){
        $b=$bounds[$i]
        if($b.IsEmpty -or $b.Left -lt $rect.Left -or $b.Right -gt $rect.Right -or
            $b.Top -lt $rect.Top -or $b.Bottom -gt $rect.Bottom -or
            ($i -gt 0 -and ($b.Top -lt $bounds[$i-1].Bottom-1 -or [Math]::Abs($b.Left-$bounds[0].Left)>1))){
            throw "File actions are clipped or not a single vertical column at row $i"
        }
    }
    $second=$bounds[1]
    $point=[PaColdPointer+Point]::new([int]($second.Left+$second.Width/2),[int]($second.Top+$second.Height/2))
    [PaColdPointer]::Move($point)
    Confirm-Condition { (((Notes-State $id $menu) -shr 8) -band 255) -eq 1 } 'File row did not highlight on real hover'
    Start-Sleep -Milliseconds 1000
    if(![PaColdPointer]::IsWindowVisible($menu) -or ((Notes-State $id $Bar) -shr 8) -ne 0){
        throw 'Moving into the owned file menu allowed toolbar auto-collapse'
    }
    [PaColdPointer]::NotesMenuKey($id,$menu,0x26)
    Confirm-Condition { (((Notes-State $id $menu) -shr 8) -band 255) -eq 0 } 'File Up did not select the preceding row'
    [PaColdPointer]::NotesMenuKey($id,$menu,0x28)
    Confirm-Condition { (((Notes-State $id $menu) -shr 8) -band 255) -eq 1 } 'File Down did not select the next row'
    # The selected row opens the ordinary folder picker. Cancel the owned
    # #32770 dialog without touching any disk choice or creating a workspace.
    [PaColdPointer]::NotesMenuKey($id,$menu,0x0d)
    $picker=Wait-Owned $App '#32770' $true $true
    Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $picker } 'Keyboard Enter did not open the native owned folder picker'
    [PaColdPointer]::NotesMenuKey($id,$picker,0x1b)
    Confirm-Condition { ![PaColdPointer]::IsWindowVisible($picker) } 'Folder picker did not cancel'
    # The distinct first row must also reach its real entry point by mouse.
    # Cancel both dialogs: no filesystem choice or production workspace.
    if(((Notes-State $id $Bar) -shr 8) -ne 0){Reveal-NotesBarByHover $id $Bar}
    Click-AccessibleControl $id $Bar '文件'
    $menu=Wait-Owned $App 'PA Work Tools · 便签菜单' $false $true
    Click-AccessibleControl $id $menu '新建工作区'
    $picker=Wait-Owned $App '#32770' $true $true
    Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $picker } 'New-workspace row mouse click did not open its native picker'
    [PaColdPointer]::NotesMenuKey($id,$picker,0x1b)
    Confirm-Condition { ![PaColdPointer]::IsWindowVisible($picker) } 'New-workspace picker did not cancel'
    # Re-open with a real toolbar click and exercise Esc on the menu itself.
    if(((Notes-State $id $Bar) -shr 8) -ne 0){Reveal-NotesBarByHover $id $Bar}
    Click-AccessibleControl $id $Bar '文件'
    $menu=Wait-Owned $App 'PA Work Tools · 便签菜单' $false $true
    Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $menu } 'Reopened file menu did not own navigation'
    [PaColdPointer]::NotesMenuKey($id,$menu,0x1b)
    Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'File Escape did not dismiss the normal menu'
    Note 'NOTES FILE MENU PASS: four complete vertical actual UIA bounds, hover highlight, Up/Down/Enter and distinct mouse-create opened actual native folder pickers, cancel, Escape, no background auto-fold inside menu.'
}

function Test-NotesEditingAndBar([string]$Exe){
    $fx=New-Fixture 'candidate-notes-keyboard-bar' $false
    $workspace=Join-Path $fx.folder 'workspace'
    $drafts=Join-Path $workspace 'notes'
    $null=New-Item -ItemType Directory -Path $drafts,(Join-Path $workspace 'assets'),(Join-Path $workspace '.recovery') -Force
    $ws='9681a67e-5e0f-4036-b7e6-2f349cb87e17'
    $fixed='80935a74-16a0-4e8d-9677-fe6611655cb9';$normal='9a735032-8389-4a8c-ace0-19a98eebe09a'
    $marks=@{};$marks[$fixed]=@{ title='Key witness';open=$true;pinned=$true }
    $marks[$normal]=@{ title='Other paper';open=$true;pinned=$false }
    @{version=1;id=$ws;name='Isolated typing';groups=@{};notes=$marks} |
        ConvertTo-Json -Depth 6 -Compress | Set-Content -LiteralPath (Join-Path $workspace 'workspace.json') -Encoding utf8NoBOM
    $frames=@{};$frames[$ws]=@{}
    $frames[$ws][$fixed]=@{monitor='fixture-primary-fallback';x=24;y=128;width=310;height=285}
    $frames[$ws][$normal]=@{monitor='fixture-primary-fallback';x=366;y=144;width=296;height=242}
    $prefs=Join-Path $fx.profile 'notes-prefs.json'
    @{version=1;enabled=$true;login=$false;hotkey='Shift+F1';opacity=100;current=$ws;workspaces=@(@{id=$ws;path=$workspace});note_frames=$frames} |
        ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $prefs -Encoding utf8NoBOM
    $doc=Join-Path $drafts "$fixed.md"
    [IO.File]::WriteAllText($doc,'QR')
    [IO.File]::WriteAllText((Join-Path $drafts "$normal.md"),'Untouched by toolbar')
    $nl=[string][char]10;$tab=[string][char]9
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$fx.folder
    $psi.Environment['LOCALAPPDATA']=$fx.local
    $psi.Environment['APPDATA']=$fx.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $app=[Diagnostics.Process]::Start($psi)
    $cursor=[PaColdPointer]::Cursor()
    try {
        $id=[uint32]$app.Id
        $null=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $bar=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 2 } 'Editing fixture did not show two original papers'
        $papers=@([PaColdPointer]::Notes($id))
        $paper=$papers | Where-Object { [PaColdPointer]::Pinned($id,$_) } | Select-Object -First 1
        $ordinary=$papers | Where-Object { $_ -ne $paper } | Select-Object -First 1
        [PaColdPointer]::NotesClick($id,$paper,28,61)
        Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $paper -and ((Notes-State $id $paper) -band 0x2000) -ne 0 } 'Editor did not get actual keyboard focus'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'select-left')
        [PaColdPointer]::NotesSpecial($id,$paper,'tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq '  QR' -and ((Notes-State $id $paper) -band 0x0f802000) -eq 0x02002000 } 'Default Tab did not indent its source row by two spaces and retain editor focus'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        try {
            Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq 'QR' } 'One undo did not restore the Tab selection and source'
        }catch{
            Note "NOTES KEYS UNDO EVIDENCE: state=$(Notes-State $id $paper) synthetic-source=$([PaColdPointer]::ReadNotesFixture($doc)) foreground=$([PaColdPointer]::GetForegroundWindow() -eq $paper)"
            throw
        }
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'1. ListOne')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'ListTwo')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        $lists='QR'+$nl+'1. ListOne'+$nl+'2. ListTwo'+$nl
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($lists+'3. ') } 'Physical Enter did not increment the ordered list'
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $lists } 'Physical Enter on the empty ordered item did not exit the list'
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        # CommonMark treats a blank line alone as a loose continuation
        # of the first list. Type a real paragraph to start a second list.
        [PaColdPointer]::NotesTyping($id,$paper,'Tasks')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        $tasks=$lists+$nl+'Tasks'+$nl
        [PaColdPointer]::NotesTyping($id,$paper,'[] 1.')
        [PaColdPointer]::Key(0x20,$true);[PaColdPointer]::Key(0x20,$false)
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($tasks+'1. [ ] ') } 'Keyboard shorthand did not produce canonical numbered task source'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($tasks+'[] 1.') } 'One undo did not reverse just the shortcut'
        [PaColdPointer]::Key(0x20,$true);[PaColdPointer]::Key(0x20,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'TaskOne')
        Confirm-Condition { ((Notes-State $id $paper) -band 0xc000) -eq 0x4000 } 'Active numbered task did not retain source-node editing with its checkbox control'
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'TaskTwo')
        $taskText=$tasks+'1. [ ] TaskOne'+$nl+'2. [ ] TaskTwo'
        try { Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $taskText } 'Numbered task source failed to continue' }catch{ Note ('NOTES KEYS EVIDENCE: fixture source tail '+((([PaColdPointer]::ReadNotesFixture($doc) -split [char]10)|Select-Object -Last 5) -join '|'));throw }
        Confirm-Condition { ((Notes-State $id $paper) -band 0xc000) -eq 0x8000 } 'Inactive checkbox did not render'
        [PaColdPointer]::NotesSpecial($id,$paper,'back-tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and ((Notes-State $id $paper) -band 0x2000) -ne 0 -and [PaColdPointer]::GetForegroundWindow() -eq $paper -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $taskText } 'Shift+Tab on an unindented task changed text or took editor focus'
        [PaColdPointer]::NotesClick($id,$paper,28,61)
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        $fence=([string][char]96)*3
        [PaColdPointer]::NotesTyping($id,$paper,($fence+'text'))
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'[] 1. ')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'1. code')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,$fence)
        $final=$taskText+$nl+$nl+$fence+'text'+$nl+'[] 1. '+$nl+'1. code'+$nl+$fence
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $final } 'Shift+Enter or fenced source acquired unexpected list formatting'
        Confirm-Condition {
            $bits=[PaColdPointer]::Request($id,$paper,0x83db,[IntPtr]::Zero).ToUInt64()
            $x=[int]($bits -band 65535);$y=[int](($bits -shr 16) -band 65535)
            $w=[int](($bits -shr 32) -band 65535);$h=[int](($bits -shr 48) -band 65535)
            $scale=[PaColdPointer]::GetDpiForWindow($paper)/96
            $w -gt 20 -and $h -gt 0 -and [PaColdPointer]::OwnedPixel($id,$paper,[int](($x+$w-8)/$scale),[int](($y+$h/2)/$scale),228,228,228)
        } 'Actual active fenced code row did not paint the lightweight gray background'
        Note 'NOTES KEYS PASS: actual default Tab indents by two spaces and stays focused; one undo; actual Enter numbers tasks; active raw/inactive checkbox; Shift+Tab outdent; literal fenced typing and gray code-row pixels.'

        $originalFrame=[PaColdPointer]::Frame($bar)
        $paperFrame=[PaColdPointer]::Frame($paper).ToString()
        Click-AccessibleControl $id $bar '收起便签工具栏'
        Confirm-Condition {
            ((Notes-State $id $bar) -shr 8) -eq 1 -and [PaColdPointer]::IsWindowVisible($bar) -and
               ([PaColdPointer]::Frame($bar)).Width -lt ($originalFrame.Width/2) -and
               [PaColdPointer]::IsWindowVisible($paper) -and [PaColdPointer]::IsWindowVisible($ordinary)
        } 'Manual toolbar collapse was not a smaller same HWND or hid an ordinary/pinned note'
        Confirm-Condition { ([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).bar_manually_collapsed } 'Explicit collapse state did not persist'
        Notes-Hotkey
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($bar) -and @([PaColdPointer]::Notes($id)).Count -eq 0 } 'Global shortcut did not fully hide the collapsed toolbar and all notes'
        Notes-Hotkey
        Confirm-Condition {
            ((Notes-State $id $bar) -shr 8) -eq 1 -and [PaColdPointer]::IsWindowVisible($bar) -and
            [PaColdPointer]::IsWindowVisible($paper) -and [PaColdPointer]::IsWindowVisible($ordinary)
        } 'Global shortcut did not revive the exact windows and preserved small toolbar'
        $manualStamp=(Get-Item -LiteralPath $prefs).LastWriteTimeUtc
        Reveal-NotesBarByHover $id $bar
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 0 -and [PaColdPointer]::Frame($bar).ToString() -ceq $originalFrame.ToString() } 'Explicit expansion moved or failed to grow the original bar'
        # Windows cannot replace a target while our read handle is open.
        # Wait for new-file metadata, then verify the actual saved bytes.
        Confirm-Condition { (Get-Item -LiteralPath $prefs).LastWriteTimeUtc -ne $manualStamp -and
            !([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).bar_manually_collapsed } 'First real hover did not consume the manual collapse preference'

        Test-NotesFileMenu $app $bar
        # Cross from a native blank caption to a client control; neither
        # USER32 tracking zone is a true leave from the whole toolbar.
        $middle=[PaColdPointer+Point]::new($originalFrame.Left+($originalFrame.Width/2),$originalFrame.Top+21)
        [PaColdPointer]::Move($middle)
        Confirm-Condition { [PaColdPointer]::WindowFromPoint([PaColdPointer]::Cursor()) -eq $bar -and [PaColdPointer]::Hint($id,$bar,$middle) -eq 2 } 'Original blank caption was no longer draggable'
        Start-Sleep -Milliseconds 1000
        if(((Notes-State $id $bar) -shr 8) -ne 0){throw 'Toolbar collapsed while hovered'}
        [PaColdPointer]::NotesClick($id,$paper,27,60)
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 2 } 'Ordinary mouse leave without a drag did not fold the toolbar'
        if([PaColdPointer]::GetForegroundWindow() -ne $paper){throw 'Ordinary auto-fold took the paper focus'}
        Reveal-NotesBarByHover $id $bar
        [PaColdPointer]::Move($middle)
        Confirm-Condition { [PaColdPointer]::WindowFromPoint([PaColdPointer]::Cursor()) -eq $bar -and [PaColdPointer]::Hint($id,$bar,$middle) -eq 2 } 'Re-expanded Bar did not own its native caption point'
        $signalsBefore=[PaColdPointer]::Request($id,$bar,0x83d6,[IntPtr]::Zero).ToUInt64()
        [PaColdPointer]::Button($true)
        $thread=[PaColdPointer]::OwnerThread($id,$bar)
        Confirm-Condition { (([PaColdPointer]::Queue($thread)).Flags -band 2) -ne 0 } 'Mouse did not enter the real USER32 toolbar move loop'
        [PaColdPointer]::Move([PaColdPointer+Point]::new($middle.X+32,$middle.Y+39))
        Start-Sleep -Milliseconds 1000
        if(((Notes-State $id $bar) -shr 8) -ne 0){throw 'Toolbar collapsed during its native move loop'}
        [PaColdPointer]::Button($false)
        Confirm-Condition { (([PaColdPointer]::Queue($thread)).Flags -band 2) -eq 0 } 'Toolbar move loop did not unwind'
        $watch=[Diagnostics.Stopwatch]::StartNew()
        [PaColdPointer]::NotesClick($id,$paper,27,60)
        try{
            Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 2 } 'Mouse leave after ending the actual move loop did not fold the toolbar'
            if([PaColdPointer]::GetForegroundWindow() -ne $paper){throw 'Automatic fold took focus from the paper'}
        }catch{
            $signal=[PaColdPointer]::Request($id,$bar,0x83d6,[IntPtr]::Zero).ToUInt64()
            Note "NOTES BAR NATIVE: mode=$((Notes-State $id $bar) -shr 8), native-before=$signalsBefore after=$signal, foreground-paper=$([PaColdPointer]::GetForegroundWindow() -eq $paper)"
            throw
        }
        $signal=[PaColdPointer]::Request($id,$bar,0x83d6,[IntPtr]::Zero).ToUInt64()
        if((($signal -shr 16) -band 255) -eq (($signalsBefore -shr 16) -band 255)){throw 'Native capture exit did not re-arm pointer tracking'}
        Note ('NOTES BAR LEAVE: real move-loop exit/rearm and mouse departure to auto fold {0:N1} ms incl. synthetic click/observer; paper stayed foreground' -f $watch.Elapsed.TotalMilliseconds)
        if(![PaColdPointer]::Pinned($id,$paper) -or ![PaColdPointer]::IsWindowVisible($ordinary) -or
           [PaColdPointer]::Frame($paper).ToString() -ne $paperFrame -or [PaColdPointer]::ReadNotesFixture($doc) -cne $final){
            throw 'Folding the bar unexpectedly changed a paper or its Markdown'
        }
        Notes-Hotkey
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($bar) -and @([PaColdPointer]::Notes($id)).Count -eq 0 } 'Global hide lost the automatic collapsed Bar case'
        Notes-Hotkey
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 2 -and [PaColdPointer]::IsWindowVisible($paper) -and [PaColdPointer]::Pinned($id,$paper) } 'Global reveal lost the automatic collapsed state or pin'
        Reveal-NotesBarByHover $id $bar
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        Click-AccessibleControl $id $menu '工具栏自动收起：开'
        Click-AccessibleControl $id $menu '保存设置'
        Confirm-Condition { ((Notes-State $id $menu) -band 0x80000000L) -eq 0 -and ([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).auto_collapse_bar -eq $false } 'Auto collapse setting did not persist'
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'Settings did not dismiss'
        [PaColdPointer]::NotesClick($id,$paper,28,61)
        Start-Sleep -Milliseconds 1000
        if(((Notes-State $id $bar) -shr 8) -ne 0){throw 'Disabled auto-collapse continued to close the toolbar'}
        # A manual keyboard fold under a stationary cursor must not
        # immediately re-expand. Leave and fresh hover still work with auto-off.
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        [PaColdPointer]::NotesMenuKey($id,$menu,0x1b)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) -and [PaColdPointer]::GetForegroundWindow() -eq $bar } 'Menu Escape did not restore toolbar focus'
        $wide=[PaColdPointer]::Frame($bar)
        [PaColdPointer]::Move([PaColdPointer]::ClientPoint($id,$bar,[int]($wide.Width/2),5))
        [PaColdPointer]::NotesMenuKey($id,$bar,0x1b)
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 1 } 'Keyboard manual fold under pointer failed'
        Start-Sleep -Milliseconds 950
        if(((Notes-State $id $bar) -shr 8) -ne 1){throw 'Stationary cursor reopened the just-collapsed grip'}
        [PaColdPointer]::NotesClick($id,$paper,28,61)
        Reveal-NotesBarByHover $id $bar
        [PaColdPointer]::NotesClick($id,$paper,28,61)
        Start-Sleep -Milliseconds 950
        if(((Notes-State $id $bar) -shr 8) -ne 0){throw 'Manual hover reveal with auto-fold disabled did not remain expanded'}
        Note 'NOTES BAR PASS: same HWND manual fold, actual menu/hover/native-move protection, real mouse leave with no focus take, persisted opt-out and global restore of manual/auto + both original papers.'
        return $true
    }finally{
        if([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        foreach($key in @(0xa0,0xa2,0x0d,0x09,0x20,0x1b)){if([PaColdPointer]::KeyHeld($key)){
            if($key -ne 0x09){[PaColdPointer]::Key($key,$false)}
        }}
        [PaColdPointer]::Move($cursor)
        if(!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}

function Notes-TaskBox([uint32]$Id,[IntPtr]$Paper,[uint64]$Index){
    $bits=[PaColdPointer]::RequestWith($Id,$Paper,0x83d7,$Index,[IntPtr]::Zero).ToUInt64()
    return [PSCustomObject]@{ X=[int]($bits -band 65535); Y=[int](($bits -shr 16) -band 65535);
        Width=[int](($bits -shr 32) -band 65535); Height=[int](($bits -shr 48) -band 65535) }
}

function Notes-TaskColumn([uint32]$Id,[IntPtr]$Paper,[uint64]$Index){
    $bits=[PaColdPointer]::RequestWith($Id,$Paper,0x83d8,$Index,[IntPtr]::Zero).ToUInt64()
    return [PSCustomObject]@{ X=[int]($bits -band 65535); Y=[int](($bits -shr 16) -band 65535);
        Height=[int](($bits -shr 32) -band 65535) }
}
function Assert-NotesTaskColumns([uint32]$Id,[IntPtr]$Paper,[int]$First=0,[int]$Second=1){
    Confirm-Condition {
        $a=Notes-TaskBox $Id $Paper $First;$b=Notes-TaskBox $Id $Paper $Second
        $c=Notes-TaskColumn $Id $Paper $First;$d=Notes-TaskColumn $Id $Paper $Second
        $a.Width -gt 0 -and $b.Width -gt 0 -and $c.Height -gt 0 -and $d.Height -gt 0 -and
        [Math]::Abs($a.X-$b.X) -le 1 -and [Math]::Abs($a.Width-$b.Width) -le 1 -and
        [Math]::Abs($a.Height-$b.Height) -le 1 -and [Math]::Abs($c.X-$d.X) -le 1 -and
        [Math]::Abs($c.Height-$d.Height) -le 1
    } 'Same-level task checkbox edges, body origin or line heights drifted with task state or active row'
    $a=Notes-TaskBox $Id $Paper $First;$b=Notes-TaskBox $Id $Paper $Second
    $c=Notes-TaskColumn $Id $Paper $First;$d=Notes-TaskColumn $Id $Paper $Second
    Note "NOTES TASK COLUMNS: boxes X=$($a.X)/$($b.X) widths=$($a.Width)/$($b.Width), body X=$($c.X)/$($d.X), height=$($c.Height)/$($d.Height)"
}

function Test-NotesTaskActions([string]$Exe){
    $fx=New-Fixture 'candidate-notes-task-actions' $false
    Note ("NOTES OBSERVER: "+[PaColdPointer]::NotesObserverProof($fx.folder))
    $workspace=Join-Path $fx.folder 'workspace'
    $drafts=Join-Path $workspace 'notes'
    $null=New-Item -ItemType Directory -Path $drafts,(Join-Path $workspace 'assets'),(Join-Path $workspace '.recovery') -Force
    $ws='9681a67e-5e0f-4036-b7e6-2f349cb87e17'
    $note='80935a74-16a0-4e8d-9677-fe6611655cb9'
    $marks=@{};$marks[$note]=@{title='Task witness';open=$true;pinned=$true}
    @{version=1;id=$ws;name='Isolated tasks';groups=@{};notes=$marks} |
        ConvertTo-Json -Depth 6 -Compress | Set-Content -LiteralPath (Join-Path $workspace 'workspace.json') -Encoding utf8NoBOM
    $frames=@{};$frames[$ws]=@{}
    $frames[$ws][$note]=@{monitor='fixture-primary-fallback';x=24;y=128;width=360;height=285}
    $prefs=Join-Path $fx.profile 'notes-prefs.json'
    @{version=1;enabled=$true;login=$false;hotkey='Shift+F1';opacity=100;auto_collapse_bar=$false;current=$ws;workspaces=@(@{id=$ws;path=$workspace});note_frames=$frames} |
        ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $prefs -Encoding utf8NoBOM
    $doc=Join-Path $drafts "$note.md"
    $nl=[string][char]10
    $original='9. [ ] **TodoOne**'+$nl+'10. [x] TodoTwo'
    $checked='9. [x] **TodoOne**'+$nl+'10. [x] TodoTwo'
    [IO.File]::WriteAllText($doc,$original)
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false
    $psi.WorkingDirectory=$fx.folder
    $psi.Environment['LOCALAPPDATA']=$fx.local
    $psi.Environment['APPDATA']=$fx.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $cursor=[PaColdPointer]::Cursor()
    $app=[Diagnostics.Process]::Start($psi)
    try {
        $id=[uint32]$app.Id
        $null=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $bar=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 1 } 'Task fixture did not show its original paper'
        $paper=@([PaColdPointer]::Notes($id))[0]
        [PaColdPointer]::NotesClick($id,$paper,250,165)
        Confirm-Condition { [PaColdPointer]::GetForegroundWindow() -eq $paper -and ((Notes-State $id $paper) -band 0x102000) -eq 0x102000 } 'Default Ctrl+D or real editor focus is missing'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        Confirm-Condition { $b=Notes-TaskBox $id $paper 0; $b.Width -ge [PaColdPointer]::GetDpiForWindow($paper)*15/96 -and $b.Height -ge [PaColdPointer]::GetDpiForWindow($paper)*15/96 } 'Rendered checkbox is missing or too small'
        Assert-NotesTaskColumns $id $paper
        $box=Notes-TaskBox $id $paper 0
        # Shared default header paint, 100% opacity, in the actual two HWNDs.
        Confirm-Condition { [PaColdPointer]::OwnedPixel($id,$bar,300,3,242,222,160) -and
            [PaColdPointer]::OwnedPixel($id,$paper,115,3,242,222,160) } 'Default bar and note header did not paint their shared palette'
        $ink0=[PaColdPointer]::CheckboxInk($id,$paper,$box.X,$box.Y,$box.Width,$box.Height)
        if($ink0 -lt 0){throw 'Cannot observe the isolated unchecked box'}
        $at=[PaColdPointer]::ClientPoint($id,$paper,($box.X+[int]($box.Width/2)),($box.Y+[int]($box.Height/2)))
        [PaColdPointer]::ClickOwnedPoint($id,$paper,$at)
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $checked -and ((Notes-State $id $paper) -band 0xe0000) -eq 0xe0000 } 'Real checkbox click did not persist one checked marker and strike its body but not the marker'
        Confirm-Condition {
            $b=Notes-TaskBox $id $paper 0
            [PaColdPointer]::CheckboxInk($id,$paper,$b.X,$b.Y,$b.Width,$b.Height) -gt $ink0
        } 'The checked checkbox did not paint an actual interior tick'
        Assert-NotesTaskColumns $id $paper
        $tick=Notes-TaskBox $id $paper 0
        $ink1=[PaColdPointer]::CheckboxInk($id,$paper,$tick.X,$tick.Y,$tick.Width,$tick.Height)
        if([PaColdPointer]::GetForegroundWindow() -ne $paper -or ((Notes-State $id $paper) -band 0x2000) -eq 0){throw 'Checkbox click took focus from the editor'}
        # No caret reposition before Enter: the checkbox click must have
        # preserved the caret in the checked second item.
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($checked+$nl+'11. [ ] ') } 'Checked task Enter did not preserve the prior caret and continue as unchecked'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $checked } 'Undo did not remove one complete task continuation'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original -and ((Notes-State $id $paper) -band 0xe0000) -eq 0x80000 } 'One undo did not uncheck and remove the completion strike'
        [PaColdPointer]::NotesSpecial($id,$paper,'redo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $checked -and ((Notes-State $id $paper) -band 0xe0000) -eq 0xe0000 } 'Redo did not restore completion'
        Assert-NotesTaskColumns $id $paper
        # Same hit path in full source mode, but the literal token is shown.
        Click-AccessibleControl $id $paper '查看原文'
        Confirm-Condition { $b=Notes-TaskBox $id $paper 0; $b.Width -gt 0 -and ((Notes-State $id $paper) -band 0x200000) -eq 0x200000 } 'Source mode did not expose the literal task marker'
        $literal=Notes-TaskBox $id $paper 0
        [PaColdPointer]::ClickOwnedPoint($id,$paper,[PaColdPointer]::ClientPoint($id,$paper,($literal.X+[int]($literal.Width/2)),($literal.Y+[int]($literal.Height/2))))
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original -and ((Notes-State $id $paper) -band 0xe0000) -eq 0x80000 } 'Literal source checkbox did not toggle its own Markdown marker'
        Click-AccessibleControl $id $paper '查看原文'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'delete-line')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq '9. [ ] **TodoOne**' } 'Physical Ctrl+D did not remove the entire last logical line and its preceding newline'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original } 'One undo did not restore the complete line deletion'
        Click-AccessibleControl $id $paper '置顶便签'
        Confirm-Condition { ((Notes-State $id $paper) -band 0x2000) -eq 0 -and ![PaColdPointer]::Pinned($id,$paper) } 'Real title control did not leave editor focus'
        [PaColdPointer]::NotesSpecial($id,$paper,'delete-line')
        Start-Sleep -Milliseconds 500
        if([PaColdPointer]::ReadNotesFixture($doc) -cne $original){throw 'Ctrl+D mutated a note outside the editor focus'}
        Click-AccessibleControl $id $paper '置顶便签'
        Confirm-Condition { [PaColdPointer]::Pinned($id,$paper) } 'Title pin did not restore after scope test'
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        Click-AccessibleControl $id $menu 'Ctrl+D 删除整行：开'
        Click-AccessibleControl $id $menu '保存设置'
        Confirm-Condition { ((Notes-State $id $menu) -band 0x40000000) -eq 0 -and ([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).delete_line_hotkey -eq $false } 'Ctrl+D opt-out did not persist'
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'Settings did not dismiss'
        [PaColdPointer]::NotesClick($id,$paper,250,165)
        Confirm-Condition { ((Notes-State $id $paper) -band 0x102000) -eq 0x2000 } 'Saved opt-out did not propagate to the existing paper'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'delete-line')
        Start-Sleep -Milliseconds 500
        if([PaColdPointer]::ReadNotesFixture($doc) -cne $original){throw 'Disabled Ctrl+D still deleted the current row'}
        $app.Kill();$null=$app.WaitForExit(3000);$app.Dispose()
        $app=[Diagnostics.Process]::Start($psi)
        $id=[uint32]$app.Id
        $null=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $bar=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        Confirm-Condition { @([PaColdPointer]::Notes($id)).Count -eq 1 } 'Task fixture did not reopen after process restart'
        $paper=@([PaColdPointer]::Notes($id))[0]
        [PaColdPointer]::NotesClick($id,$paper,250,165)
        Confirm-Condition { ((Notes-State $id $paper) -band 0x102000) -eq 0x2000 } 'Ctrl+D was not disabled after restart'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'delete-line')
        Start-Sleep -Milliseconds 500
        if([PaColdPointer]::ReadNotesFixture($doc) -cne $original){throw 'Restart lost the persisted Ctrl+D opt-out'}
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        Click-AccessibleControl $id $menu 'Ctrl+D 删除整行：关'
        Click-AccessibleControl $id $menu '保存设置'
        Confirm-Condition { ((Notes-State $id $menu) -band 0x40000000) -ne 0 -and ([PaColdPointer]::ReadNotesFixture($prefs) | ConvertFrom-Json).delete_line_hotkey -eq $true } 'Ctrl+D did not re-enable'
        [PaColdPointer]::Key(0x1b,$true);[PaColdPointer]::Key(0x1b,$false)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'Settings did not dismiss after re-enable'
        [PaColdPointer]::NotesClick($id,$paper,250,165)
        Confirm-Condition { ((Notes-State $id $paper) -band 0x102000) -eq 0x102000 } 'Re-enabled preference did not reach the live editor'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'delete-line')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq '9. [ ] **TodoOne**' } 'Re-enabled actual Ctrl+D did not delete the line'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        [PaColdPointer]::NotesTyping($id,$paper,'- [ ] Same')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        [PaColdPointer]::NotesTyping($id,$paper,'Same')
        $bullets='9. [ ] **TodoOne**'+$nl+$nl+'- [ ] Same'+$nl+'- [ ] Same'
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $bullets } 'Real unnumbered task continuation failed'
        Assert-NotesTaskColumns $id $paper 1 2
        $bullet=Notes-TaskBox $id $paper 1
        [PaColdPointer]::ClickOwnedPoint($id,$paper,[PaColdPointer]::ClientPoint($id,$paper,($bullet.X+[int]($bullet.Width/2)),($bullet.Y+[int]($bullet.Height/2))))
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($bullets.Replace('- [ ] Same'+$nl+'- [ ] Same','- [x] Same'+$nl+'- [ ] Same')) } 'Actual unnumbered task toggle changed the wrong row'
        Assert-NotesTaskColumns $id $paper 1 2
        Click-AccessibleControl $id $bar '收起便签工具栏'
        Confirm-Condition { ((Notes-State $id $bar) -shr 8) -eq 1 -and [PaColdPointer]::IsWindowVisible($paper) } 'Theme grip fixture did not collapse without hiding the paper'
        Confirm-Condition { [PaColdPointer]::OwnedPixel($id,$bar,6,3,242,222,160) } 'Collapsed grip did not paint the shared default title colour'
        Reveal-NotesBarByHover $id $bar
        Note 'NOTES THEME PASS: default paper title, expanded Bar and folded grip actual shared colour at full opacity; paper stayed visible.'
        Note "NOTES TASKS PASS: real $($box.Width)x$($box.Height) physical-pixel checkbox, DPI=$([PaColdPointer]::GetDpiForWindow($paper)), interior ink=$ink0->$ink1, marker/body render evidence, exact source toggling, retained caret, unchecked Enter, one-step undo/redo, Ctrl+D editor-only + persisted opt-out/restart/re-enable."
        return $true
    }finally{
        if([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        foreach($key in @(0xa0,0xa2,0x0d,0x1b)){if([PaColdPointer]::KeyHeld($key)){[PaColdPointer]::Key($key,$false)}}
        [PaColdPointer]::Move($cursor)
        if(!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}

function Activate-NotesWorkbench([uint32]$Id,[IntPtr]$Work){
    # The floating Bar can physically cover the usual center-caption probe.
    # Select an exposed point on exactly the same native title strip, then
    # prove USER32 ownership and HTCAPTION both before and after pointer move.
    # No SetForegroundWindow, PostMessage activation, or input retry.
    $frame=[PaColdPointer]::Frame($Work)
    $middle=[PaColdPointer]::Start($Work,'top-caption',$true)
    $at=$null
    foreach($fraction in @(0.25,0.75,0.15,0.85,0.5)){
        $point=[PaColdPointer+Point]::new($frame.Left+[int]($frame.Width*$fraction),$middle.Y)
        if([PaColdPointer]::WindowFromPoint($point) -eq $Work -and [PaColdPointer]::Hint($Id,$Work,$point) -eq 2){
            $at=$point;break
        }
    }
    if($null -eq $at -or [PaColdPointer]::Held()){throw 'No exposed owned Workbench title point, or non-neutral mouse'}
    [PaColdPointer]::Move($at)
    Confirm-Condition {
        $actual=[PaColdPointer]::Cursor()
        [Math]::Abs($actual.X-$at.X) -le 2 -and [Math]::Abs($actual.Y-$at.Y) -le 2 -and
            [PaColdPointer]::WindowFromPoint($actual) -eq $Work -and [PaColdPointer]::Hint($Id,$Work,$actual) -eq 2
    } 'Pointer did not reach the selected real Workbench title strip'
    if([PaColdPointer]::Held()){throw 'Mouse not neutral at the exposed title'}
    [PaColdPointer]::Button($true)
    try{Start-Sleep -Milliseconds 40}finally{[PaColdPointer]::Button($false)}
    Confirm-Condition { ![PaColdPointer]::Held() -and [PaColdPointer]::GetForegroundWindow() -eq $Work } 'Actual exposed Workbench caption did not activate management'
    Note "NOTES WORKBENCH CAPTION: native exposed title owned, HTCAPTION=2, actual click foreground; midpoint-covered=$([PaColdPointer]::WindowFromPoint($middle) -ne $Work)"
}

function Test-NotesIndentAndPurge([string]$Exe){
    $fx=New-Fixture 'candidate-notes-indent-purge' $false
    $workspace=Join-Path $fx.folder 'workspace'
    $other=Join-Path $fx.folder 'other-workspace'
    $drafts=Join-Path $workspace 'notes'
    $recovery=Join-Path $workspace '.recovery'
    $assets=Join-Path $workspace 'assets'
    $appRecovery=Join-Path $fx.profile 'Notes/Recovery'
    $null=New-Item -ItemType Directory -Path $drafts,$recovery,$assets,$appRecovery,(Join-Path $other 'notes'),(Join-Path $other 'assets'),(Join-Path $other '.recovery') -Force
    $ws='9681a67e-5e0f-4036-b7e6-2f349cb87e17'
    $otherWs='b0451c12-dbe6-402f-9f26-7aa6c2af0380'
    $edit='80935a74-16a0-4e8d-9677-fe6611655cb9'
    $a='6e2231c1-01b9-4a2e-9096-a45cb06ca111'
    $b='6e2231c1-01b9-4a2e-9096-a45cb06ca222'
    $keep='6e2231c1-01b9-4a2e-9096-a45cb06ca333'
    $marks=@{};$marks[$edit]=@{title='Indent witness';open=$true;pinned=$false}
    $marks[$a]=@{title='Purge A';trashed=$true}
    $marks[$b]=@{title='Purge B';trashed=$true}
    $marks[$keep]=@{title='Keep trash';trashed=$true}
    $index=Join-Path $workspace 'workspace.json'
    @{version=1;id=$ws;name='Isolated indent and purge';groups=@{};notes=$marks} |
        ConvertTo-Json -Depth 6 -Compress | Set-Content -LiteralPath $index -Encoding utf8NoBOM
    $outside=@{};$outside[$a]=@{title='Other workspace same UUID';trashed=$true}
    @{version=1;id=$otherWs;name='Other isolated workspace';groups=@{};notes=$outside} |
        ConvertTo-Json -Depth 6 -Compress | Set-Content -LiteralPath (Join-Path $other 'workspace.json') -Encoding utf8NoBOM
    [IO.File]::WriteAllText((Join-Path $other "notes/$a.md"),'must survive')
    [IO.File]::WriteAllText((Join-Path $appRecovery "$otherWs-$a.md"),'other recovery')
    $doc=Join-Path $drafts "$edit.md";$nl=[string][char]10;$crlf=([string][char]13)+$nl;$tab=[string][char]9
    $original='alpha'+$crlf+'beta'+$crlf+'gamma'
    [IO.File]::WriteAllText($doc,$original)
    $asset=Join-Path $assets 'shared.png'
    [IO.File]::WriteAllBytes($asset,[byte[]](23,42,85,171))
    foreach($n in @($a,$b,$keep)){
        [IO.File]::WriteAllText((Join-Path $drafts "$n.md"),'![shared](../assets/shared.png)')
        [IO.File]::WriteAllText((Join-Path $recovery "$n.previous.md"),'previous')
        [IO.File]::WriteAllText((Join-Path $appRecovery "$ws-$n.md"),'recovery')
    }
    $frames=@{};$frames[$ws]=@{};$frames[$ws][$edit]=@{monitor='fixture-primary-fallback';x=24;y=128;width=350;height=330}
    $prefs=Join-Path $fx.profile 'notes-prefs.json'
    @{version=1;enabled=$true;login=$false;hotkey='Shift+F1';opacity=100;auto_collapse_bar=$false;current=$ws;
        workspaces=@(@{id=$ws;path=$workspace},@{id=$otherWs;path=$other});note_frames=$frames} |
        ConvertTo-Json -Depth 8 -Compress | Set-Content -LiteralPath $prefs -Encoding utf8NoBOM
    $psi=[Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute=$false;$psi.WorkingDirectory=$fx.folder
    $psi.Environment['LOCALAPPDATA']=$fx.local;$psi.Environment['APPDATA']=$fx.roam
    $psi.Environment['PA_CI_STARTUP_TRACE']='1';[void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $cursor=[PaColdPointer]::Cursor();$app=[Diagnostics.Process]::Start($psi)
    try{
        $id=[uint32]$app.Id
        $work=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $bar=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        $paper=Wait-Owned $app 'PA Work Tools · 独立便签' $false $true
        [PaColdPointer]::NotesClick($id,$paper,240,155)
        [PaColdPointer]::NotesSpecial($id,$paper,'select-all')
        [PaColdPointer]::NotesSpecial($id,$paper,'tab')
        $indented='  alpha'+$crlf+'  beta'+$crlf+'  gamma'
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $indented } 'Real multi-line default indent did not preserve CRLF'
        [PaColdPointer]::NotesSpecial($id,$paper,'back-tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original } 'Real Shift+Tab did not unindent the complete selection'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $indented } 'One undo did not restore the multi-line outdent'
        [PaColdPointer]::NotesSpecial($id,$paper,'undo')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original } 'One undo did not restore the multi-line indent'
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        Click-AccessibleControl $id $menu '增加空格'
        Click-AccessibleControl $id $menu '增加空格'
        $stamp=(Get-Item -LiteralPath $prefs).LastWriteTimeUtc
        Click-AccessibleControl $id $menu '保存设置'
        Confirm-Condition { (Get-Item -LiteralPath $prefs).LastWriteTimeUtc -ne $stamp -and
            ([PaColdPointer]::ReadNotesFixture($prefs)|ConvertFrom-Json).indent_spaces -eq 4 } 'Four-space preference did not durably save'
        [PaColdPointer]::NotesMenuKey($id,$menu,0x1b)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'Indent setting menu did not dismiss'
        [PaColdPointer]::NotesClick($id,$paper,240,155)
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'tab')
        $four='alpha'+$crlf+'beta'+$crlf+'    gamma'
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $four } 'Live editor did not apply four-space setting'
        [PaColdPointer]::NotesSpecial($id,$paper,'back-tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original } 'Four-space reverse did not restore the last logical row'
        Click-AccessibleControl $id $bar '便签设置'
        $menu=Wait-Owned $app 'PA Work Tools · 便签菜单' $false $true
        Click-AccessibleControl $id $menu '缩进：空格'
        $stamp=(Get-Item -LiteralPath $prefs).LastWriteTimeUtc
        Click-AccessibleControl $id $menu '保存设置'
        Confirm-Condition { (Get-Item -LiteralPath $prefs).LastWriteTimeUtc -ne $stamp -and
            ([PaColdPointer]::ReadNotesFixture($prefs)|ConvertFrom-Json).indent_tabs -eq $true } 'Literal tab setting did not persist'
        [PaColdPointer]::NotesMenuKey($id,$menu,0x1b)
        Confirm-Condition { ![PaColdPointer]::IsWindowVisible($menu) } 'Tab mode settings did not dismiss'
        $app.Kill();$null=$app.WaitForExit(3000);$app.Dispose()
        $app=[Diagnostics.Process]::Start($psi);$id=[uint32]$app.Id
        $work=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $bar=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        $paper=Wait-Owned $app 'PA Work Tools · 独立便签' $false $true
        [PaColdPointer]::NotesClick($id,$paper,240,155)
        Confirm-Condition { ((Notes-State $id $paper) -band 0x0f800000) -eq 0x04800000 } 'Restart did not apply saved tab/width setting'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ('alpha'+$crlf+'beta'+$crlf+$tab+'gamma') -and ((Notes-State $id $paper) -band 0x10000) -ne 0 } 'Actual literal U+0009 indent was not rendered and persisted after restart'
        [PaColdPointer]::NotesSpecial($id,$paper,'back-tab')
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $original } 'Literal reverse did not remove the tab'
        [PaColdPointer]::NotesSpecial($id,$paper,'end')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        [PaColdPointer]::NotesSpecial($id,$paper,'literal-enter')
        [PaColdPointer]::NotesTyping($id,$paper,'1. []')
        [PaColdPointer]::Key(0x20,$true);[PaColdPointer]::Key(0x20,$false)
        $prefix=$original+$nl+$nl
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq ($prefix+'1. [ ] ') } 'Postfix task shortcut lost its exact trailing space'
        [PaColdPointer]::NotesTyping($id,$paper,'task')
        [PaColdPointer]::Key(0x0d,$true);[PaColdPointer]::Key(0x0d,$false)
        $complete=$prefix+'1. [ ] task'+$nl+'2. [ ] '
        Confirm-Condition { (Notes-Durable $id $paper) -and [PaColdPointer]::ReadNotesFixture($doc) -ceq $complete } 'Task auto-numbering lost its trailing space'
        Note 'NOTES INDENT PASS: actual multiline CRLF Tab/Shift+Tab + one-step undo, four-space setting live, literal U+0009 after restart, postfix 1. [] and continued unchecked item exact trailing space.'
        Activate-NotesWorkbench $id $work
        Click-AccessibleControl $id $work '便签'
        Click-AccessibleControl $id $work '分组和回收区'
        Click-AccessibleControl $id $work '回收区'
        Click-AccessibleControl $id $work '☐ Purge A' $true
        Click-AccessibleControl $id $work '☐ Purge B' $true
        Click-AccessibleControl $id $work '永久删除选中便签'
        Confirm-Condition { $null -ne (Find-AccessibleControl $work '确认永久删除 2 张') } 'Explicit exact-count second confirmation absent'
        Click-AccessibleControl $id $work '取消永久删除'
        Confirm-Condition {
            $null -eq (Find-AccessibleControl $work '确认永久删除 2 张') -and
                $null -ne (Find-AccessibleControl $work '☑ Purge A' $true) -and
                $null -ne (Find-AccessibleControl $work '☑ Purge B' $true)
        } 'Canceled confirmation did not disappear while retaining the two explicit choices'
        if(!(Test-Path (Join-Path $drafts "$a.md")) -or !(Test-Path (Join-Path $drafts "$b.md"))){throw 'Canceled confirmation deleted a document'}
        Click-AccessibleControl $id $work '永久删除选中便签'
        Confirm-Condition { $null -ne (Find-AccessibleControl $work '确认永久删除 2 张') } 'Second request did not paint a new exact-count confirmation'
        $stamp=(Get-Item -LiteralPath $index).LastWriteTimeUtc
        $stageWitness=Join-Path $appRecovery ('.pa-notes-purge-'+[Guid]::Empty.ToString()+"/$ws-$a.md")
        Note "NOTES PURGE PRECONDITION: actual two selected after cancel; application recovery staging UTF16=$($stageWitness.Length), original index entries=4"
        Click-AccessibleControl $id $work '确认永久删除 2 张'
        try {
            Confirm-Condition {
                if((Get-Item -LiteralPath $index).LastWriteTimeUtc -eq $stamp){return $false}
                $saved=[PaColdPointer]::ReadNotesFixture($index)|ConvertFrom-Json -AsHashtable
                !$saved.notes.ContainsKey($a) -and !$saved.notes.ContainsKey($b) -and $saved.notes.ContainsKey($keep) -and $saved.notes.ContainsKey($edit) -and
                    !(Test-Path (Join-Path $drafts "$a.md")) -and !(Test-Path (Join-Path $drafts "$b.md"))
            } 'Confirmed selected-only purge did not commit exact index and files'
        }finally{
            $null=Export-CandidateTrace $id $work $fx.profile 'candidate-notes-purge' $false 0
            $trace=Get-Content -LiteralPath (Join-Path $fx.profile 'workbench-input-ci.txt') -Raw
            $stages=@([regex]::Matches($trace,'stage=notes-purge-[a-z-]+')|ForEach-Object {$_.Value})
            $saved=[PaColdPointer]::ReadNotesFixture($index)|ConvertFrom-Json -AsHashtable
            Note "NOTES PURGE EVIDENCE: stages=$($stages -join ','); index-stamp-changed=$((Get-Item -LiteralPath $index).LastWriteTimeUtc -ne $stamp) entries=$($saved.notes.Count) A=$($saved.notes.ContainsKey($a)) B=$($saved.notes.ContainsKey($b)) fileA=$(Test-Path (Join-Path $drafts "$a.md")) fileB=$(Test-Path (Join-Path $drafts "$b.md"))"
        }
        if($stages -notcontains 'stage=notes-purge-confirm-dispatched' -or $stages -notcontains 'stage=notes-purge-controller-enter' -or $stages -notcontains 'stage=notes-purge-committed'){throw 'Actual confirmed request did not traverse UI dispatch, controller and zero-residual transaction'}
        foreach($n in @($a,$b)){
            if((Test-Path (Join-Path $recovery "$n.previous.md")) -or (Test-Path (Join-Path $appRecovery "$ws-$n.md"))){throw 'Purged selected note recovery was retained'}
        }
        $backup=[PaColdPointer]::ReadNotesFixture((Join-Path $recovery 'workspace.json'))|ConvertFrom-Json -AsHashtable
        if($backup.notes.ContainsKey($a) -or $backup.notes.ContainsKey($b)){throw 'Purged IDs are still in the app recovery index'}
        if([PaColdPointer]::ReadNotesFixture((Join-Path $drafts "$keep.md")) -cne '![shared](../assets/shared.png)' -or
            [PaColdPointer]::ReadNotesFixture((Join-Path $other "notes/$a.md")) -cne 'must survive' -or
            [PaColdPointer]::ReadNotesFixture((Join-Path $appRecovery "$otherWs-$a.md")) -cne 'other recovery' -or
            [Convert]::ToHexString([IO.File]::ReadAllBytes($asset)) -cne '172A55AB' -or
            [PaColdPointer]::ReadNotesFixture($doc) -cne $complete){throw 'Purge affected shared asset, unrelated note, active editor or another workspace'}
        Confirm-Condition {
            $residual=@($drafts,$recovery,$appRecovery | ForEach-Object {
                Get-ChildItem -LiteralPath $_ -Directory -Filter '.pa-notes-purge-*'
            })
            $residual.Count -eq 0
        } 'Successful purge left exact selected staging originals on disk'
        Confirm-Condition { $null -ne (Find-AccessibleControl $work '☐ Keep trash' $true) -and
            $null -eq (Find-AccessibleControl $work '☐ Purge A' $true) } 'Visible trash did not reflect durable exact selected removal'
        $restoreStamp=(Get-Item -LiteralPath $index).LastWriteTimeUtc
        Click-AccessibleControl $id $work '恢复便签'
        Confirm-Condition {
            if((Get-Item -LiteralPath $index).LastWriteTimeUtc -eq $restoreStamp){return $false}
            $saved=[PaColdPointer]::ReadNotesFixture($index)|ConvertFrom-Json -AsHashtable
            $saved.notes[$keep].trashed -eq $false
        } 'Unselected remaining trash could not restore'
        $app.Kill();$null=$app.WaitForExit(3000);$app.Dispose()
        $app=[Diagnostics.Process]::Start($psi);$id=[uint32]$app.Id
        $work=Wait-Owned $app 'PA Work Tools' $false $true
        $null=Wait-Owned $app 'RolanTrayWindow' $true $false
        Notes-Hotkey
        $null=Wait-Owned $app 'PA Work Tools · 便签工具栏' $false $true
        $null=Wait-Owned $app 'PA Work Tools · 独立便签' $false $true
        Activate-NotesWorkbench $id $work
        Click-AccessibleControl $id $work '便签'
        Click-AccessibleControl $id $work '分组和回收区'
        Click-AccessibleControl $id $work '回收区'
        Confirm-Condition {
            $saved=[PaColdPointer]::ReadNotesFixture($index)|ConvertFrom-Json -AsHashtable
            !$saved.notes.ContainsKey($a) -and !$saved.notes.ContainsKey($b) -and
                $saved.notes.ContainsKey($keep) -and $saved.notes[$keep].trashed -eq $false -and
                !(Test-Path (Join-Path $drafts "$a.md")) -and !(Test-Path (Join-Path $drafts "$b.md")) -and
                $null -eq (Find-AccessibleControl $work '☐ Purge A' $true) -and
                $null -eq (Find-AccessibleControl $work '☐ Purge B' $true)
        } 'Restart brought back deleted note IDs or lost the unselected restored note'
        Note 'NOTES PURGE PASS: actual multi-select two UUIDs, explicit confirmation/cancel, exact selected-only permanent removal incl. application recovery, shared asset and another workspace same UUID preserved, remaining trash restore and normal process restart.'
        return $true
    }finally{
        if([PaColdPointer]::Held()){[PaColdPointer]::Button($false)}
        foreach($key in @(0xa0,0xa2,0x0d,0x1b)){if([PaColdPointer]::KeyHeld($key)){[PaColdPointer]::Key($key,$false)}}
        [PaColdPointer]::Move($cursor)
        if(!$app.HasExited){$app.Kill();$null=$app.WaitForExit(3000)}
        $app.Dispose()
    }
}

function Invoke-Case([string]$Exe,[string]$Variant,[string]$Area,[bool]$Background=$false) {
    $custom = $Variant -eq 'candidate'
    $case = "$Variant-$Area" + $(if ($Background) {'-inactive'})
    $peer = $null
    $scratch = New-Fixture $case ($Area -eq 'hotkey')
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $scratch.folder
    $psi.Environment['LOCALAPPDATA'] = $scratch.local
    $psi.Environment['APPDATA'] = $scratch.roam
    $psi.Environment['PA_CI_STARTUP_TRACE'] = '1'
    [void]$psi.Environment.Remove('PA_POINTER_ACTIONS_TOKEN')
    $child = [Diagnostics.Process]::Start($psi)  # no --check-package or alternate entry point
    $first = $false
    $again = $false
    $finished = $false
    try {
        if ($child.SessionId -eq 0 -or $child.SessionId -ne [Diagnostics.Process]::GetCurrentProcess().SessionId) {
            throw 'Child did not start on the verified input session.'
        }
        $id = [uint32]$child.Id
        $hwnd = Wait-Owned $child 'PA Work Tools' $false $true
        if ($Area -eq 'hotkey') {
            $launcher = Wait-Owned $child 'Rolan · 快速启动台' $false $false
            $peer = [PaColdPointer+Peer]::new([PaColdPointer]::Frame($hwnd))
            Test-LauncherHotkey $id $hwnd $launcher $peer.Hwnd
            return $true
        }
        if ($Area -eq 'controls') {
            # Controls have their own cold process. Two preceding real drags
            # can take the right window edge outside a 1024px hosted desktop.
            $tray = Wait-Owned $child 'RolanTrayWindow' $true $false
            try {
                Test-CaptionControls $id $hwnd $tray
            } finally {
                $null = Export-CandidateTrace $id $hwnd $scratch.profile 'candidate-control-sequence' $false 0
            }
            $trace=Get-Content -LiteralPath (Join-Path $repo 'workbench-input-candidate-control-sequence.txt') -Raw
            $lastRestore=$trace.LastIndexOf('stage=workbench-show-returned')
            if ($lastRestore -lt 0) { throw 'Missing real Workbench restore in control trace' }
            $closeTrace=$trace.Substring($lastRestore)
            $down=[regex]::Match($closeTrace,'event=client-left-down hit=1 (?:origin=Injected mouse=true|origin=Unavailable mouse=(?:true|false)) left_down=true[^\r\n]*client_point=Some\(\((?<x>\d+), (?<y>\d+)\)\)[^\r\n]*client=\((?<width>\d+), \d+\)@(?<dpi>\d+)')
            if (!$down.Success) { throw 'Same Workbench did not receive the real close-button left down after restoring' }
            $dpi=[int]$down.Groups['dpi'].Value
            $expectedX=[int]$down.Groups['width'].Value-[Math]::Floor(21*$dpi/96)
            if ([Math]::Abs([int]$down.Groups['x'].Value-$expectedX) -gt 3 -or
                [Math]::Abs([int]$down.Groups['y'].Value-[Math]::Floor(24*$dpi/96)) -gt 3) {
                throw 'Real post-restore click did not reach the expected client point of the same close button'
            }
            $tail=$closeTrace.Substring($down.Index+$down.Length)
            $up=$tail.IndexOf('event=client-left-up')
            $hide=$tail.IndexOf('stage=hide-to-tray')
            if ($up -lt 0 -or $hide -le $up) { throw 'Missing real close up followed by hide-to-tray on the same Workbench' }
            Note 'CUSTOM CHROME: archived trace links the genuine post-restore close-button down/up to hide-to-tray'
            return $true
        }
        # No interaction with the tested Workbench until the first gesture.
        # The inactive arm intentionally gives input to a separate, non-overlaying
        # fixture *after* the initial reveal, without calling a focus API on PA.
        if ($Background) { $peer = [PaColdPointer+Peer]::new([PaColdPointer]::Frame($hwnd)) }
        $peerWindow = if ($peer) {$peer.Hwnd} else {[IntPtr]::Zero}
        try {
            $first = Invoke-Gesture $id $hwnd $Area $custom "$case-cold" $peerWindow
        } catch {
            Note "$case-cold FAIL: $($_.Exception.Message)"
        } finally {
            if ($custom -or $Variant -eq 'site35') {
                if ($Area -ne 'body') {
                    $tracePassed = Export-CandidateTrace $id $hwnd $scratch.profile "$case-cold" $first 1
                } else {
                    $null = Export-CandidateTrace $id $hwnd $scratch.profile "$case-cold" $false 0
                    $text = Get-Content -LiteralPath (Join-Path $repo "workbench-input-$case-cold.txt") -Raw
                    $tracePassed = $text.Contains('event=client-left-down hit=1') -and !$text.Contains('event=enter-size-move')
                }
                if ($custom) { $first = $first -and $tracePassed }
                Note "$case-cold trace-confirmed=$tracePassed"
            }
            if ($peer) { $peer.Dispose(); $peer=$null }
        }
        if ($Background) { return $first }

        $tray = Wait-Owned $child 'RolanTrayWindow' $true $false
        [PaColdPointer]::Post($id,$hwnd,0x0010) # normal Workbench WM_CLOSE / hide to tray
        $wait = [Diagnostics.Stopwatch]::StartNew()
        while ([PaColdPointer]::IsWindowVisible($hwnd) -and $wait.ElapsedMilliseconds -lt 1600) {
            Start-Sleep -Milliseconds 15
        }
        if ([PaColdPointer]::IsWindowVisible($hwnd) -or [PaColdPointer]::IsIconic($hwnd)) {
            throw 'Normal close did not park the same Workbench in the tray.'
        }
        # If the cold drag failed at the original point, the next press at
        # that same point must not become a synthetic double-click/maximize.
        $doubleClick = [PaColdPointer]::GetDoubleClickTime()
        if ($doubleClick -gt 5000) { throw 'Unexpected Win32 double-click interval.' }
        Start-Sleep -Milliseconds ([int]$doubleClick + 25)
        $wake = [PaColdPointer]::RegisterWindowMessage('PaWorkTools.Gpui.Wake')
        if (!$wake) { throw 'Could not register the normal single-instance wake message.' }
        [PaColdPointer]::Post($id,$tray,$wake) # real tray dispatch, never broadcast to other windows
        if ((Wait-Owned $child 'PA Work Tools' $false $true) -ne $hwnd) { throw 'Tray wake did not reveal the same HWND.' }
        try {
            $again = Invoke-Gesture $id $hwnd $Area $custom "$case-reopen" ([IntPtr]::Zero)
        } catch {
            Note "$case-reopen FAIL: $($_.Exception.Message)"
        } finally {
            if ($Variant -eq 'candidate') {
                $tracePassed = Export-CandidateTrace $id $hwnd $scratch.profile "$case-reopen" $again 2
                $again = $again -and $tracePassed
                Note "$case-reopen trace-confirmed=$tracePassed"
            }
        }
        $finished = $true
    } catch {
        Note "$case FAIL: $($_.Exception.Message)"
    } finally {
        try {
            if ($peer) { $peer.Dispose() }
            if (!$child.HasExited) {
                $child.Kill()
                if (!$child.WaitForExit(3000)) { throw 'Known test child did not exit' }
            }
        } finally { $child.Dispose() }
    }
    Note "$case cold=$first reopened=$again"
    return ($finished -and $first -and $again)
}

$dpi = [PaColdPointer]::SetThreadDpiAwarenessContext([IntPtr](-4)) # PMv2; restore below
try {
    $candidate = Read-PackageExe (Join-Path $repo 'dist')
    Note "Pointer lane revision=$env:GITHUB_SHA; Windows=$([Environment]::OSVersion.Version) x64; ordinary release process, synthetic working profile."
    try {
        if ($dpi -eq [IntPtr]::Zero) { throw 'Can not enter DPI-aware probe context.' }
        [PaColdPointer]::ProveInput()
        Note 'ENVIRONMENT VERIFIED: owned scratch window received real SendInput movement, left down and up.'
    } catch {
        Note "NOT-TESTED: no verified interactive pointer pathway on this disposable runner ($($_.Exception.Message))."
        return
    }
    $baseline = Read-Baseline $baseSha $baseZipSha $baseExpires $baseArtifact
    if ($baseline) {
        Note "BASELINE #33: verified archive and exe; revision=$baseSha"
        $null = Invoke-Case $baseline 'baseline' 'top-caption'
        $null = Invoke-Case $baseline 'baseline' 'page-header'
    }
    $site = Read-Baseline $siteSha $siteZip $siteExpires $siteArtifact
    if ($site) {
        Note "SITE BASELINE #35: verified archive and exe; revision=$siteSha"
        foreach ($area in @('top-caption','page-header','body')) {
            $null = Invoke-Case $site 'site35' $area $true
        }
    }
    $system = Invoke-Case $candidate 'candidate' 'top-caption'
    $page = Invoke-Case $candidate 'candidate' 'page-header'
    $controls = Invoke-Case $candidate 'candidate' 'controls'
    $keyboard = Invoke-Case $candidate 'candidate' 'hotkey'
    $rolanPassed = $false
    try { $rolanPassed = Test-RolanGesture $candidate } catch { Note "ROLAN GESTURE FAIL: $($_.Exception.Message)" }
    $pumpPassed = $false
    try { $pumpPassed = Test-DesktopWakeReentrant $candidate } catch { Note "ROLAN PUMP FAIL: $($_.Exception.Message)" }
    $notesPassed = $false
    try { $notesPassed = Test-Notes $candidate } catch { Note "NOTES FAIL: $($_.Exception.Message)" }
    $capturePassed = $false
    try { $capturePassed = Test-NotesCapture $candidate } catch { Note "SCREEN CAPTURE FAIL: $($_.Exception.Message)" }
    $editingBarPassed = $false
    try { $editingBarPassed = Test-NotesEditingAndBar $candidate } catch { Note "NOTES KEYS/BAR FAIL: $($_.Exception.Message)" }
    $taskActionsPassed=$false
    try { $taskActionsPassed=Test-NotesTaskActions $candidate } catch { Note "NOTES TASKS FAIL: $($_.Exception.Message)" }
    $indentPurgePassed=$false
    try { $indentPurgePassed=Test-NotesIndentAndPurge $candidate } catch { Note "NOTES INDENT/PURGE FAIL: $($_.Exception.Message)" }
    $inactive = $true
    foreach ($area in @('top-caption','page-header','body')) {
        $passed = Invoke-Case $candidate 'candidate' $area $true
        if (!$passed) { $inactive = $false }
    }
    if (!$system -or !$page -or !$controls -or !$inactive -or !$keyboard -or !$notesPassed -or !$rolanPassed -or !$pumpPassed -or !$capturePassed -or !$editingBarPassed -or !$taskActionsPassed -or !$indentPurgePassed) {
        throw 'Real-input Workbench/launcher qualification failed on verified interactive desktop; inspect workbench-input-* evidence.'
    }
    Note 'PASS: custom frame moved on both mouse routes and after tray reopen; tested initial inactive drag and inactive client activation separately.'
} finally {
    if ($dpi -ne [IntPtr]::Zero) { [void][PaColdPointer]::SetThreadDpiAwarenessContext($dpi) }
    $lines | Set-Content -LiteralPath $summary -Encoding utf8NoBOM
}
