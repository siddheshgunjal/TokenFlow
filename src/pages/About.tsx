import packageJson from "../../package.json";

import { AboutSection } from "../components/settings/AboutSection";
import { openExternal } from "../lib/api";

// About/Support metadata. `package.json` is kept in sync with the root VERSION
// file by `npm run version:sync`, so it is the single source for the version.
const APP_VERSION = packageJson.version;
const WEBSITE_URL = packageJson.homepage;
const REPOSITORY_URL = packageJson.repository.url.replace(/\.git$/, "");
const RELEASE_URL = `${REPOSITORY_URL}/releases/tag/v${APP_VERSION}`;
const REPORT_ISSUE_URL = `${packageJson.bugs.url}/new?template=bug_report.yml`;
const FEATURE_REQUEST_URL = `${packageJson.bugs.url}/new?template=feature_request.yml`;
const AUTHOR_URL = "https://siddheshgunjal.github.io";

/**
 * Top-level About page: version/release button, website and GitHub links,
 * support templates, and the license footer.
 */
export function AboutPage() {
  function openLink(url: string) {
    void openExternal(url).catch((err) =>
      console.error("could not open link", err),
    );
  }

  return (
    <AboutSection
      version={APP_VERSION}
      websiteUrl={WEBSITE_URL}
      repositoryUrl={REPOSITORY_URL}
      releaseUrl={RELEASE_URL}
      reportIssueUrl={REPORT_ISSUE_URL}
      featureRequestUrl={FEATURE_REQUEST_URL}
      authorUrl={AUTHOR_URL}
      onOpenLink={openLink}
    />
  );
}
