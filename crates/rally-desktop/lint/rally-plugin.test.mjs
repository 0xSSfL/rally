import { describe, expect, it } from "vitest";
import plugin, { containsRawShellXml, findPhysicalClasses } from "./rally-plugin.mjs";

describe("findPhysicalClasses", () => {
  it("maps physical utilities to logical ones", () => {
    expect(findPhysicalClasses("flex ml-2 pr-4 text-left")).toEqual([
      ["ml-2", "ms-2"],
      ["pr-4", "pe-4"],
      ["text-left", "text-start"],
    ]);
    expect(findPhysicalClasses("mr-auto pl-2 text-right right-4")).toEqual([
      ["mr-auto", "me-auto"],
      ["pl-2", "ps-2"],
      ["text-right", "text-end"],
      ["right-4", "end-4"],
    ]);
  });

  it("handles variants, negatives, and border/rounded sides", () => {
    expect(findPhysicalClasses("hover:ml-1 -mr-2 sm:text-right border-l rounded-r-lg")).toEqual([
      ["hover:ml-1", "hover:ms-1"],
      ["-mr-2", "-me-2"],
      ["sm:text-right", "sm:text-end"],
      ["border-l", "border-s"],
      ["rounded-r-lg", "rounded-e-lg"],
    ]);
  });

  it("leaves logical and unrelated classes alone", () => {
    expect(findPhysicalClasses("ms-2 me-auto ps-4 pe-4 text-start start-0 end-0 border-s px-3 mx-auto")).toEqual([]);
    // Words merely containing a physical fragment are not utilities.
    expect(findPhysicalClasses("highlight-leftish bright-2")).toEqual([]);
  });
});

describe("containsRawShellXml", () => {
  it("catches synthetic shell notices", () => {
    expect(containsRawShellXml('<shell id="sh_1" state="completed">done</shell>')).toBe(true);
    expect(containsRawShellXml("prefix </shell> suffix")).toBe(true);
  });

  it("ignores ordinary text and other tags", () => {
    expect(containsRawShellXml("run it in the shell")).toBe(false);
    expect(containsRawShellXml("<div>shell</div>")).toBe(false);
    expect(containsRawShellXml("<shellfish>")).toBe(false);
  });
});

describe("plugin shape", () => {
  it("registers the three Rally rules", () => {
    expect(Object.keys(plugin.rules).sort()).toEqual([
      "no-native-select",
      "no-raw-shell-xml",
      "rtl-logical-classes",
    ]);
  });
});

describe("rtl rule: class contexts only", () => {
  const runRule = (filename, drive) => {
    const reports = [];
    const context = {
      filename,
      report: (r) => reports.push(r),
    };
    const visitors = plugin.rules["rtl-logical-classes"].create(context);
    drive(visitors);
    return reports;
  };
  const lit = (value) => ({ type: "Literal", value });

  it("flags physical classes in className attributes and clsx calls", () => {
    const reports = runRule("src-react/pages/X.tsx", (v) => {
      v.JSXAttribute({ name: { name: "className" }, value: lit("flex ml-2") });
      v.CallExpression({
        callee: { type: "Identifier", name: "clsx" },
        arguments: [lit("pr-4"), { type: "ObjectExpression", properties: [
          { type: "Property", key: lit("text-left"), value: lit(true) },
        ] }],
      });
      v.VariableDeclarator({
        id: { type: "Identifier", name: "rowClassName" },
        init: lit("mr-auto"),
      });
    });
    expect(reports.map((r) => r.data.found)).toEqual([
      "ml-2",
      "pr-4",
      "text-left",
      "mr-auto",
    ]);
  });

  it("ignores the same words outside class contexts", () => {
    const reports = runRule("src-react/pages/X.tsx", (v) => {
      // No generic Literal visitor exists anymore: prose, titles, log
      // strings and data values are never inspected.
      expect(v.Literal).toBeUndefined();
      expect(v.TemplateLiteral).toBeUndefined();
      v.JSXAttribute({ name: { name: "title" }, value: lit("ml-2 text-left") });
      v.CallExpression({
        callee: { type: "Identifier", name: "log" },
        arguments: [lit("ml-2")],
      });
      v.VariableDeclarator({
        id: { type: "Identifier", name: "message" },
        init: lit("text-right"),
      });
      v.Property({
        key: { name: "label" },
        value: lit("pl-4"),
      });
    });
    expect(reports).toEqual([]);
  });

  it("does not double-report clsx inside a className attribute", () => {
    const arg = lit("ml-2");
    const call = {
      type: "CallExpression",
      callee: { type: "Identifier", name: "clsx" },
      arguments: [arg],
    };
    const reports = runRule("src-react/pages/X.tsx", (v) => {
      v.JSXAttribute({
        name: { name: "className" },
        value: { type: "JSXExpressionContainer", expression: call },
      });
      v.CallExpression(call);
    });
    expect(reports).toHaveLength(1);
  });

  it("exempts test files from every rule", () => {
    for (const rule of Object.values(plugin.rules)) {
      const visitors = rule.create({
        filename: "src-react/pages/X.test.tsx",
        report: () => {
          throw new Error("test files must not be reported");
        },
      });
      expect(visitors).toEqual({});
    }
    expect(
      runRule("src-react/lib/x.test.ts", (v) => {
        v.JSXAttribute?.({ name: { name: "className" }, value: lit("ml-2") });
      }),
    ).toEqual([]);
  });
});
