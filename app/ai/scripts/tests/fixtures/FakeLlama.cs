// Stand-in for llama-server.exe and llama-bench.exe in Bench.Tests.ps1 (compiled there with Add-Type, offline).
// As llama-bench: writes its PID to $env:FAKE_LLAMA_BENCH_PIDFILE and a log line to stderr (as the real
//   one does), then prints "[]" and exits 0; with FAKE_LLAMA_BENCH_MODE=hang it never finishes.
// As llama-server: writes its PID to $env:FAKE_LLAMA_PIDFILE, then
//   FAKE_LLAMA_MODE=exit3 exits at once with code 3;
//   FAKE_LLAMA_MODE=hang  stays alive and never answers (a server that never gets healthy);
//   FAKE_LLAMA_MODE=http  answers every request on --port (required) with 200 {"prompt":"mangled"};
//   FAKE_LLAMA_MODE=echo  answers with 200 {"prompt":"<the request body>"}, so the chat template keeps
//                         the dictation, but /completion never streams a stop chunk.
// Every mode exits by itself after 120 s, so a dead test host cannot leave it running.
using System;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;

public static class FakeLlama
{
    public static int Main(string[] args)
    {
        Thread selfExit = new Thread(() => { Thread.Sleep(120000); Environment.Exit(0); });
        selfExit.IsBackground = true;
        selfExit.Start();
        string self = System.Diagnostics.Process.GetCurrentProcess().Id.ToString();
        if (AppDomain.CurrentDomain.FriendlyName.Contains("bench"))
        {
            string benchPid = Environment.GetEnvironmentVariable("FAKE_LLAMA_BENCH_PIDFILE");
            if (!string.IsNullOrEmpty(benchPid)) File.WriteAllText(benchPid, self);
            Console.Error.WriteLine("ggml_vulkan: Found 1 Vulkan devices (fake)");
            if (Environment.GetEnvironmentVariable("FAKE_LLAMA_BENCH_MODE") == "hang") Thread.Sleep(Timeout.Infinite);
            Console.WriteLine("[]");
            return 0;
        }
        string pidFile = Environment.GetEnvironmentVariable("FAKE_LLAMA_PIDFILE");
        if (!string.IsNullOrEmpty(pidFile)) File.WriteAllText(pidFile, self);
        string mode = Environment.GetEnvironmentVariable("FAKE_LLAMA_MODE");
        if (mode == "exit3") { Console.Error.WriteLine("fake llama-server: failing on purpose"); return 3; }
        if (mode != "http" && mode != "echo") { Thread.Sleep(Timeout.Infinite); return 0; }

        int port = -1;
        for (int i = 0; i < args.Length - 1; i++) if (args[i] == "--port") port = int.Parse(args[i + 1]);
        if (port < 0) { Console.Error.WriteLine("fake llama-server: --port is required"); return 2; }
        TcpListener listener = new TcpListener(IPAddress.Loopback, port);
        listener.Start();
        while (true)
        {
            using (TcpClient client = listener.AcceptTcpClient())
            {
                NetworkStream s = client.GetStream();
                string request = ReadRequest(s);
                string prompt = mode == "echo" ? request : "mangled";
                byte[] body = Encoding.UTF8.GetBytes("{\"prompt\":\"" + JsonEscape(prompt) + "\"}");
                byte[] head = Encoding.ASCII.GetBytes("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: " + body.Length + "\r\nConnection: close\r\n\r\n");
                s.Write(head, 0, head.Length);
                s.Write(body, 0, body.Length);
            }
        }
    }

    static string JsonEscape(string v)
    {
        StringBuilder b = new StringBuilder();
        foreach (char c in v)
        {
            if (c == '"' || c == '\\') b.Append('\\').Append(c);
            else if (c < 0x20) b.AppendFormat("\\u{0:x4}", (int)c);
            else b.Append(c);
        }
        return b.ToString();
    }

    // Reads the headers and Content-Length bytes (so closing the socket does not reset the reply); returns the body.
    static string ReadRequest(NetworkStream s)
    {
        MemoryStream seen = new MemoryStream();
        byte[] buf = new byte[8192];
        int headerEnd = -1;
        while (headerEnd < 0)
        {
            int n = s.Read(buf, 0, buf.Length);
            if (n <= 0) return "";
            seen.Write(buf, 0, n);
            headerEnd = Encoding.ASCII.GetString(seen.ToArray()).IndexOf("\r\n\r\n");
        }
        string text = Encoding.ASCII.GetString(seen.ToArray());
        int length = 0;
        foreach (string line in text.Substring(0, headerEnd).Split(new[] { "\r\n" }, StringSplitOptions.None))
            if (line.StartsWith("Content-Length:", StringComparison.OrdinalIgnoreCase)) length = int.Parse(line.Substring(15).Trim());
        while (seen.Length - (headerEnd + 4) < length)
        {
            int n = s.Read(buf, 0, buf.Length);
            if (n <= 0) break;
            seen.Write(buf, 0, n);
        }
        byte[] all = seen.ToArray();
        return Encoding.UTF8.GetString(all, headerEnd + 4, all.Length - (headerEnd + 4));
    }
}
