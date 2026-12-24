using System;
using System.Collections.Generic;
using System.Text.Json;

namespace Secs2R;

/// <summary>Describes a structured error returned by SECS 2R or its native binding.</summary>
public sealed class SecsException : Exception
{
    internal SecsException(string code, string message, string detail, bool retryable, IReadOnlyDictionary<string, string> parameters, JsonElement? raw)
        : base(message)
    {
        Code = code;
        Detail = detail;
        Retryable = retryable;
        Params = parameters;
        Raw = raw;
    }

    /// <summary>Gets the stable machine-readable error code.</summary>
    public string Code { get; }

    /// <summary>Gets the diagnostic detail supplied by the engine, client, or binding.</summary>
    public string Detail { get; }

    /// <summary>Gets the structured parameters supplied with the error. One that is not a string is its JSON text.</summary>
    public IReadOnlyDictionary<string, string> Params { get; }

    /// <summary>Gets whether retrying the same operation can succeed.</summary>
    public bool Retryable { get; }

    /// <summary>
    /// Gets the error object as the engine or the running application sent it, with any properties newer than this
    /// package, or null when the error comes from the package itself, such as a timeout.
    /// </summary>
    public JsonElement? Raw { get; }
}
