// A disposable loopback server and directed input for Verify-Language.ps1.
// Never set the cursor, simulate a global hotkey or interact with another window.
using System;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public sealed class LanguageProbe : IDisposable {
    readonly TcpListener listener = new TcpListener(IPAddress.Loopback, 0);
    TcpClient client;
    public string Origin { get; private set; }
    public LanguageProbe() {
        listener.Start(4);
        Origin = "http://127.0.0.1:" + ((IPEndPoint)listener.LocalEndpoint).Port;
    }
    public void Idle() {
        if (listener.Pending()) throw new Exception("Unexpected or premature request");
    }

    // Parse just a bounded, length-delimited POST from WinHTTP. No request logging.
    public string Request(string path) {
        if (client != null) throw new Exception("Pending response");
        var timer = Stopwatch.StartNew();
        while (!listener.Pending()) {
            if (timer.ElapsedMilliseconds > 6000) throw new Exception("No loopback request for " + path);
            Thread.Sleep(20);
        }
        client = listener.AcceptTcpClient();
        client.ReceiveTimeout = client.SendTimeout = 2500;
        var stream = client.GetStream();
        int n = 0, length = -1;
        var line = new StringBuilder();
        bool start = true;
        while (true) {
            int b = stream.ReadByte();
            if (b < 0 || ++n > 16384 || timer.ElapsedMilliseconds > 10000)
                throw new Exception("Truncated or oversized header");
            if (b == '\r') continue;
            if (b != '\n') { line.Append((char)b); continue; }
            string value = line.ToString();
            line.Clear();
            if (start) {
                if (value != "POST " + path + " HTTP/1.1") throw new Exception("Unexpected path or verb");
                start = false;
            } else if (value.Length == 0) break;
            else if (value.StartsWith("Content-Length:", StringComparison.OrdinalIgnoreCase))
                length = int.Parse(value.Substring(15).Trim());
            else if (value.StartsWith("Authorization:", StringComparison.OrdinalIgnoreCase)
                || value.StartsWith("Cookie:", StringComparison.OrdinalIgnoreCase))
                throw new Exception("Credentials must never accompany the test request");
        }
        if (length < 1 || length > 65536) throw new Exception("Invalid test request size");
        var data = new byte[length];
        for (int offset=0; offset < length;) {
            int read = stream.Read(data, offset, length-offset);
            if (read <= 0 || timer.ElapsedMilliseconds > 10000) throw new Exception("Invalid request body");
            offset += read;
        }
        return new UTF8Encoding(false, true).GetString(data);
    }
    public void Reply(string data, bool stream) {
        var payload = Encoding.UTF8.GetBytes(data);
        string type = stream ? "text/event-stream" : "application/json";
        var headers = Encoding.ASCII.GetBytes("HTTP/1.1 200 OK\r\nContent-Type: " + type +
            "; charset=utf-8\r\nConnection: close\r\nContent-Length: " + payload.Length + "\r\n\r\n");
        var socket = client.GetStream();
        socket.Write(headers,0,headers.Length);
        socket.Write(payload,0,payload.Length);
        client.Dispose();
        client = null;
    }
    public void StreamPart(string data, bool first) {
        var socket = client.GetStream();
        if (first) {
            var headers = Encoding.ASCII.GetBytes("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n");
            socket.Write(headers,0,headers.Length);
        }
        var payload = Encoding.UTF8.GetBytes("data: " + data + "\n\n");
        socket.Write(payload,0,payload.Length);
    }
    public void ExpectCancelled() {
        // The fixture deliberately sends no final frame. A timeout means the
        // application kept the old request alive, not a successful stop.
        try {
            if (client.GetStream().ReadByte() >= 0) throw new Exception("Unexpected request after cancellation");
        } catch (IOException ex) when (ex.InnerException is SocketException socket &&
            (socket.SocketErrorCode == SocketError.ConnectionReset || socket.SocketErrorCode == SocketError.ConnectionAborted)) {
            // WinHTTP can cancel by resetting the pending connection.
        } finally {
            client.Dispose();
            client = null;
        }
        Idle();
    }
    public void Dispose() {
        if (client != null) client.Dispose();
        listener.Stop();
    }

    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w,int msg,IntPtr wp,IntPtr lp);
    [DllImport("user32")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32")] static extern int MapVirtualKeyW(int key,int mode);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr w);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr w,IntPtr dc);
    [DllImport("gdi32")] static extern int GetPixel(IntPtr dc,int x,int y);
    [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    static void Check(Process p, IntPtr w) {
        if (p.HasExited || w == IntPtr.Zero || !IsWindowVisible(w) ||
            GetWindowThreadProcessId(w,out uint owner)==0 || owner != p.Id)
            throw new Exception("Lost the owned test panel");
        foreach (int modifier in new[]{16,17,18,91,92})
            if (GetAsyncKeyState(modifier) < 0) throw new Exception("Release keyboard modifiers");
    }
    static void Post(Process p,IntPtr w,int msg,int wp,int lp) {
        Check(p,w);
        if (!PostMessageW(w,msg,(IntPtr)wp,(IntPtr)lp)) throw new Exception("Directed message failed");
    }
    static int Pixel(Process p,IntPtr w,int dpi,int x,int y) {
        Check(p,w);
        var old = SetThreadDpiAwarenessContext((IntPtr)(-4));
        var dc = GetDC(w);
        try {
            return dc == IntPtr.Zero ? -1 : GetPixel(dc,(x*dpi+48)/96,(y*dpi+48)/96);
        } finally {
            if (dc != IntPtr.Zero) ReleaseDC(w,dc);
            if (old != IntPtr.Zero) SetThreadDpiAwarenessContext(old);
        }
    }
    public static bool Match(Process p,IntPtr w,int dpi,string stage) {
        bool Light(int x,int y) => Pixel(p,w,dpi,x,y)==0xfff5e7;
        bool Underline(int x) => Pixel(p,w,dpi,x,90)==0xc46b08;
        bool Hover(int x,int y) => Pixel(p,w,dpi,x,y)==0xf2ede8;
        // Chat's model label and selected mode. An enter is allowed only if
        // that form also has the enabled blue send button in the header.
        bool chat = Hover(94,70) && Pixel(p,w,dpi,538,73)==0xffffff
            && Hover(565,73);
        switch(stage) {
            case "settings": return Light(109,121) && Pixel(p,w,dpi,131,121)==0xffffff;
            // Files are disabled in the fixture. Chat is closed by default.
            case "apps": return Pixel(p,w,dpi,511,73)==0xffffff && Hover(538,73) && Hover(565,73);
            case "note": return Hover(511,73) && Hover(538,73) && Pixel(p,w,dpi,565,73)==0xffffff;
            case "apps-chat": return Pixel(p,w,dpi,484,73)==0xffffff
                && Hover(511,73) && Hover(538,73) && Hover(565,73);
            case "note-chat": return Hover(484,73) && Hover(538,73) && Pixel(p,w,dpi,565,73)==0xffffff;
            case "local-empty":
            case "local": return Underline(30);
            case "missing": return Underline(30) && Light(421,116) && Light(497,116);
            case "cloud": return Underline(74);
            case "detail": return Underline(118);
            case "run": return (Underline(74) || Underline(118)) && Light(518,116) && Light(596,116);
            case "send": return chat && Pixel(p,w,dpi,574,21)==0xe48221;
            case "chat": return chat && Hover(574,21);
            default: throw new ArgumentException("Unknown stage");
        }
    }
    public static void Enter(Process p,IntPtr w,int dpi) {
        if (!Match(p,w,dpi,"send")) throw new Exception("Chat send not verified");
        KeyPair(p,w,13);
    }
    public static void Key(Process p,IntPtr w,int key) {
        if (key != 9 && key != 0x28 && key != 0x56) throw new ArgumentException("Only Tab, Down and V");
        KeyPair(p,w,key);
    }
    static void KeyPair(Process p, IntPtr w, int key) {
        int code = (MapVirtualKeyW(key,0) << 16) | 1;
        if (key == 0x28) code |= 1 << 24;
        Post(p,w,0x100,key,code);
        Post(p,w,0x101,key,code | unchecked((int)0xc0000000));
    }
    public static void RunTranslation(Process p,IntPtr w,int dpi) {
        if (!Match(p,w,dpi,"run")) throw new Exception("Generation button not verified");
        // Left of the narrower copy control, even if a result replaced the button.
        Click(p,w,dpi,521,124);
    }
    public static void SwitchToCloud(Process p,IntPtr w,int dpi) {
        if (!Match(p,w,dpi,"missing")) throw new Exception("Missing dictionary switch not verified");
        Click(p,w,dpi,449,124);
    }
    public static void ReadEarlierReplies(Process p,IntPtr w,int dpi) {
        if (!Match(p,w,dpi,"send")) throw new Exception("Expected an active chat");
        // Click the very top of the scroll track, outside all message actions.
        Click(p,w,dpi,634,100);
    }
    public static void Retry(Process p, IntPtr w, int dpi, int height, bool empty) {
        if (!Match(p,w,dpi,"send")) throw new Exception("Missing next draft");
        // A partial response has copy then retry. A pre-token failure
        // should expose just retry in the first slot. Never click copy.
        for (int y = height*96/dpi-32; y>=126; y--) {
            if (Pixel(p,w,dpi,21,y) != 0xe48221 || Pixel(p,w,dpi,21,y-15) != 0xe48221) continue;
            int actionY = y+17;
            bool Label(int start, int end) {
                for (int x=start; x<=end; x+=2) {
                    int color = Pixel(p,w,dpi,x,actionY);
                    if (color >= 0 && color != 0xffffff && color != 0xf5f3f1) return true;
                }
                return false;
            }
            if (!Label(84,106) || Label(152,193) == empty || (empty && !Label(115,130)))
                throw new Exception("Unexpected copy/retry actions");
            Click(p,w,dpi,empty ? 124 : 167,actionY);
            return;
        }
        throw new Exception("Missing last reply in test panel");
    }
    static void Click(Process p, IntPtr w, int dpi, int x, int y) {
        int point = (x*dpi+48)/96 | (((y*dpi+48)/96) << 16);
        Post(p,w,0x200,0,point);
        Post(p,w,0x201,1,point);
        Post(p,w,0x202,0,point);
    }
}
