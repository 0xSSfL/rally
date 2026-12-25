import { describe, expect, it } from "vitest";

import { isMainCheckout, slugifyBranch, worktreeName } from "./worktree";

describe("worktree helpers", () => {
  it("names a worktree by its last segment", () => {
    expect(worktreeName("/home/me/app/wt/fix-login")).toBe("fix-login");
    expect(worktreeName("/home/me/app/wt/fix-login/")).toBe("fix-login");
  });

  it("slugifies branch names, empty stays empty", () => {
    expect(slugifyBranch("Fix Login Bug!")).toBe("fix-login-bug");
    expect(slugifyBranch("  feat/New Thing ")).toBe("feat/new-thing");
    expect(slugifyBranch("")).toBe("");
    expect(slugifyBranch("...")).toBe("");
  });

  it("detects the main checkout", () => {
    expect(isMainCheckout("/home/me/app/", "/home/me/app")).toBe(true);
    expect(isMainCheckout("/home/me/app/wt/x", "/home/me/app")).toBe(false);
    expect(isMainCheckout("/home/me/app", undefined)).toBe(false);
  });
});
