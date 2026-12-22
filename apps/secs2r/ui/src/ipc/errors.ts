import type { IpcError } from "./bindings/IpcError";

/** A failure with no typed cause from the service: a bridge fault or an exception on the screen side. */
export function internalError(detail: string, retryable = false): IpcError {
  return { code: "internal", params: {}, retryable, detail };
}
