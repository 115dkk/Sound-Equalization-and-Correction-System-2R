// Surfaces. A card is one unit with a title that names it; a section is a
// titled group inside a card; "고급" folds the second tier of options away
// (ARCHITECTURE §7: main path and local detail disclosures).
import { useId, useState, type HTMLAttributes, type ReactNode } from "react";
import { useT } from "../i18n/react";
import { HelpTip } from "./HelpTip";
import { Icon } from "./Icon";

type CardProps = Omit<HTMLAttributes<HTMLElement>, "title"> & {
  title?: ReactNode;
  /** One line under the title; omit when the title says enough. */
  description?: ReactNode;
  help?: ReactNode;
  /** Controls at the right end of the header (quiet buttons, a pill). */
  actions?: ReactNode;
  /** Results that no longer match the inputs: dimmed body and a marker. */
  stale?: boolean;
  /** Tight padding for dense data cards (tables, graphs). */
  dense?: boolean;
  children?: ReactNode;
};

export function Card({ title, description, help, actions, stale, dense, className, children, ...rest }: CardProps) {
  const titleId = useId();
  const helpId = `${rest.id ?? (rest as { "data-ui"?: string })["data-ui"] ?? titleId}.help`;
  return (
    <section
      className={["ui-card", dense && "ui-card--dense", stale && "ui-card--stale", className].filter(Boolean).join(" ")}
      aria-labelledby={title ? titleId : undefined}
      {...rest}
    >
      {(title || actions) && (
        <header className="ui-card__header">
          <div className="ui-card__heading">
            {title && <div className="ui-heading-help">
              <h2 id={titleId} className="ui-card__title">{title}</h2>
              {help && <HelpTip id={helpId} labelledBy={titleId} content={help} />}
            </div>}
            {description && <p className="ui-card__description">{description}</p>}
          </div>
          {actions && <div className="ui-card__actions">{actions}</div>}
        </header>
      )}
      <div className="ui-card__body">{children}</div>
    </section>
  );
}

export function Section({
  title,
  description,
  help,
  children,
  className,
  ...rest
}: Omit<HTMLAttributes<HTMLElement>, "title"> & { title: ReactNode; description?: ReactNode; help?: ReactNode; children: ReactNode }) {
  const titleId = useId();
  return (
    <section className={["ui-section", className].filter(Boolean).join(" ")} aria-labelledby={titleId} {...rest}>
      <div className="ui-heading-help">
        <h3 id={titleId} className="ui-section__title">{title}</h3>
        {help && <HelpTip id={`${rest.id ?? (rest as { "data-ui"?: string })["data-ui"] ?? titleId}.help`} labelledBy={titleId} content={help} />}
      </div>
      {description && <p className="ui-section__description">{description}</p>}
      <div className="ui-section__body">{children}</div>
    </section>
  );
}

/** The folded "고급" part of a section. Hidden content is removed, not disabled. */
export function Advanced({
  children,
  defaultOpen = false,
  open: controlledOpen,
  onOpenChange,
  id,
  panelId: explicitPanelId,
  count,
  label,
  summary,
}: {
  children: ReactNode;
  defaultOpen?: boolean;
  /** Controlled open state; when omitted, `Advanced` manages its own state from `defaultOpen`. */
  open?: boolean | undefined;
  onOpenChange?: ((open: boolean) => void) | undefined;
  /** Stable id for the toggle, so the tutorial can point at it. */
  id?: string;
  /** Optional id for the expandable panel, shared with an external toggle. */
  panelId?: string | undefined;
  /** How many options are inside, shown while folded. */
  count?: number;
  /** Name the local settings; other sections keep the default 고급 label. */
  label?: ReactNode;
  /** Non-default options folded inside, shown inline on the folded row while closed. */
  summary?: readonly string[] | undefined;
}) {
  const t = useT();
  const [uncontrolledOpen, setUncontrolledOpen] = useState(defaultOpen);
  const open = controlledOpen ?? uncontrolledOpen;
  const toggle = () => {
    const next = !open;
    if (controlledOpen === undefined) setUncontrolledOpen(next);
    onOpenChange?.(next);
  };
  const generatedPanelId = useId();
  const panelId = explicitPanelId ?? generatedPanelId;
  const hasSummary = !open && !!summary && summary.length > 0;
  return (
    <div className={["ui-advanced", open && "ui-advanced--open"].filter(Boolean).join(" ")}>
      <button
        type="button"
        id={id}
        data-ui={id}
        className="ui-advanced__toggle"
        aria-expanded={open}
        aria-controls={open ? panelId : undefined}
        onClick={toggle}
      >
        <span className="ui-advanced__head">
          <Icon name="chevronRight" size={16} className="ui-advanced__chevron" />
          <span>{label ?? t("ui.advanced")}</span>
          {count !== undefined && !open && <span className="ui-advanced__count tabular">{t("ui.advanced.count", { count })}</span>}
        </span>
        {hasSummary && (
          <span className="ui-advanced__summary" data-ui={id ? `${id}.summary` : undefined}>
            <span className="ui-advanced__status">
              <span className="ui-advanced__dot" aria-hidden="true" />
              <span className="ui-advanced__changed tabular">{t("ui.advanced.changed", { count: summary.length })}</span>
            </span>
            <span className="ui-advanced__items">{summary.join(", ")}</span>
          </span>
        )}
      </button>
      {open && (
        <div id={panelId} className="ui-advanced__panel">
          {children}
        </div>
      )}
    </div>
  );
}
