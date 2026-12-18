import { Icon, type IconName } from "../Icons";
import { LogExportSection } from "../LogExportSection";
import { Logo, Wordmark } from "../Logo";

/**
 * About section: CSS-only hero, version/release button, website and GitHub
 * buttons, the support cards, and the license footer. All links arrive as
 * prebuilt URLs and open through the parent-supplied `onOpenLink`, so this
 * component stays free of Tauri/API imports (demo-parity isolation); the
 * `LogExportSection` renders its own self-contained card and reaches `lib/api`
 * through the same isolation layer, degrading to a clear error in the
 * browser demo.
 */
export function AboutSection({
  version,
  websiteUrl,
  repositoryUrl,
  releaseUrl,
  reportIssueUrl,
  featureRequestUrl,
  authorUrl,
  onOpenLink,
}: {
  version: string;
  websiteUrl: string;
  repositoryUrl: string;
  releaseUrl: string;
  reportIssueUrl: string;
  featureRequestUrl: string;
  authorUrl: string;
  onOpenLink: (url: string) => void;
}) {
  return (
    <div className="space-y-4">
      <section className="about-hero relative overflow-hidden rounded-2xl border border-white/[0.07] px-6 py-10 text-center shadow-card sm:px-10 sm:py-12">
        <div className="about-hero-halo" aria-hidden="true" />
        <div className="relative z-10 mx-auto flex max-w-3xl flex-col items-center">
          <span className="inline-flex items-center gap-2 rounded-full border border-accent/25 bg-accent/[0.06] px-3.5 py-1.5 text-[10px] font-semibold uppercase tracking-[0.22em] text-accent/90">
            Open source · Private by design
          </span>

          <div className="mt-6 flex flex-wrap items-center justify-center gap-4 sm:gap-6">
            <Logo className="h-20 w-20 drop-shadow-[0_0_36px_rgba(0,212,192,0.35)] sm:h-24 sm:w-24" />
            <Wordmark className="text-5xl font-bold tracking-tight sm:text-6xl" />
          </div>

          <h2 className="mt-6 text-3xl font-semibold tracking-tight text-white sm:text-[2.6rem] sm:leading-[1.1]">
            Know exactly where your{" "}
            <span className="about-hero-accent">tokens</span> go.
          </h2>

          <p className="mt-4 max-w-2xl text-sm leading-relaxed text-muted sm:text-[15px]">
            A local-first dashboard for your local AI and frontier AI usage.
            Track tokens, cache, limits, balances, and history - all on this
            device.
          </p>

          <div className="mt-6 flex flex-wrap items-center justify-center gap-2.5">
            <button
              type="button"
              onClick={() => onOpenLink(releaseUrl)}
              className="inline-flex items-center gap-2 rounded-full border border-white/10 bg-white/[0.04] px-4 py-2 text-sm font-medium text-muted transition-colors hover:border-accent/30 hover:text-accent"
              title="View release notes on GitHub"
            >
              v{version}
            </button>
            <button
              type="button"
              onClick={() => onOpenLink(websiteUrl)}
              className="inline-flex items-center gap-2 rounded-full border border-white/10 bg-white/[0.04] px-4 py-2 text-sm font-medium text-muted transition-colors hover:border-accent/30 hover:text-accent"
            >
              <Icon name="external" className="h-4 w-4" />
              Website
            </button>
            <button
              type="button"
              onClick={() => onOpenLink(repositoryUrl)}
              className="inline-flex items-center gap-2 rounded-full border border-white/10 bg-white/[0.04] px-4 py-2 text-sm font-medium text-muted transition-colors hover:border-accent/30 hover:text-accent"
            >
              <Icon name="github" className="h-4 w-4" />
              GitHub
            </button>
          </div>
        </div>
      </section>

      <div className="grid gap-4">
        <SupportCard
          icon="alert"
          title="Report a problem"
          description="Found a bug or a crash? Opens the Bug Report template on GitHub."
          buttonLabel="Report a problem"
          onClick={() => onOpenLink(reportIssueUrl)}
        />
        <LogExportSection
          heading="h3"
          description="Export recent application logs to include with a bug report."
        />

        <SupportCard
          icon="sparkles"
          title="Request engine/provider support"
          description="Missing a local engine or frontier provider? Opens the Feature Request template on GitHub."
          buttonLabel="Request support"
          onClick={() => onOpenLink(featureRequestUrl)}
        />
      </div>

      <p className="pt-2 text-center text-[11px] text-slate-600">
        TokenFlow is local-first and GPL-3.0-only. Made by{" "}
        <button
          type="button"
          onClick={() => onOpenLink(authorUrl)}
          className="font-medium text-slate-500 underline decoration-slate-600 underline-offset-2 transition-colors hover:text-accent hover:decoration-accent/60"
        >
          Siddhesh Gunjal
        </button>
        .
      </p>
    </div>
  );
}

function SupportCard({
  icon,
  title,
  description,
  buttonLabel,
  onClick,
}: {
  icon: IconName;
  title: string;
  description: string;
  buttonLabel: string;
  onClick: () => void;
}) {
  return (
    <div className="card flex items-start gap-3 p-5">
      <span className="grid h-12 w-12 shrink-0 place-items-center rounded-xl bg-white/[0.04] text-slate-400 ring-1 ring-white/[0.06] self-center">
        <Icon name={icon} className="h-8 w-8" />
      </span>
      <div className="min-w-0 flex-1">
        <h3 className="text-sm font-semibold text-slate-200">{title}</h3>
        <p className="mt-1 text-sm leading-relaxed text-slate-500">
          {description}
        </p>
      </div>
      <button
        type="button"
        onClick={onClick}
        className="btn-secondary shrink-0 self-center"
      >
        <Icon name="external" className="h-4 w-4" />
        {buttonLabel}
      </button>
    </div>
  );
}
