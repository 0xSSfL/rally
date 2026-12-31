import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";

import FactoryPage from "./FactoryPage";

describe("FactoryPage", () => {
  it("renders the real local factory: labelled local, create form, no samples", () => {
    const html = renderToString(<FactoryPage />);
    expect(html).toContain("Local factory");
    expect(html).toContain("this browser profile");
    expect(html).toContain("New local ticket");
    expect(html).toContain("Create &amp; dispatch");
    expect(html).toContain("Create planned");
    expect(html).toContain("Kill switch");
    expect(html).toContain("No factory tickets yet");
    expect(html).toContain("Parked / killed");
    expect(html).toContain("0 parked");
    expect(html).toContain("0 killed");
    // The fake sample board is gone.
    expect(html).not.toContain("Sample");
    expect(html).not.toContain("No live factory feed yet");
    expect(html).not.toContain("sample data");
  });

  it("renders the true empty state when the feed has no tickets", () => {
    const html = renderToString(<FactoryPage tickets={[]} />);
    expect(html).toContain("No factory tickets yet");
    expect(html).not.toContain("Sample");
    expect(html).not.toContain("Local factory");
    expect(html).toContain("Nothing parked or killed.");
  });

  it("renders feed tickets, flags gate problems, surfaces parked/killed", () => {
    const html = renderToString(
      <FactoryPage
        tickets={[
          {
            id: "live-1",
            title: "Fix the thing",
            outcome: "",
            verifyCommand: "",
            budget: { minutes: 60 },
            state: "building",
          },
          {
            id: "live-2",
            title: "Blocked thing",
            outcome: "Works",
            verifyCommand: "npm test",
            budget: { minutes: 60, attempts: 2, maxDiffLines: 300 },
            state: "parked",
            statusNote: "Waiting on native Arch test",
          },
          {
            id: "live-3",
            title: "Stopped thing",
            outcome: "Works",
            verifyCommand: "npm test",
            budget: { minutes: 60, attempts: 2, maxDiffLines: 300 },
            state: "killed",
            statusNote: "kill switch: owner stop",
          },
          {
            id: "live-4",
            title: "Decision thing",
            outcome: "Works",
            verifyCommand: "npm test",
            budget: { minutes: 60, attempts: 2, maxDiffLines: 300 },
            state: "needs-you",
            needsYouReason: "Screenshot approval before a PR is opened.",
          },
        ]}
      />,
    );
    for (const label of ["Planned", "Building", "Proving", "Needs you", "Merged"]) {
      expect(html).toContain(label);
    }
    expect(html).toContain("Fix the thing");
    expect(html).not.toContain("Sample");
    expect(html).toContain("Gate would reject");
    expect(html).toContain("no attempt budget");
    expect(html).toContain("no diff-line budget");
    // Parked/killed are counted and shown with reasons, never dropped.
    expect(html).toContain("1 parked");
    expect(html).toContain("1 killed");
    expect(html).toContain("Waiting on native Arch test");
    expect(html).toContain("kill switch: owner stop");
    expect(html).toContain("Screenshot approval before a PR is opened.");
    expect(html).toContain("1 needs you");
  });
});
