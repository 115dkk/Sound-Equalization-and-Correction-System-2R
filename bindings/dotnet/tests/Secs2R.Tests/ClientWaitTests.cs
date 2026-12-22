using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using Secs2R;
using Xunit;

namespace Secs2R.Tests;

public sealed class ClientWaitTests
{
    [Theory]
    [InlineData("finished")]
    [InlineData("retained")]
    [InlineData("timeout")]
    [InlineData("unknown")]
    public async Task WaitJobUsesTheNativeClientAndPreservesItsResult(string outcome)
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int port = ((IPEndPoint)listener.LocalEndpoint).Port;
        Task server = Serve(listener, outcome);
        try
        {
            using var client = new Client(port, token: "test");
            if (outcome is "finished" or "retained")
            {
                JsonElement result = client.WaitJob(7, TimeSpan.FromSeconds(2));
                Assert.Equal("finished", result.GetProperty("event").GetString());
                Assert.Equal(7UL, result.GetProperty("job").GetUInt64());
                Assert.Equal("succeeded", result.GetProperty("status").GetString());
                Assert.Equal(JsonValueKind.Null, result.GetProperty("result").ValueKind);
                Assert.Equal(JsonValueKind.Null, result.GetProperty("error").ValueKind);
            }
            else
            {
                string code = outcome == "timeout" ? "timeout" : "job_not_found";
                SecsException error = Assert.Throws<SecsException>(() =>
                    client.WaitJob(7, TimeSpan.FromMilliseconds(20)));
                Assert.Equal(code, error.Code);
                Assert.Equal($"{code}: job 7", error.Message);
                Assert.Equal("job 7", error.Detail);
                Assert.Empty(error.Params);
                Assert.False(error.Retryable);
                Assert.Null(error.Raw);
            }
            await server.WaitAsync(TimeSpan.FromSeconds(5));
        }
        finally
        {
            listener.Stop();
        }
    }

    [Fact]
    public void WaitJobRejectsNegativeTimeoutsAndDisposedClients()
    {
        var client = new Client(0, token: "test");
        Assert.Throws<ArgumentOutOfRangeException>(() => client.WaitJob(7, TimeSpan.FromSeconds(-1)));
        client.Dispose();
        Assert.Throws<ObjectDisposedException>(() => client.WaitJob(7, TimeSpan.Zero));
    }

    private static async Task Serve(TcpListener listener, string outcome)
    {
        using TcpClient events = await listener.AcceptTcpClientAsync();
        using NetworkStream stream = events.GetStream();
        string headers = await ReadHeaders(stream);
        Assert.StartsWith("GET /v1/events ", headers);
        string key = headers.Split(new[] { "\r\n" }, StringSplitOptions.None)
            .Single(line => line.StartsWith("Sec-WebSocket-Key:", StringComparison.OrdinalIgnoreCase))
            .Split(':', 2)[1].Trim();
        string accept = Convert.ToBase64String(SHA1.HashData(Encoding.ASCII.GetBytes(
            key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
        await stream.WriteAsync(Encoding.ASCII.GetBytes(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
            "Connection: Upgrade\r\nSec-WebSocket-Accept: " + accept + "\r\n\r\n"));
        using (TcpClient status = await listener.AcceptTcpClientAsync())
        {
            using NetworkStream response = status.GetStream();
            Assert.StartsWith("GET /v1/status ", await ReadHeaders(response));
            string jobs = outcome == "unknown" ? "[]" : JsonSerializer.Serialize(new[] {
                new { job = 7, kind = "export", status = outcome == "retained" ? "succeeded" : "running", cancellable = true }
            });
            byte[] body = Encoding.UTF8.GetBytes(
                "{\"api\":1,\"app_name\":\"test\",\"app_version\":\"test\",\"library_version\":\"test\",\"jobs\":" + jobs + "}");
            await response.WriteAsync(Encoding.ASCII.GetBytes(
                $"HTTP/1.1 200 OK\r\nContent-Length: {body.Length}\r\nConnection: close\r\n\r\n"));
            await response.WriteAsync(body);
        }
        if (outcome == "finished")
        {
            byte[] payload = Encoding.UTF8.GetBytes(
                "{\"kind\":\"job\",\"event\":{\"event\":\"finished\",\"job\":7,\"status\":\"succeeded\",\"result\":null,\"error\":null}}");
            Assert.True(payload.Length < 126);
            await stream.WriteAsync(new byte[] { 0x81, checked((byte)payload.Length) });
            await stream.WriteAsync(payload);
        }
        var buffer = new byte[4096];
        try
        {
            while (await stream.ReadAsync(buffer).AsTask().WaitAsync(TimeSpan.FromSeconds(5)) != 0) { }
        }
        catch (IOException) { }
    }

    private static async Task<string> ReadHeaders(NetworkStream stream)
    {
        var bytes = new List<byte>();
        var buffer = new byte[4096];
        while (!Encoding.ASCII.GetString(bytes.ToArray()).Contains("\r\n\r\n", StringComparison.Ordinal))
        {
            int read = await stream.ReadAsync(buffer).AsTask().WaitAsync(TimeSpan.FromSeconds(5));
            if (read == 0) throw new IOException("Connection ended before the request headers.");
            bytes.AddRange(buffer.Take(read));
        }
        return Encoding.ASCII.GetString(bytes.ToArray());
    }
}
