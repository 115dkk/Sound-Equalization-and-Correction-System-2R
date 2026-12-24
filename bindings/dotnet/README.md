Programs that use this package must be distributed under terms compatible with the GNU AGPL-3.0.

# Secs2R for .NET

`Secs2R` exposes the SECS 2R room-correction engine and its authenticated local API client to .NET. It accepts and returns the same JSON values as the desktop application.

## Install

```console
dotnet add package Secs2R
```

The package targets .NET Standard 2.1 and .NET 8. Native libraries are included for Windows x64, Linux x64, macOS x64, and macOS arm64.

## Embedded engine

```csharp
using Secs2R;
using System.Text.Json;

using var engine = new Engine("settings.json");
using var request = JsonDocument.Parse("{\"method\":\"bootstrap\"}");
JsonElement info = engine.Call(request.RootElement);
Console.WriteLine(info.GetProperty("data").GetProperty("version"));
```

A request is `{"method": ..., "params": {...}}`. The [list of methods](https://docs.rs/sound-equalization-and-correction-system-rust-api/latest/sound_equalization_and_correction_system_rust_api/enum.Request.html) is in the documentation of the Rust crate that this package is built on: a method is the variant's name in snake_case, and `params` holds the fields of its parameter type. The entries for projects, measuring, calculation, and export also say what the request needs, which job it starts, and which error codes to expect.

Long-running requests return a job identifier. Call `WaitJob` for the terminal event, or open `Events` to receive every later job event. `Events` subscribes when it is called, so open it before starting the job it should watch.

```csharp
await using EventStream events = engine.Events(cancellationToken);
JsonElement started = engine.Call(calibrateRequest);
await foreach (JsonElement publicEvent in events)
{
    Console.WriteLine(publicEvent.GetRawText());
}
```

Every event has a `kind` and an `event`:

```json
{"kind": "job", "event": {"event": "finished", "job": 7, "status": "succeeded", "result": null, "error": null}}
{"kind": "changed", "event": {"method": "project_open"}}
{"kind": "lagged", "event": {"missed": 12}}
{"kind": "closed", "event": {"reason": "subscription closed"}}
```

`changed` and `lagged` come only from `Client`: a request through the local API changed the application's state, or events were lost on the way. `closed` is the last event.

An `EventStream` can be enumerated once; open another one for a second reader. Each stream has a queue with capacity 1024. A full queue drops new non-terminal events. Terminal job events, `lagged`, and `closed` evict the oldest non-terminal event instead, and `EventStream.DroppedEvents` counts both kinds of loss. Only a queue containing nothing but terminal events can exceed 1024. Producers never wait for a reader to make room. When the dropped count grows, ask for the job's state with `WaitJob`. The local API server has a separate 256-event queue. Falling behind that queue produces a `lagged` event with the missed count, followed by a WebSocket close with code 1013.

## Typed calculation notes

`results.data.calibration.notes` and `results.data.mimo.notes` contain typed JSON records. The `code` property selects the shape; collection values are JSON arrays rather than encoded strings. Notices made by the service itself remain in the adjacent `notices` array.

```csharp
JsonElement results = engine.Call(resultsRequest).GetProperty("data");
foreach (JsonElement note in results.GetProperty("calibration").GetProperty("notes").EnumerateArray())
{
    if (note.GetProperty("code").GetString() == "dip_limit")
    {
        Console.WriteLine(note.GetProperty("dips")[0].GetProperty("hz").GetDouble());
    }
}
```

## Running application

Enable the local API in the SECS 2R application, then create a client. With no token arguments, `Client` reads the application's default token file.

```csharp
using var client = new Client();
JsonElement status = client.Status();
Console.WriteLine(status.GetProperty("app_name"));
```

Pass `token` directly or use `tokenPath` for another token file. Like `Engine`, `Client` provides `WaitJob(ulong jobId, TimeSpan timeout)`. It returns the terminal job event or throws `SecsException` with code `timeout` or `job_not_found`; a timeout does not cancel the job. The application keeps no results of finished jobs. When a job ended before `Client.WaitJob` was called, `result` is null in the returned event, and a short export or crossover recommendation can end that soon. For the result, open `Events` before sending the request and read until the job's `finished` event. `Engine.WaitJob` returns the result either way. `Client.Events` connects to the running application's event socket on the calling thread; `Client.EventsAsync` connects on the thread pool and can be cancelled, for a UI thread.

The application updates itself and this package does not, so the two are often of different versions. `Call`, `Status`, `WaitJob`, and `Events` return the application's JSON unchanged, including properties, codes, and event kinds that are newer than this package. Skip the ones your program does not know.

## Errors

Engine, client, transport, protocol, and binding errors throw `SecsException`. Its `Code` is stable for program logic, and `Params` names details such as the rejected `field`; `Message`, `Detail`, and `Retryable` carry the error text and retry guidance. `Raw` is the error object as the engine or the application sent it, including properties newer than this package; it is null when the error comes from the package itself, such as `timeout` or `transport_error`. `transport_error` means that the application is not running or did not answer. A request that the local API refuses before handling it has the code `invalid_request` and the HTTP status in `Params["http_status"]`; `"401"` is a wrong token, so read the token file again.

## What is not included

Native audio-device measurement, GPU acceleration, desktop screens, and dialogs are not included. Project files, imported and mock measurements, calibration, MIMO, results, and exports are available through the embedded engine.

## Licence

`Secs2R` and its native engine are licensed under AGPL-3.0-only. If you modify the software and offer it to users over a network, you must offer those users the corresponding source. The SECS 2R desktop application remains GPL-3.0-only. Repository: <https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R>.
