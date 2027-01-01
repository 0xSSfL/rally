// Rally's own oxlint rules, each born from a bug that actually shipped.
//
// oxlint (MIT, the oxc project) runs these as a JS plugin; see
// ../.oxlintrc.json and docs in ../../docs/BUILDING.md. Rules:
//
// - rally/no-native-select: the native <select> ignores Rally's dropdown
//   grammar and design tokens. Use the Dropdown component instead.
// - rally/no-raw-shell-xml: synthetic <shell> notices are for the model;
//   rendering one raw in chat leaks XML at the user. Parse it into a
//   collapsed tool card (lib/toolpart.ts) instead.
// - rally/rtl-logical-classes: physical left/right Tailwind classes break
//   RTL mirroring. Use logical start/end classes. Only class contexts are
//   checked (className/class attributes, clsx/cn/classNames/cva/twMerge
//   calls, *class* variables and properties) — the same words in prose,
//   test data or log strings are not classes and must not warn. This rule
//   is a warning while the existing physical-class debt is paid down; a
//   genuinely physical placement (diff gutter, LTR code) can opt out per
//   line with an oxlint-disable-next-line comment naming the reason.
//
// Test files are exempt from every rule: tests legitimately render native
// elements, shell notices and physical classes to prove the product does
// not.

const PHYSICAL = [
  [/^text-left$/, "text-start"],
  [/^text-right$/, "text-end"],
  [/^float-left$/, "float-start"],
  [/^float-right$/, "float-end"],
  [/^clear-left$/, "clear-start"],
  [/^clear-right$/, "clear-end"],
  [/^(-?)ml-(.+)$/, "$1ms-$2"],
  [/^(-?)mr-(.+)$/, "$1me-$2"],
  [/^(-?)pl-(.+)$/, "$1ps-$2"],
  [/^(-?)pr-(.+)$/, "$1pe-$2"],
  [/^(-?)left-(.+)$/, "$1start-$2"],
  [/^(-?)right-(.+)$/, "$1end-$2"],
  [/^border-l($|-)/, "border-s$1"],
  [/^border-r($|-)/, "border-e$1"],
  [/^rounded-l($|-)/, "rounded-s$1"],
  [/^rounded-r($|-)/, "rounded-e$1"],
  [/^scroll-ml-(.+)$/, "scroll-ms-$1"],
  [/^scroll-mr-(.+)$/, "scroll-me-$1"],
  [/^scroll-pl-(.+)$/, "scroll-ps-$1"],
  [/^scroll-pr-(.+)$/, "scroll-pe-$1"],
];

/** Physical-direction classes in a class string, as [found, logical] pairs. */
export function findPhysicalClasses(classString) {
  const found = [];
  for (const token of classString.split(/\s+/)) {
    if (!token) continue;
    // Strip variants (hover:, sm:, rtl:) and the important marker; the
    // utility itself is the last colon-separated segment. Arbitrary
    // values can contain colons inside brackets, so only split outside [].
    const bare = token.replace(/!$/, "").split(/:(?![^\[]*\])/).pop();
    for (const [pattern, replacement] of PHYSICAL) {
      if (pattern.test(bare)) {
        found.push([token, token.replace(bare, bare.replace(pattern, replacement))]);
        break;
      }
    }
  }
  return found;
}

/** True when a string carries a synthetic shell notice tag. */
export function containsRawShellXml(text) {
  return /<\/?shell[\s>]/.test(text);
}

function isTestFile(context) {
  return /\.test\.[tj]sx?$/.test(context.filename ?? "");
}

const noNativeSelect = {
  meta: {
    type: "problem",
    docs: { description: "Disallow the native <select> element; use Rally's Dropdown." },
    messages: {
      bad: "Native <select> ignores Rally's dropdown grammar. Use the Dropdown component (components/ui.tsx) instead.",
    },
  },
  create(context) {
    if (isTestFile(context)) return {};
    return {
      JSXOpeningElement(node) {
        if (node.name?.name === "select") context.report({ node, messageId: "bad" });
      },
    };
  },
};

const noRawShellXml = {
  meta: {
    type: "problem",
    docs: { description: "Disallow raw synthetic <shell> XML in rendered components." },
    messages: {
      bad: "Raw <shell> XML must never render. Parse synthetic shell notices into a collapsed tool card (lib/toolpart.ts).",
    },
  },
  create(context) {
    // The parser (lib/toolpart.ts, plain .ts) and its tests legitimately
    // contain the tag; only rendered .tsx surfaces are policed.
    if (isTestFile(context) || !/\.tsx$/.test(context.filename ?? "")) return {};
    const check = (node, text) => {
      if (typeof text === "string" && containsRawShellXml(text)) {
        context.report({ node, messageId: "bad" });
      }
    };
    return {
      JSXOpeningElement(node) {
        if (node.name?.name === "shell") context.report({ node, messageId: "bad" });
      },
      Literal(node) {
        check(node, node.value);
      },
      TemplateLiteral(node) {
        for (const quasi of node.quasis) check(node, quasi.value?.cooked);
      },
      JSXText(node) {
        check(node, node.value);
      },
    };
  },
};

const CLASS_FUNCTIONS = new Set(["clsx", "cn", "classNames", "cva", "twMerge"]);
const CLASS_NAME = /class/i;

/** Collect string literal / template-quasi nodes inside an expression. */
function collectClassStrings(node, out = []) {
  if (!node || typeof node !== "object") return out;
  switch (node.type) {
    case "Literal":
      if (typeof node.value === "string") out.push(node);
      break;
    case "TemplateLiteral":
      for (const quasi of node.quasis ?? []) out.push(quasi);
      for (const expr of node.expressions ?? []) collectClassStrings(expr, out);
      break;
    case "JSXExpressionContainer":
      collectClassStrings(node.expression, out);
      break;
    case "ConditionalExpression":
      collectClassStrings(node.consequent, out);
      collectClassStrings(node.alternate, out);
      break;
    case "LogicalExpression":
    case "BinaryExpression":
      collectClassStrings(node.left, out);
      collectClassStrings(node.right, out);
      break;
    case "ArrayExpression":
      for (const el of node.elements ?? []) collectClassStrings(el, out);
      break;
    case "ObjectExpression":
      // clsx-style { "ml-2": condition } — keys are the classes.
      for (const prop of node.properties ?? []) {
        if (prop.type === "Property") collectClassStrings(prop.key, out);
        else if (prop.type === "SpreadElement") collectClassStrings(prop.argument, out);
      }
      break;
    case "CallExpression":
      for (const arg of node.arguments ?? []) collectClassStrings(arg, out);
      break;
    case "SpreadElement":
      collectClassStrings(node.argument, out);
      break;
    default:
      break;
  }
  return out;
}

function classStringText(node) {
  if (node.type === "Literal") return node.value;
  if (node.type === "TemplateElement") return node.value?.cooked ?? "";
  return "";
}

const rtlLogicalClasses = {
  meta: {
    type: "suggestion",
    docs: { description: "Prefer logical start/end Tailwind classes over physical left/right, in class contexts only." },
    messages: {
      bad: "Physical class '{{found}}' breaks RTL mirroring. Use '{{logical}}', or disable this line with a reason if the placement is genuinely physical.",
    },
  },
  create(context) {
    if (isTestFile(context)) return {};
    // A clsx() call inside a className attribute is visited twice (once
    // via the attribute, once as a call); report each string node once.
    const reported = new Set();
    const checkExpression = (expr) => {
      for (const node of collectClassStrings(expr)) {
        if (reported.has(node)) continue;
        reported.add(node);
        for (const [found, logical] of findPhysicalClasses(classStringText(node))) {
          context.report({ node, messageId: "bad", data: { found, logical } });
        }
      }
    };
    const calleeName = (callee) =>
      callee?.type === "Identifier"
        ? callee.name
        : callee?.type === "MemberExpression"
          ? callee.property?.name
          : undefined;
    return {
      JSXAttribute(node) {
        const name = node.name?.name;
        if (name === "className" || name === "class") checkExpression(node.value);
      },
      CallExpression(node) {
        if (CLASS_FUNCTIONS.has(calleeName(node.callee))) {
          for (const arg of node.arguments ?? []) checkExpression(arg);
        }
      },
      VariableDeclarator(node) {
        if (node.id?.type === "Identifier" && CLASS_NAME.test(node.id.name)) {
          checkExpression(node.init);
        }
      },
      Property(node) {
        const key = node.key?.name ?? node.key?.value;
        if (typeof key === "string" && CLASS_NAME.test(key)) {
          checkExpression(node.value);
        }
      },
    };
  },
};

export default {
  meta: { name: "rally" },
  rules: {
    "no-native-select": noNativeSelect,
    "no-raw-shell-xml": noRawShellXml,
    "rtl-logical-classes": rtlLogicalClasses,
  },
};
