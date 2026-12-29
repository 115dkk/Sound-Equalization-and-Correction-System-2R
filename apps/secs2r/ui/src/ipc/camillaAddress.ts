/**
 * Why a typed CamillaDSP address cannot be stored, checked on the trimmed
 * text like the service's `validate_address` (crates/secs-service/src/apply.rs):
 * `host:port`, or `[host]:port` for IPv6, with a host and a port 1–65535.
 */
export type AddressProblem = "format" | "port" | "remote";

/** Rust's `u16::from_str`: ASCII digits after an optional `+`. */
const PORT = /^\+?\d+$/;

/** Live hint only. The service's validate_address decides; its refusal is shown in the row after submission. */
export function addressProblem(text: string): AddressProblem | null {
  const value = text.trim();
  let host: string;
  let port: string;
  if (value.startsWith("[")) {
    const end = value.indexOf("]:");
    if (end < 0) return "format";
    host = value.slice(1, end);
    port = value.slice(end + 2);
  } else {
    const colon = value.lastIndexOf(":");
    if (colon < 0) return "format";
    host = value.slice(0, colon);
    port = value.slice(colon + 1);
    if (host.includes(":") || /\s/.test(host)) return "format";
  }
  if (host === "") return "format";
  if (!PORT.test(port)) return port === "" ? "format" : "port";
  const number = Number(port);
  return number >= 1 && number <= 65535 ? null : "port";
}

// The managed host binds exactly this IPv4 address, including on dual-stack systems.
export function isManagedCamillaAddress(address: string): boolean {
  return address.startsWith("127.0.0.1:") && addressProblem(address) === null;
}

/** Locality for ordinary Apply is broader than the managed listener. */
export function isLoopback(address: string): boolean {
  if (addressProblem(address)) return false;
  const value = address.trim();
  const host = value.slice(0, value.lastIndexOf(":"));
  if (host.toLowerCase() === "localhost") return true;
  if (host.startsWith("[")) {
    // URL normalizes valid IPv6 literals without doing any network I/O.
    if (!/^\[[0-9a-f:.]+\]$/i.test(host)) return false;
    try { return new URL(`http://${host}/`).hostname === "[::1]"; }
    catch { return false; }
  }
  const octets = host.split(".");
  return octets.length === 4 && octets[0] === "127" &&
    octets.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255);
}
