// What the SECS 2R Host service does (ADR 0018, 관리), as the export screen
// and the host shell both draw it: the service's own state, what it keeps
// running or repairs, CamillaDSP's supervision state, the times it reports
// and its log lines in words. Pure: no React, no IPC.
import type { Locale, MessageKey, MessageParams } from "../i18n";
import type { Translate } from "../i18n/react";
import type { HostLogLine } from "../ipc/bindings/HostLogLine";
import type { IpcError } from "../ipc/bindings/IpcError";
import type { HostStatus as HostState } from "../ipc/bindings/HostStatus";
import type { ServiceState } from "../ipc/bindings/ServiceState";
import type { HOST_LOG_EVENTS } from "../ipc/bindings/rules";

/** The generated service status, under the existing screen-facing name. */
export type { HostStatus as HostState } from "../ipc/bindings/HostStatus";

/**
 * The service as a screen names it: not read yet, or its state; a service
 * that runs but does not answer over its pipe reads as unreachable.
 */
export type ServiceView = "checking" | ServiceState;

export function serviceView(service: ServiceState | null, status: HostState | null): ServiceView {
  if (service === null) return "checking";
  return service === "running" && status === null ? "unreachable" : service;
}

export const SERVICE_TEXT: Record<ServiceView, MessageKey> = {
  checking: "host.service.checking",
  not_installed: "host.service.not_installed",
  stopped: "host.service.stopped",
  running: "host.service.running",
  unreachable: "host.service.unreachable",
};

/** What the service does with CamillaDSP: nothing, or the supervision state of the one it manages. */
type CamillaManaged =
  | { kind: "unmanaged" }
  | { kind: "running"; pid: number | null }
  | { kind: "restarting"; until: string; restarts: number }
  | { kind: "given_up"; reason: string }
  | { kind: "no_session" }
  | { kind: "other_user" }
  | { kind: "stopped" };

export function camillaManaged(host: HostState): CamillaManaged {
  if (!host.managed.camilla) return { kind: "unmanaged" };
  const state = host.camilla.state;
  switch (state.kind) {
    case "running":
      return { kind: "running", pid: host.camilla.pid };
    case "backing_off":
      return { kind: "restarting", until: state.until, restarts: host.camilla.restarts_in_window };
    case "given_up":
      return { kind: "given_up", reason: state.reason };
    case "no_session":
      return { kind: "no_session" };
    case "other_user":
      return { kind: "other_user" };
    case "stopped":
      return { kind: "stopped" };
  }
}

/** A state's glyph: a filled dot (on, dimmed off, danger), a spinner, or the warning sign. */
export type Glyph = "on" | "off" | "busy" | "warning" | "danger";

export const CAMILLA_TEXT: Record<CamillaManaged["kind"], { text: MessageKey; glyph: Glyph }> = {
  unmanaged: { text: "host.unmanaged", glyph: "off" },
  running: { text: "host.camilla.running", glyph: "on" },
  restarting: { text: "host.camilla.restarting", glyph: "busy" },
  given_up: { text: "host.camilla.given_up", glyph: "danger" },
  no_session: { text: "host.camilla.no_session", glyph: "off" },
  other_user: { text: "host.camilla.other_user", glyph: "off" },
  stopped: { text: "host.camilla.stopped", glyph: "off" },
};

/**
 * Why CamillaDSP is not running now, as a sentence, or null when there is
 * nothing to say. `givenUpNext` is the next step where the reader is: the
 * export row's 관리 시작, or SECS 2R from the shell.
 */
export function camillaDetail(t: Translate, managed: CamillaManaged, time: (iso: string) => string, givenUpNext: MessageKey): string | null {
  switch (managed.kind) {
    case "restarting":
      return t("host.camilla.restarting.detail", { time: time(managed.until), count: managed.restarts });
    case "given_up":
      return `${t("host.camilla.given_up.detail")} ${t(givenUpNext)}`;
    case "no_session":
      return t("host.camilla.no_session.detail");
    case "other_user":
      return t("host.camilla.other_user.detail");
    default:
      return null;
  }
}

/** Which targets the service manages now. */
export function managedTargets(host: HostState | null): { camilla: boolean; eqapo: boolean } {
  return { camilla: !!host?.managed.camilla, eqapo: !!host?.managed.eqapo };
}

/** 관리 끄기's one sentence: what stops, for what the service manages (both targets go at once), or for `only` one of them. */
export function stopBody(host: HostState | null, only?: "camilla" | "eqapo"): MessageKey {
  if (only) return `host.stop.body.${only}`;
  const managed = managedTargets(host);
  if (managed.camilla && managed.eqapo) return "host.stop.body.both";
  return managed.camilla ? "host.stop.body.camilla" : "host.stop.body.eqapo";
}

const SETUP_NEXT: Record<"install" | "uninstall", { approval: MessageKey; step: MessageKey }> = {
  install: { approval: "host.install.failed.next", step: "host.install.failed.step.next" },
  uninstall: { approval: "host.uninstall.failed.next", step: "host.uninstall.failed.step.next" },
};

/** What to do about a failed 서비스 설치 or 서비스 제거. `reason: failed`: Windows ran it and a step failed, so another approval is not the answer. */
export function setupFailedNext(action: "install" | "uninstall", error: IpcError): MessageKey {
  return error.params.reason === "failed" ? SETUP_NEXT[action].step : SETUP_NEXT[action].approval;
}

/** A design id as the screens show it: its first eight hex digits, like a short commit hash. */
export function shortId(id: string): string {
  return id.slice(0, 8);
}

const LOCALE_TAG: Record<Locale, string> = { ko: "ko-KR", en: "en-US", ru: "ru-RU" };

/**
 * A time the service reports (RFC 3339, UTC) in local time: the clock time
 * when it falls on `now`'s day, else the date and minute. Text that is not a
 * time is shown as it came.
 */
export function clockText(iso: string, now: number, locale: Locale): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return iso;
  const today = new Date(now);
  const sameDay = at.getFullYear() === today.getFullYear() && at.getMonth() === today.getMonth() && at.getDate() === today.getDate();
  const format = sameDay
    ? new Intl.DateTimeFormat(LOCALE_TAG[locale], { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" })
    : new Intl.DateTimeFormat(LOCALE_TAG[locale], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  return format.format(at);
}

type Sentence = { key: MessageKey; fields: readonly string[] };

/**
 * A sentence for every event the service and its shell write (`HostLogEvent`,
 * secs-types; the type check fails for one without), and the fields it needs.
 * An event not listed here (a newer service's), or a line missing a field (an
 * older one's), reads as an unknown entry; its raw line stays behind 자세히.
 */
const LOG_TEXT: Record<(typeof HOST_LOG_EVENTS)[number]["name"], Sentence> = {
  launch: { key: "host.log.launch", fields: ["pid"] },
  exit: { key: "host.log.exit", fields: ["code"] },
  restart: { key: "host.log.restart", fields: ["after_ms"] },
  given_up: { key: "host.log.given_up", fields: [] },
  launch_failed: { key: "host.log.launch_failed", fields: [] },
  port_busy: { key: "host.log.port_busy", fields: ["port"] },
  takeover: { key: "host.log.takeover", fields: ["port"] },
  takeover_terminated: { key: "host.log.takeover_terminated", fields: ["port"] },
  stop_failed: { key: "host.log.stop_failed", fields: [] },
  wait_failed: { key: "host.log.wait_failed", fields: [] },
  repair: { key: "host.log.repair", fields: [] },
  repair_failed: { key: "host.log.repair_failed", fields: ["attempt"] },
  watcher_failed: { key: "host.log.watcher_failed", fields: [] },
  session_logon: { key: "host.log.session_logon", fields: [] },
  session_logoff: { key: "host.log.session_logoff", fields: [] },
  console_connect: { key: "host.log.console_connect", fields: [] },
  console_disconnect: { key: "host.log.console_disconnect", fields: [] },
  other_user: { key: "host.log.other_user", fields: [] },
  session_lookup_failed: { key: "host.log.session_lookup_failed", fields: [] },
  state_corrupt: { key: "host.log.state_corrupt", fields: [] },
  state_save_failed: { key: "host.log.state_save_failed", fields: [] },
  pipe_create_failed: { key: "host.log.pipe_create_failed", fields: [] },
  pipe_error: { key: "host.log.pipe_error", fields: [] },
  service_error: { key: "host.log.service_error", fields: [] },
  recovery_failed: { key: "host.log.recovery_failed", fields: [] },
  update_staged: { key: "host.log.update_staged", fields: ["version"] },
  update_done: { key: "host.log.update_done", fields: ["version"] },
  update_failed: { key: "host.log.update_failed", fields: ["version"] },
  update_rejected: { key: "host.log.update_rejected", fields: [] },
  update_timeout: { key: "host.log.update_timeout", fields: ["version"] },
  old_cleanup_failed: { key: "host.log.old_cleanup_failed", fields: [] },
  update_self_answer: { key: "host.log.update_self_answer", fields: ["version"] },
  app_update_failed: { key: "host.log.app_update_failed", fields: [] },
};

/** The line's sentence; two events say something else when a field holds a word instead of a value. */
function sentenceOf(line: HostLogLine): Sentence | undefined {
  if (line.event === "exit" && line.fields?.code === "unknown") return { key: "host.log.exit.unknown", fields: [] };
  if (line.event === "update_self_answer" && line.fields?.result !== "ok") return { key: "host.log.update_self_answer.failed", fields: ["version"] };
  return Object.hasOwn(LOG_TEXT, line.event) ? LOG_TEXT[line.event as keyof typeof LOG_TEXT] : undefined;
}

/** One log line as a sentence: its catalog key and parameters, or the unknown entry. */
export function logSentence(line: HostLogLine, number: (value: number, digits?: number) => string): { key: MessageKey; params: MessageParams; known: boolean } {
  const text = sentenceOf(line);
  const fields = line.fields ?? {};
  if (!text || !text.fields.every((field) => (fields[field] ?? "").trim() !== "")) return { key: "host.log.unknown", params: {}, known: false };
  if (line.event === "restart") {
    const seconds = Number(fields.after_ms) / 1000;
    if (!Number.isFinite(seconds)) return { key: "host.log.unknown", params: {}, known: false };
    return { key: text.key, params: { seconds: number(seconds, Number.isInteger(seconds) ? 0 : 1) }, known: true };
  }
  // Only sentence placeholders leave this mapping; reasons and other raw fields stay in the disclosure.
  return { key: text.key, params: Object.fromEntries(text.fields.map((field) => [field, fields[field]!])), known: true };
}

/** The latest `count` lines, newest first (the service sends them oldest first). */
export function newestFirst(lines: readonly HostLogLine[], count = 50): HostLogLine[] {
  return lines.slice(-count).reverse();
}
