// 내보내기의 적용 (ADR 0018): in the CamillaDSP panel and the Equalizer APO
// panel, the choice between 파일만 (today's files) and 적용, and with 적용
// what it reaches. CamillaDSP: the websocket address, then the running
// CamillaDSP's version and state, the design it runs and its clipped
// samples. Equalizer APO: the install and its config folder, SECS 2R's line
// in config.txt with the quiet 빼기 (one confirm sentence), and the design
// in its SECS2R folder. The panel's filled action applies (ExportScreen),
// and how the last apply ended stands right under it. The keys stand in
// the panel's name column and the values where the buttons stand (the
// export grid's subgrid), like the design name below.
// 관리 (Windows) applies the same way and hands the design to the SECS 2R
// Host service: CamillaDSP's panel adds the executable the service runs, and
// both panels add the service block (installed or not, what it does with
// the target now, and the quiet 관리 끄기 with its one confirm sentence).
import { useState, type KeyboardEvent, type ReactNode } from "react";
import { errorText } from "../../app/jobs/jobText";
import { CAMILLA_TEXT, SERVICE_TEXT, camillaDetail, camillaManaged, clockText, managedTargets, serviceView, setupFailedNext, type HostState, type ServiceView } from "../../host/model";
import { StopManagingConfirm } from "../../host/parts";
import type { MessageKey } from "../../i18n";
import { useLocale, useNumber, useT, type Translate } from "../../i18n/react";
import type { CamillaApplyStatus } from "../../ipc/bindings/CamillaApplyStatus";
import type { EqApoApplyStatus } from "../../ipc/bindings/EqApoApplyStatus";
import type { EqApoVariant } from "../../ipc/bindings/EqApoVariant";
import type { IncludeState } from "../../ipc/bindings/IncludeState";
import type { IpcError } from "../../ipc/bindings/IpcError";
import { Button, ConfirmDialog, ErrorNotice, Icon, Segmented, Spinner } from "../../ui";
import { describedBy } from "../../ui/Field";
import { TextBox } from "./fields";
import {
  APPLY_LEVELS,
  addressText,
  applyLevel,
  applyProblem,
  eqapoDesign,
  exeText,
  exportGroupBusy,
  hostFailureStands,
  isLoopback,
  type AddressProblem,
  type ApplyRun,
  type ApplyTarget,
  type EqApoDesign,
  type ExportActions,
  type ExportView,
  type HostFailure,
  type ScreenApplyLevel,
} from "./types";

/** The address field's id; the header's primary points at `${ADDRESS_ID}-error` while the address is invalid. */
const ADDRESS_ID = "export.apply.camilla.address";
/** Why Equalizer APO's 적용 is off (not installed); its button points here. */
const EQAPO_REASON_ID = "export.apply.eqapo.reason";
/** The CamillaDSP executable field (관리). */
const EXE_ID = "export.manage.camilla.exe";
/** Why the service cannot take `target` over (not installed, stopped, not answering); the row's 관리 button points here. */
const serviceReasonId = (target: ApplyTarget) => `export.manage.${target}.service.reason`;

const LEVEL_TEXT: Record<ScreenApplyLevel, MessageKey> = { files: "export.apply.level.files", apply: "export.apply.level.apply", manage: "export.apply.level.manage" };

const ADDRESS_PROBLEM_TEXT: Record<AddressProblem, MessageKey> = {
  format: "export.apply.camilla.address.format",
  port: "export.apply.camilla.address.port",
  remote: "export.apply.camilla.address.local_only",
};

/** CamillaDSP's `ProcessingState` names (`GetState`), lower-cased. Anything else shows as CamillaDSP wrote it. */
const CAMILLA_STATE: Record<string, { text: MessageKey; glyph: Glyph }> = {
  running: { text: "export.apply.camilla.state.running", glyph: "on" },
  starting: { text: "export.apply.camilla.state.starting", glyph: "busy" },
  paused: { text: "export.apply.camilla.state.paused", glyph: "off" },
  inactive: { text: "export.apply.camilla.state.inactive", glyph: "warning" },
  stalled: { text: "export.apply.camilla.state.stalled", glyph: "warning" },
};

const VARIANT_TEXT: Record<EqApoVariant, MessageKey> = {
  official: "export.apply.eqapo.variant.official",
  xt: "export.apply.eqapo.variant.xt",
  unknown: "export.apply.eqapo.variant.unknown",
};

const LINE_TEXT: Record<IncludeState, { text: MessageKey; glyph: Glyph }> = {
  present: { text: "export.apply.eqapo.line.present", glyph: "on" },
  absent: { text: "export.apply.eqapo.line.absent", glyph: "off" },
  damaged: { text: "export.apply.eqapo.line.damaged", glyph: "warning" },
};

const EQAPO_DESIGN_TEXT: Record<EqApoDesign, { text: MessageKey; glyph: Glyph }> = {
  this: { text: "export.apply.design.this", glyph: "on" },
  other: { text: "export.apply.design.other", glyph: "warning" },
  none: { text: "export.apply.design.none", glyph: "off" },
  unknown: { text: "export.apply.eqapo.design.unknown", glyph: "off" },
};

/* ── Pieces ─────────────────────────────────────────────────────────────── */

type Glyph = "on" | "off" | "busy" | "warning" | "danger";

/**
 * A state in words with a glyph before it: a filled dot (success, dimmed,
 * danger), a spinner, or the warning sign. `state` and `pid` mirror the shown
 * state as attributes, for checks that must not read the catalog text.
 */
function State({ glyph, id, live, state, pid, children }: { glyph: Glyph; id: string; live?: boolean; state?: string; pid?: number | null; children: ReactNode }) {
  return (
    <span className={`export-apply-state export-apply-state--${glyph}`} id={id} data-ui={id} data-state={state} data-pid={pid ?? undefined} role={live ? "status" : undefined}>
      <span className="export-apply-state__glyph" aria-hidden="true">
        {glyph === "busy" ? <Spinner size={14} /> : glyph === "warning" ? <Icon name="warning" size={16} /> : <span className="export-apply-state__dot" />}
      </span>
      <span className="export-apply-state__text">{children}</span>
    </span>
  );
}

/** One fact: its name in the names' column, its value where the buttons stand. */
function Entry({ label, children }: { label: ReactNode; children: ReactNode }) {
  return (
    <div className="export-apply__entry">
      <dt className="export-apply__key">{label}</dt>
      <dd className="export-apply__value">{children}</dd>
    </div>
  );
}

function Refresh({ target, view, actions, id = `export.apply.${target}.refresh` }: { target: ApplyTarget; view: ExportView; actions: ExportActions; id?: string }) {
  const t = useT();
  return (
    <Button size="sm" variant="quiet" static className="export-apply__refresh" data-ui={id} busy={view.apply.checking} onClick={actions.refreshApplyStatus}>
      {t("export.apply.refresh")}
    </Button>
  );
}

/** The status line before the first answer: being read, or not read yet (then 다시 확인 asks). */
function Unread({ target, view, actions }: { target: ApplyTarget; view: ExportView; actions: ExportActions }) {
  const t = useT();
  return (
    <span className="export-apply__line-value">
      {view.apply.checking ? (
        <State glyph="busy" id={`export.apply.${target}.state`} live>
          {t("export.apply.checking")}
        </State>
      ) : (
        <>
          <State glyph="off" id={`export.apply.${target}.state`} live>
            {t("export.apply.unread")}
          </State>
          <Refresh target={target} view={view} actions={actions} />
        </>
      )}
    </span>
  );
}

/* ── The block ──────────────────────────────────────────────────────────── */

/**
 * 파일만, 적용 or 관리 for one target; with 적용 what it reaches, with 관리
 * also what the service does. How the last apply ended stands under the
 * panel's actions (`ApplyOutcome`, ExportScreen). Not drawn in the tutorial,
 * which writes nothing.
 */
export function ApplyBlock({ target, view, actions, initialConfirm = false }: { target: ApplyTarget; view: ExportView; actions: ExportActions; initialConfirm?: boolean }) {
  const level = applyLevel(view, target);
  // A 관리 stored off Windows keeps its choice in sight, off with the reason; the service block needs Windows.
  const managed = level === "manage" && view.apply.windows;
  // A service that manages the target says so at every level: one from before 1.0 went on after the level had changed.
  const stillManaged = managedTargets(view.apply.host.status)[target];
  return (
    <div className="export-apply" data-ui={`export.apply.${target}.panel`}>
      <LevelField target={target} view={view} actions={actions} />
      {level !== "files" && target === "camilla" && <CamillaApply view={view} actions={actions} managed={managed} />}
      {level !== "files" && target === "eqapo" && <EqApoApply view={view} actions={actions} initialConfirm={initialConfirm} />}
      {(managed || stillManaged) && <ManageFacts target={target} view={view} actions={actions} />}
    </div>
  );
}

function LevelField({ target, view, actions }: { target: ApplyTarget; view: ExportView; actions: ExportActions }) {
  const t = useT();
  // Equalizer APO lives on Windows only: 적용 and 관리 stay in sight, off, with the reason.
  // 관리 runs a Windows service: off Windows CamillaDSP keeps 적용 and says why 관리 is off.
  const windows = view.apply.windows;
  const hint = windows ? undefined : t(target === "eqapo" ? "export.apply.eqapo.windows_only" : "export.apply.manage.windows_only");
  // An apply hands its design over at its end, by the level it finds then: held until that is done.
  const applying = view.apply.applying === target;
  // Leaving 관리 has the service let go of the target first, which ends a CamillaDSP it runs: asked once.
  const [leaving, setLeaving] = useState<ScreenApplyLevel | null>(null);
  const managed = applyLevel(view, target) === "manage" && managedTargets(view.apply.host.status)[target];
  const choose = (level: ScreenApplyLevel) => {
    if (managed && level !== "manage") setLeaving(level);
    else actions.setApplyLevel(target, level);
  };
  return (
    <div className="export-apply__level">
      <Segmented<ScreenApplyLevel>
        id={`export.apply.${target}.level`}
        label={t("export.apply.level")}
        size="sm"
        value={applyLevel(view, target)}
        options={APPLY_LEVELS.map((value) => ({ value, label: t(LEVEL_TEXT[value]), disabled: applying || (!windows && (value === "manage" || (value === "apply" && target === "eqapo"))) }))}
        onChange={choose}
        hint={hint}
        help={t(target === "camilla" ? "export.apply.camilla.help" : "export.apply.eqapo.help")}
      />
      <StopManagingConfirm
        id={`export.apply.${target}.level.confirm`}
        open={leaving !== null}
        host={view.apply.host.status}
        only={target}
        onClose={() => setLeaving(null)}
        onConfirm={() => leaving && actions.setApplyLevel(target, leaving)}
      />
    </div>
  );
}

/* ── CamillaDSP ─────────────────────────────────────────────────────────── */

function CamillaApply({ view, actions, managed }: { view: ExportView; actions: ExportActions; managed: boolean }) {
  const t = useT();
  const devices = view.camillaDevices;
  const placeholders = devices.capture.type === "file" || devices.playback.type === "file";
  return (
    <>
      <AddressField view={view} actions={actions} />
      {managed && <ExeField view={view} actions={actions} />}
      {placeholders && (
        // File placeholders hold 적용 off: CamillaDSP would read and write files that are not there. WASAPI and ASIO, the choices here, exist in its Windows builds only.
        <p className="export-apply__note export-apply__value" data-ui="export.apply.camilla.devices_note">
          <Icon name="info" size={18} />
          <span>{t(view.apply.windows ? "export.apply.camilla.placeholders" : "export.apply.camilla.placeholders.not_windows")}</span>
        </p>
      )}
      <dl className="export-apply__facts">
        <CamillaStatus status={view.apply.status?.camilla ?? null} view={view} actions={actions} />
      </dl>
    </>
  );
}

/**
 * `host:port`, typed freely and checked as typed (why it cannot be stored
 * shows under it, and the header's primary stays off); stored on Enter or
 * when the field is left. Escape puts the stored address back. An address
 * off this computer says what that means.
 */
function AddressField({ view, actions }: { view: ExportView; actions: ExportActions }) {
  const t = useT();
  const draft = view.apply.addressDraft;
  const text = addressText(view);
  const issue = applyProblem(view, "camilla");
  const problem = issue?.field === "address" ? issue.problem : null;
  const error = problem ? t(ADDRESS_PROBLEM_TEXT[problem]) : null;
  const remote = !problem && !isLoopback(text);
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      actions.saveCamillaAddress();
    } else if (event.key === "Escape" && draft !== null) {
      // The first Escape puts the stored address back; it does not leave the screen.
      event.stopPropagation();
      actions.setCamillaAddress(view.apply.settings.camilla.address);
    }
  };
  return (
    <div className="export-apply__address" data-ui="export.apply.camilla.address.field">
      <label className="ui-field__label export-apply__key export-apply__key--control" htmlFor={ADDRESS_ID} id={`${ADDRESS_ID}-label`}>
        {t("export.apply.camilla.address")}
      </label>
      <div className="export-apply__value export-apply__control">
        <TextBox
          id={ADDRESS_ID}
          value={text}
          onChange={actions.setCamillaAddress}
          onBlur={actions.saveCamillaAddress}
          onKeyDown={onKeyDown}
          invalid={!!error}
          describedBy={describedBy(ADDRESS_ID, remote, error)}
        />
      </div>
      {error && (
        <p className="ui-field__error export-apply__value" id={`${ADDRESS_ID}-error`} data-ui="export.apply.camilla.address.problem">
          <Icon name="error" size={16} />
          <span>{error}</span>
        </p>
      )}
      {remote && (
        <p className="export-apply__note export-apply__value" id={`${ADDRESS_ID}-hint`} data-ui="export.apply.camilla.address.remote">
          <Icon name="info" size={18} />
          <span>{t("export.apply.camilla.address.remote")}</span>
        </p>
      )}
    </div>
  );
}

/**
 * 관리: the camilladsp.exe the service runs, typed or picked, stored like
 * the address (Enter or leaving the field; the pick at once). Without one
 * the field says so and the header's primary stays off.
 */
function ExeField({ view, actions }: { view: ExportView; actions: ExportActions }) {
  const t = useT();
  const text = exeText(view);
  const missing = text.trim() === "";
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      actions.saveCamillaExe();
    } else if (event.key === "Escape" && view.apply.exeDraft !== null) {
      event.stopPropagation();
      actions.setCamillaExe(view.apply.settings.camilla.exe_path ?? "");
    }
  };
  return (
    <div className="export-apply__address" data-ui="export.manage.camilla.exe.field">
      <label className="ui-field__label export-apply__key export-apply__key--control" htmlFor={EXE_ID} id={`${EXE_ID}-label`}>
        {t("export.manage.camilla.exe")}
      </label>
      <div className="export-apply__value export-apply__control export-apply__exe">
        <TextBox id={EXE_ID} value={text} onChange={actions.setCamillaExe} onBlur={actions.saveCamillaExe} onKeyDown={onKeyDown} describedBy={missing ? `${EXE_ID}-hint` : undefined} />
        <Button size="sm" data-ui="export.manage.camilla.exe.browse" aria-describedby={`${EXE_ID}-label`} onClick={actions.pickCamillaExe}>
          {t("export.manage.camilla.exe.browse")}
        </Button>
      </div>
      {missing && (
        <p className="ui-field__hint export-apply__value" id={`${EXE_ID}-hint`} data-ui="export.manage.camilla.exe.missing">
          {t("export.manage.camilla.exe.missing")}
        </p>
      )}
    </div>
  );
}

function CamillaStatus({ status, view, actions }: { status: CamillaApplyStatus | null; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const number = useNumber();
  if (!status) {
    return (
      <Entry label={t("export.apply.status")}>
        <Unread target="camilla" view={view} actions={actions} />
      </Entry>
    );
  }
  if (!status.reachable || !status.status) {
    const reason = camillaReason(t, status.error, view.apply.settings.camilla.address);
    return (
      <Entry label={t("export.apply.status")}>
        <span className="export-apply__line-value">
          <State glyph="warning" id="export.apply.camilla.state" live>
            {t("export.apply.camilla.unreachable")}
          </State>
          <Refresh target="camilla" view={view} actions={actions} />
        </span>
        <p className="export-apply__reason" id="export.apply.camilla.reason" data-ui="export.apply.camilla.reason">
          {reason.cause} {reason.next}
        </p>
        {status.error && <Details error={status.error} />}
      </Entry>
    );
  }
  const camilla = status.status;
  const state = CAMILLA_STATE[camilla.state.toLowerCase()];
  const clipped = camilla.clipped_samples ?? 0;
  const design = status.design;
  return (
    <>
      <Entry label={t("export.apply.status")}>
        <span className="export-apply__line-value">
          <State glyph={state?.glyph ?? "off"} id="export.apply.camilla.state" live>
            {t("export.apply.camilla.version", { version: camilla.version, state: state ? t(state.text) : camilla.state })}
          </State>
          <Refresh target="camilla" view={view} actions={actions} />
        </span>
      </Entry>
      <Entry label={t("export.apply.camilla.design")}>
        {design.kind === "this" ? (
          <State glyph="on" id="export.apply.camilla.design">{t("export.apply.design.this")}</State>
        ) : design.kind === "other" ? (
          <>
            <State glyph="warning" id="export.apply.camilla.design">{t("export.apply.design.other")}</State>
            {/* Its title on its own line: the service's titles carry their own middle dots. */}
            <p className="export-apply__reason export-apply__title" data-ui="export.apply.camilla.design.title">
              {design.title}
            </p>
          </>
        ) : (
          <State glyph="off" id="export.apply.camilla.design">{t("export.apply.camilla.design.unknown")}</State>
        )}
      </Entry>
      {clipped > 0 && (
        <Entry label={t("export.apply.camilla.clipped")}>
          <State glyph="danger" id="export.apply.camilla.clipped">
            <span className="tabular">{t("export.apply.camilla.clipped.value", { count: number(clipped) })}</span>
          </State>
        </Entry>
      )}
    </>
  );
}

/** Why CamillaDSP did not answer: a connection failure in this screen's words, anything else as its code says. */
function camillaReason(t: Translate, error: IpcError | null, address: string): { cause: string; next: string } {
  if (!error || error.code === "apply_failed") {
    return { cause: t("export.apply.camilla.unreachable.cause", { address }), next: t("export.apply.camilla.unreachable.next") };
  }
  const text = errorText(t, error);
  return { cause: text.cause, next: text.next };
}

/** The raw text behind 자세히, as ErrorNotice keeps it. */
function Details({ error }: { error: IpcError }) {
  return <RawDetails text={[`[${error.code}]`, error.detail].filter(Boolean).join(" ")} />;
}

function RawDetails({ text }: { text: string }) {
  const t = useT();
  return (
    <details className="ui-details export-apply__details">
      <summary>{t("ui.details")}</summary>
      <pre className="ui-details__raw">{text}</pre>
    </details>
  );
}

/* ── Equalizer APO ──────────────────────────────────────────────────────── */

function EqApoApply({ view, actions, initialConfirm }: { view: ExportView; actions: ExportActions; initialConfirm: boolean }) {
  return (
    <dl className="export-apply__facts">
      <EqApoStatus status={view.apply.status?.eqapo ?? null} view={view} actions={actions} initialConfirm={initialConfirm} />
    </dl>
  );
}

function EqApoStatus({ status, view, actions, initialConfirm }: { status: EqApoApplyStatus | null; view: ExportView; actions: ExportActions; initialConfirm: boolean }) {
  const t = useT();
  if (!status) {
    return (
      <Entry label={t("export.apply.eqapo.install")}>
        <Unread target="eqapo" view={view} actions={actions} />
      </Entry>
    );
  }
  if (!status.installed) {
    return (
      <Entry label={t("export.apply.eqapo.install")}>
        <span className="export-apply__line-value">
          <State glyph="off" id="export.apply.eqapo.state" live>
            {t("export.apply.eqapo.not_installed")}
          </State>
          <Refresh target="eqapo" view={view} actions={actions} />
        </span>
        <p className="export-apply__reason" id={EQAPO_REASON_ID} data-ui={EQAPO_REASON_ID}>
          {t("export.apply.eqapo.not_installed.reason")}
        </p>
      </Entry>
    );
  }
  return (
    <>
      <Entry label={t("export.apply.eqapo.install")}>
        <span className="export-apply__line-value">
          <State glyph="on" id="export.apply.eqapo.state" live>
            {t(VARIANT_TEXT[status.variant])}
          </State>
          <Refresh target="eqapo" view={view} actions={actions} />
        </span>
      </Entry>
      {status.config_path && (
        <Entry label={t("export.apply.eqapo.folder")}>
          <span className="export-path" data-ui="export.apply.eqapo.folder">
            {status.config_path}
          </span>
        </Entry>
      )}
      {status.error ? (
        <Entry label={t("export.apply.eqapo.line")}>
          <State glyph="warning" id="export.apply.eqapo.line">
            {t("export.apply.unread")}
          </State>
          <p className="export-apply__reason" data-ui="export.apply.eqapo.line_note">
            {eqapoUnreadable(t, status.error)}
          </p>
          <Details error={status.error} />
        </Entry>
      ) : (
        <EqApoLine status={status} view={view} actions={actions} initialConfirm={initialConfirm} />
      )}
    </>
  );
}

/** SECS 2R's line in a config.txt that could be read, and the design it stands for. */
function EqApoLine({ status, view, actions, initialConfirm }: { status: EqApoApplyStatus; view: ExportView; actions: ExportActions; initialConfirm: boolean }) {
  const t = useT();
  const line = LINE_TEXT[status.include];
  const design = EQAPO_DESIGN_TEXT[eqapoDesign(view)];
  return (
    <>
      <Entry label={t("export.apply.eqapo.line")}>
        <span className="export-apply__line-value">
          <State glyph={line.glyph} id="export.apply.eqapo.line">
            {t(line.text)}
          </State>
          {status.include === "present" && <Revert view={view} actions={actions} initialConfirm={initialConfirm} />}
        </span>
        {status.include !== "present" && (
          // What 적용 does to config.txt, said before the click; a damaged pair is repaired by it.
          <p className="export-apply__reason" data-ui="export.apply.eqapo.line_note">
            {t(status.include === "absent" ? "export.apply.eqapo.line.absent.note" : "export.apply.eqapo.line.damaged.note")}
          </p>
        )}
      </Entry>
      <Entry label={t("export.apply.eqapo.design")}>
        <State glyph={design.glyph} id="export.apply.eqapo.design">
          {t(design.text)}
        </State>
      </Entry>
    </>
  );
}

/** Why config.txt could not be read: the named reasons in their own words, any other failure in this row's. */
function eqapoUnreadable(t: Translate, error: IpcError): string {
  const text = error.params.reason ? errorText(t, error) : { cause: t("export.apply.eqapo.unreadable"), next: t("export.apply.eqapo.unreadable.next") };
  return `${text.cause} ${text.next}`;
}

/** 빼기: quiet, after the line it removes, and asked once in one sentence. */
function Revert({ view, actions, initialConfirm }: { view: ExportView; actions: ExportActions; initialConfirm: boolean }) {
  const t = useT();
  const [confirming, setConfirming] = useState(initialConfirm);
  return (
    <>
      <Button
        size="sm"
        variant="quiet"
        data-ui="export.apply.eqapo.revert"
        busy={view.apply.reverting}
        disabled={view.apply.applying === "eqapo"}
        onClick={() => setConfirming(true)}
      >
        {t("export.apply.eqapo.revert")}
      </Button>
      <RevertConfirm open={confirming} managed={managedTargets(view.apply.host.status).eqapo} onClose={() => setConfirming(false)} onConfirm={actions.revertEqapo} />
    </>
  );
}

/** The confirm for 빼기: the action named in the title and on its button, and the consequence, which for a managed line starts with the service's repair ending. */
export function RevertConfirm({ open, managed = false, onClose, onConfirm, inline }: { open: boolean; managed?: boolean; onClose: () => void; onConfirm: () => void; inline?: boolean }) {
  const t = useT();
  return (
    <ConfirmDialog
      open={open}
      inline={inline}
      id="export.apply.eqapo.revert.confirm"
      title={t("export.apply.eqapo.revert.title")}
      body={t(managed ? "export.apply.eqapo.revert.body.managed" : "export.apply.eqapo.revert.body")}
      confirmLabel={t("export.apply.eqapo.revert")}
      onClose={onClose}
      onConfirm={onConfirm}
    />
  );
}

/* ── 관리: the SECS 2R Host service ─────────────────────────────────────── */

/** The service's state as a glyph, and the sentence under it that says why the row needs it or what to do. */
const SERVICE_GLYPH: Record<ServiceView, Glyph> = { checking: "busy", not_installed: "off", stopped: "warning", unreachable: "warning", running: "on" };
const SERVICE_REASON: Partial<Record<ServiceView, MessageKey>> = {
  not_installed: "host.install.why",
  stopped: "host.stopped.next",
  unreachable: "host.unreachable.next",
};

/**
 * 관리's facts under a row: the service (with 서비스 설치 while it is not
 * installed), and while it runs what it does with this target, with the
 * quiet 관리 끄기 after it. A host action that failed from this row says so
 * under them while it still holds.
 */
function ManageFacts({ target, view, actions }: { target: ApplyTarget; view: ExportView; actions: ExportActions }) {
  const host = view.apply.host;
  const service = serviceView(host.service, host.status);
  return (
    <>
      <dl className="export-apply__facts" data-ui={`export.manage.${target}`}>
        <ServiceEntry target={target} service={service} view={view} actions={actions} />
        {service === "running" && host.status && (target === "camilla" ? <CamillaManagedEntry status={host.status} view={view} actions={actions} /> : <EqApoManagedEntries status={host.status} view={view} actions={actions} />)}
      </dl>
      {host.failure?.target === target && hostFailureStands(host) && <HostFailureNotice failure={host.failure} />}
    </>
  );
}

function ServiceEntry({ target, service, view, actions }: { target: ApplyTarget; service: ServiceView; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const installing = view.apply.host.installing;
  const reason = installing ? "host.install.waiting" : SERVICE_REASON[service];
  return (
    <Entry label={t("host.service")}>
      <span className="export-apply__line-value">
        {/* While Windows asks, the service is still not installed: the state says so and the busy button carries the progress. */}
        <State glyph={SERVICE_GLYPH[service]} id={`export.manage.${target}.service`} state={service} live>
          {t(SERVICE_TEXT[service])}
        </State>
        {(service === "not_installed" || installing) && (
          // Registering the service is the one step that needs administrator approval; the reason says so before the click.
          <Button size="sm" data-ui={`export.manage.${target}.install`} busy={installing} aria-describedby={serviceReasonId(target)} onClick={() => actions.installHost(target)}>
            {t("host.install")}
          </Button>
        )}
        {(service === "stopped" || service === "unreachable") && <Refresh target={target} view={view} actions={actions} id={`export.manage.${target}.refresh`} />}
      </span>
      {reason && (
        <p className="export-apply__reason" id={serviceReasonId(target)} data-ui={serviceReasonId(target)}>
          {t(reason)}
        </p>
      )}
    </Entry>
  );
}

/** What the service does with CamillaDSP: nothing yet, or the process it keeps running and why it is not running now. */
function CamillaManagedEntry({ status, view, actions }: { status: HostState; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const locale = useLocale();
  const managed = camillaManaged(status);
  const text = CAMILLA_TEXT[managed.kind];
  const detail = camillaDetail(t, managed, (iso) => clockText(iso, view.apply.host.now, locale), "host.camilla.given_up.next");
  return (
    <Entry label={t("host.camilla")}>
      <span className="export-apply__line-value">
        <State glyph={text.glyph} id="export.manage.camilla.state" state={managed.kind} pid={managed.kind === "running" ? managed.pid : null} live>
          {t(text.text)}
          {managed.kind === "running" && managed.pid !== null && <span className="export-apply__pid tabular">{t("host.camilla.pid", { pid: managed.pid })}</span>}
        </State>
        {managed.kind !== "unmanaged" && <StopManaging target="camilla" view={view} actions={actions} />}
      </span>
      {detail && (
        <p className="export-apply__reason" data-ui="export.manage.camilla.reason">
          {detail}
        </p>
      )}
      {managed.kind === "given_up" && managed.reason && <RawDetails text={managed.reason} />}
    </Entry>
  );
}

/** What the service does with Equalizer APO: whether it keeps SECS 2R's line, and when it last put the line back. */
function EqApoManagedEntries({ status, view, actions }: { status: HostState; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const locale = useLocale();
  const managed = !!status.managed.eqapo;
  return (
    <>
      <Entry label={t("host.eqapo")}>
        <span className="export-apply__line-value">
          <State glyph={managed ? "on" : "off"} id="export.manage.eqapo.state" state={managed ? "on" : "off"} live>
            {t(managed ? "host.eqapo.on" : "host.eqapo.off")}
          </State>
          {managed && <StopManaging target="eqapo" view={view} actions={actions} />}
        </span>
        {managed && status.eqapo_error && (
          <>
            <p className="export-apply__reason" data-ui="export.manage.eqapo.reason">
              {t("host.eqapo.error")}
            </p>
            <RawDetails text={status.eqapo_error} />
          </>
        )}
      </Entry>
      {managed && (
        <Entry label={t("host.eqapo.repair")}>
          <span className="tabular" data-ui="export.manage.eqapo.repair">
            {status.last_repair ? <time dateTime={status.last_repair}>{clockText(status.last_repair, view.apply.host.now, locale)}</time> : t("host.eqapo.repair.none")}
          </span>
        </Entry>
      )}
    </>
  );
}

/** 관리 끄기: quiet, after the state it ends, and asked once in one sentence (the service lets go of both targets). */
function StopManaging({ target, view, actions }: { target: ApplyTarget; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const [confirming, setConfirming] = useState(false);
  return (
    <>
      <Button size="sm" variant="quiet" data-ui={`export.manage.${target}.stop`} busy={view.apply.host.stopping} disabled={exportGroupBusy(view)} onClick={() => setConfirming(true)}>
        {t("host.stop")}
      </Button>
      <StopManagingConfirm id={`export.manage.${target}.stop.confirm`} open={confirming} host={view.apply.host.status} onClose={() => setConfirming(false)} onConfirm={() => actions.stopManaging(target)} />
    </>
  );
}

function HostFailureNotice({ failure }: { failure: HostFailure }) {
  const t = useT();
  const text = failure.action === "install" ? { cause: t("host.install.failed"), next: t(setupFailedNext("install", failure.error)) } : { cause: t("host.stop.failed"), next: t("host.stop.failed.next") };
  return (
    <div className="export-apply__full" data-ui={`export.manage.${failure.target}.failure`}>
      <ErrorNotice cause={text.cause} next={text.next} detail={failure.error.detail} code={failure.error.code} />
    </div>
  );
}

/* ── How it ended ───────────────────────────────────────────────────────── */

const APPLIED_TEXT: Record<ApplyTarget, MessageKey> = { camilla: "export.apply.camilla.applied", eqapo: "export.apply.eqapo.applied" };
/** 관리 applied and handed over: what the service now does with the app closed. */
const MANAGED_TEXT: Record<ApplyTarget, MessageKey> = { camilla: "export.manage.camilla.applied", eqapo: "export.manage.eqapo.applied" };

export function ApplyOutcome({ target, run, view, actions }: { target: ApplyTarget; run: ApplyRun; view: ExportView; actions: ExportActions }) {
  const t = useT();
  const id = `export.apply.${target}.outcome`;
  if (run.status === "applied") {
    return (
      <div className="export-apply__full export-outcome" data-ui={id} data-outcome={run.handedOver ? "handed_over" : "applied"} role="status">
        <Icon name="check" size={18} weight="semibold" className="export-outcome__icon" />
        <p className="export-outcome__text">{t(run.handedOver ? "export.manage.camilla.handed_over" : run.managed ? MANAGED_TEXT[target] : APPLIED_TEXT[target])}</p>
        <Button size="sm" variant="quiet" icon="folder" data-ui={`${id}.open`} onClick={() => actions.openFolder(run.folder)}>
          {t("export.folder.open")}
        </Button>
      </div>
    );
  }
  if (run.status === "reverted") {
    return (
      <p className="export-apply__full export-outcome export-outcome--muted" data-ui={id} role="status">
        <Icon name="info" size={18} />
        <span>{t("export.apply.eqapo.reverted")}</span>
      </p>
    );
  }
  if (run.status === "rolled_back") {
    // CamillaDSP's own words are what the user fixes the devices by, so they stay in sight.
    return (
      <div className="export-apply__full" data-ui={id}>
        <ErrorNotice
          cause={t("export.apply.camilla.rolled_back")}
          next={
            <>
              <span className="export-apply__said">
                <span className="export-apply__said-label">{t("export.apply.camilla.said")}</span>
                <code className="export-apply__said-text" data-ui={`${id}.camilla_error`}>
                  {run.error.detail}
                </code>
              </span>
              <span className="export-apply__said-next">{t("export.apply.camilla.rolled_back.next")}</span>
            </>
          }
        />
      </div>
    );
  }
  const text = failureText(t, target, run.error);
  // The folder that could not be written, as the service named it, or Equalizer APO's config folder.
  const path = run.error.params.path ?? (target === "eqapo" && run.error.code === "permission_denied" && !remoteSession(run.error) ? view.apply.status?.eqapo.config_path ?? null : null);
  return (
    <div className="export-apply__full" data-ui={id}>
      <ErrorNotice
        cause={text.cause}
        next={
          <>
            {path && (
              <span className="export-apply__said">
                <span className="export-apply__said-label">{t("export.apply.path")}</span>
                <code className="export-apply__said-text" data-ui={`${id}.path`}>
                  {path}
                </code>
              </span>
            )}
            <span className="export-apply__said-next">{text.next}</span>
          </>
        }
        detail={run.error.detail}
        code={run.error.code}
      />
    </div>
  );
}

/** The service takes changes from the session at the PC's own screen only. One without the reason names the session that asked. */
const remoteSession = (error: IpcError) => error.code === "permission_denied" && (error.params.reason === "console_session" || error.params.client_session !== undefined);

/** A failed apply in the row's words: a remote session the service refuses, write access to Equalizer APO's folder, else what the code says. */
export function failureText(t: Translate, target: ApplyTarget, error: IpcError): { cause: string; next: string } {
  // The design was applied before the service was asked to take it over.
  if (remoteSession(error)) return { cause: t("export.manage.remote_session"), next: t(target === "eqapo" ? "export.manage.eqapo.remote_session.next" : "export.manage.camilla.remote_session.next") };
  if (error.code === "permission_denied") {
    return target === "eqapo"
      ? { cause: t("export.apply.eqapo.permission"), next: t("export.apply.eqapo.permission.next") }
      : { cause: t("export.apply.camilla.permission"), next: t("export.apply.camilla.permission.next") };
  }
  if (target === "eqapo" && error.code === "unsupported" && !error.params.reason) return { cause: t("export.apply.eqapo.not_installed.cause"), next: t("export.apply.eqapo.not_installed.next") };
  // The service (SYSTEM) opens no network path for a request.
  if (error.params.reason === "not_local_drive" && error.params.field === "apply.camilla.exe_path") return { cause: t("export.manage.camilla.exe.not_local.cause"), next: t("export.manage.camilla.exe.not_local.next") };
  // 관리 without camilladsp.exe (the service checks before any job starts).
  if (error.code === "invalid_request" && error.params.field === "apply.camilla.exe_path") return { cause: t("export.manage.camilla.exe.missing.cause"), next: t("export.manage.camilla.exe.missing.next") };
  const text = errorText(t, error);
  return { cause: text.cause, next: text.next };
}

/** The sentence that says why Equalizer APO's row button is off: the missing install, or the service; its button points there. */
export function eqapoReason(view: ExportView): string | undefined {
  const problem = applyProblem(view, "eqapo");
  if (problem?.field === "eqapo" && problem.problem === "not_installed") return EQAPO_REASON_ID;
  if (problem?.field === "host" && problem.problem !== "checking") return serviceReasonId("eqapo");
  return undefined;
}
