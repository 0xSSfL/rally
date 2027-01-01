/**
 * A small, safe TeX-math renderer: the subset of LaTeX that model replies
 * actually emit, compiled to MathML React elements.
 *
 * Why not KaTeX: the transcript renderer never uses
 * `dangerouslySetInnerHTML` (model output must not inject markup), and
 * KaTeX's public API returns an HTML string. MathML is native in
 * WebKitGTK and Chromium, needs no fonts or dependency, and every node
 * here is a React element built from parsed tokens, so TeX input can
 * never become markup, links, or scripts. Commands outside the subset
 * render as their literal name in upright text instead of failing, and
 * unparseable input falls back to the styled source.
 *
 * Supported: fractions (\frac \dfrac \tfrac), roots (\sqrt, \sqrt[n]),
 * super/subscripts, Greek letters, common operators and relations
 * (\infty \to \Rightarrow \le \ge \ne \approx \times \cdot \pm \mp
 * \sum \prod \int \oint \lim \nearrow ...), \boxed, \text/\textbf/
 * \textit/\mathrm/\mathbf/\mathit/\mathbb/\mathcal/\operatorname,
 * \left..\right delimiters, accents (\hat \vec \bar \overline
 * \underline \dot \tilde), spacing (\quad \qquad \, \; \: \ ),
 * functions (\sin \cos \log \ln \exp \max \min ...), and the
 * cases/array/matrix/bmatrix/pmatrix/vmatrix environments.
 */
import type { ReactNode } from "react";

// React's types cover <math> but not the MathML children; declare the
// subset this module emits so the JSX stays type-checked.
declare global {
  namespace React {
    namespace JSX {
      interface IntrinsicElements {
        math: MathMLProps & { display?: string; "aria-label"?: string };
        semantics: MathMLProps;
        annotation: MathMLProps & { encoding?: string };
        mrow: MathMLProps;
        mi: MathMLProps & { mathvariant?: string };
        mo: MathMLProps & {
          fence?: string;
          stretchy?: string;
          largeop?: string;
          movablelimits?: string;
        };
        mn: MathMLProps;
        mtext: MathMLProps & { mathvariant?: string };
        mspace: MathMLProps & { width?: string };
        mfrac: MathMLProps & { linethickness?: string };
        msqrt: MathMLProps;
        mroot: MathMLProps;
        msup: MathMLProps;
        msub: MathMLProps;
        msubsup: MathMLProps;
        mover: MathMLProps & { accent?: string };
        munder: MathMLProps & { accentunder?: string };
        menclose: MathMLProps & { notation?: string };
        mstyle: MathMLProps & { mathvariant?: string };
        mtable: MathMLProps & {
          columnalign?: string;
          rowspacing?: string;
          columnspacing?: string;
        };
        mtr: MathMLProps;
        mtd: MathMLProps;
      }
    }
  }
}

interface MathMLProps {
  key?: string | number;
  children?: ReactNode;
  className?: string;
  dir?: string;
}


const GREEK: Record<string, string> = {
  alpha: "α", beta: "β", gamma: "γ", delta: "δ", epsilon: "ε",
  varepsilon: "ε", zeta: "ζ", eta: "η", theta: "θ", vartheta: "ϑ",
  iota: "ι", kappa: "κ", lambda: "λ", mu: "μ", nu: "ν", xi: "ξ",
  pi: "π", rho: "ρ", sigma: "σ", tau: "τ", upsilon: "υ", phi: "φ",
  varphi: "φ", chi: "χ", psi: "ψ", omega: "ω",
  Gamma: "Γ", Delta: "Δ", Theta: "Θ", Lambda: "Λ", Xi: "Ξ", Pi: "Π",
  Sigma: "Σ", Upsilon: "Υ", Phi: "Φ", Psi: "Ψ", Omega: "Ω",
};

const SYMBOLS: Record<string, string> = {
  infty: "∞", to: "→", rightarrow: "→", leftarrow: "←",
  Rightarrow: "⇒", Leftarrow: "⇐", Leftrightarrow: "⇔",
  leftrightarrow: "↔", mapsto: "↦", nearrow: "↗", searrow: "↘",
  swarrow: "↙", nwarrow: "↖", uparrow: "↑", downarrow: "↓",
  le: "≤", leq: "≤", ge: "≥", geq: "≥", ne: "≠", neq: "≠",
  approx: "≈", equiv: "≡", sim: "∼", simeq: "≃", cong: "≅",
  propto: "∝", times: "×", cdot: "·", cdots: "⋯", ldots: "…",
  dots: "…", pm: "±", mp: "∓", div: "÷", ast: "∗", star: "⋆",
  circ: "∘", bullet: "•", in: "∈", notin: "∉", subset: "⊂",
  supset: "⊃", subseteq: "⊆", supseteq: "⊇", cup: "∪", cap: "∩",
  emptyset: "∅", forall: "∀", exists: "∃", neg: "¬", land: "∧",
  lor: "∨", wedge: "∧", vee: "∨", oplus: "⊕", otimes: "⊗",
  perp: "⊥", parallel: "∥", angle: "∠", triangle: "△",
  partial: "∂", nabla: "∇", prime: "′", ell: "ℓ", hbar: "ℏ",
  Re: "ℜ", Im: "ℑ", aleph: "ℵ", degree: "°", percent: "%",
  langle: "⟨", rangle: "⟩", lfloor: "⌊", rfloor: "⌋",
  lceil: "⌈", rceil: "⌉", mid: "∣", nmid: "∤", ll: "≪", gg: "≫",
  prec: "≺", succ: "≻", preceq: "≼", succeq: "≽", vdash: "⊢",
  models: "⊨", therefore: "∴", because: "∵", checkmark: "✓",
};

/** Big operators that take limits underneath in display style. */
const BIG_OPS: Record<string, string> = {
  sum: "∑", prod: "∏", int: "∫", oint: "∮", iint: "∬",
  bigcup: "⋃", bigcap: "⋂", bigoplus: "⊕", bigotimes: "⊗",
  lim: "lim", limsup: "lim sup", liminf: "lim inf",
  sup: "sup", inf: "inf", max: "max", min: "min",
};

const FUNCTIONS = new Set([
  "sin", "cos", "tan", "sec", "csc", "cot", "sinh", "cosh", "tanh",
  "arcsin", "arccos", "arctan", "log", "ln", "exp", "det", "dim",
  "ker", "arg", "gcd", "deg", "Pr",
]);

const ACCENTS: Record<string, string> = {
  hat: "^", widehat: "^", tilde: "~", widetilde: "~", bar: "¯",
  vec: "→", dot: "˙", ddot: "¨", acute: "´", grave: "`",
  check: "ˇ", breve: "˘", mathring: "˚",
};

const FONT_COMMANDS: Record<string, string> = {
  mathbf: "bold", textbf: "bold", mathit: "italic", textit: "italic",
  mathrm: "normal", textrm: "normal", mathsf: "sans-serif",
  textsf: "sans-serif", mathtt: "monospace", texttt: "monospace",
  mathbb: "double-struck", mathcal: "script", mathfrak: "fraktur",
  mathscr: "script", boldsymbol: "bold-italic",
};

const SPACING: Record<string, string> = {
  ",": "0.167em", ";": "0.278em", ":": "0.222em", " ": "0.25em",
  quad: "1em", qquad: "2em", enspace: "0.5em", thinspace: "0.167em",
};

type Token =
  | { kind: "cmd"; name: string }
  | { kind: "char"; value: string }
  | { kind: "open" }
  | { kind: "close" }
  | { kind: "sup" }
  | { kind: "sub" }
  | { kind: "amp" }
  | { kind: "rowBreak" };

function tokenize(source: string): Token[] {
  const tokens: Token[] = [];
  let i = 0;
  while (i < source.length) {
    const ch = source[i]!;
    if (ch === "\\") {
      const rest = source.slice(i + 1);
      const word = /^[a-zA-Z]+/.exec(rest);
      if (word) {
        tokens.push({ kind: "cmd", name: word[0] });
        i += 1 + word[0].length;
        // TeX eats one space after a control word.
        if (source[i] === " ") i += 1;
      } else if (rest.startsWith("\\")) {
        tokens.push({ kind: "rowBreak" });
        i += 2;
        // Optional \\[2pt] row spacing.
        const spacing = /^\[[^\]]*\]/.exec(source.slice(i));
        if (spacing) i += spacing[0].length;
      } else if (rest.length > 0) {
        tokens.push({ kind: "cmd", name: rest[0]! });
        i += 2;
      } else {
        i += 1;
      }
      continue;
    }
    if (ch === "{") tokens.push({ kind: "open" });
    else if (ch === "}") tokens.push({ kind: "close" });
    else if (ch === "^") tokens.push({ kind: "sup" });
    else if (ch === "_") tokens.push({ kind: "sub" });
    else if (ch === "&") tokens.push({ kind: "amp" });
    else if (ch === "~") tokens.push({ kind: "cmd", name: " " });
    else if (!/\s/.test(ch)) tokens.push({ kind: "char", value: ch });
    else if (tokens.length > 0 && tokens[tokens.length - 1]?.kind === "char") {
      // Keep a single space between words/numbers (\text handles its own).
      tokens.push({ kind: "char", value: " " });
    }
    i += 1;
  }
  return tokens;
}

class Parser {
  private pos = 0;
  private key = 0;
  constructor(private tokens: Token[]) {}

  private nextKey(): string {
    this.key += 1;
    return `m${this.key}`;
  }

  private peek(): Token | undefined {
    return this.tokens[this.pos];
  }

  /** Parse a sequence until `}` / `&` / `\\` / end (not consuming the stop). */
  parseRow(): ReactNode[] {
    const nodes: ReactNode[] = [];
    while (this.pos < this.tokens.length) {
      const token = this.peek()!;
      if (token.kind === "close" || token.kind === "amp" || token.kind === "rowBreak") break;
      const atom = this.parseAtom();
      if (atom !== null) nodes.push(this.withScripts(atom));
    }
    return nodes;
  }

  /** A TeX argument: a {group} or a single token. */
  private parseArg(): ReactNode[] {
    const token = this.peek();
    if (!token) return [];
    if (token.kind === "open") {
      this.pos += 1;
      const inner = this.parseRow();
      if (this.peek()?.kind === "close") this.pos += 1;
      return inner;
    }
    const atom = this.parseAtom();
    return atom === null ? [] : [atom];
  }

  /** Raw text of a {group}, for \text and environment names. */
  private parseRawArg(): string {
    const token = this.peek();
    if (token?.kind !== "open") {
      const single = this.parseArg();
      return single.length > 0 ? "" : "";
    }
    this.pos += 1;
    let depth = 1;
    let text = "";
    while (this.pos < this.tokens.length && depth > 0) {
      const current = this.tokens[this.pos]!;
      this.pos += 1;
      if (current.kind === "open") depth += 1;
      else if (current.kind === "close") depth -= 1;
      else if (current.kind === "char") text += current.value;
      else if (current.kind === "cmd") {
        text += current.name.length === 1 ? current.name : `\\${current.name}`;
      } else if (current.kind === "sup") text += "^";
      else if (current.kind === "sub") text += "_";
      else if (current.kind === "amp") text += "&";
    }
    return text;
  }

  private withScripts(atom: ReactNode): ReactNode {
    let sup: ReactNode[] | null = null;
    let sub: ReactNode[] | null = null;
    for (let guard = 0; guard < 2; guard += 1) {
      const token = this.peek();
      if (token?.kind === "sup" && sup === null) {
        this.pos += 1;
        sup = this.parseArg();
      } else if (token?.kind === "sub" && sub === null) {
        this.pos += 1;
        sub = this.parseArg();
      } else break;
    }
    if (sup === null && sub === null) return atom;
    const key = this.nextKey();
    if (sup !== null && sub !== null) {
      return (
        <msubsup key={key}>
          {atom}
          <mrow>{sub}</mrow>
          <mrow>{sup}</mrow>
        </msubsup>
      );
    }
    if (sup !== null) {
      return (
        <msup key={key}>
          {atom}
          <mrow>{sup}</mrow>
        </msup>
      );
    }
    return (
      <msub key={key}>
        {atom}
        <mrow>{sub}</mrow>
      </msub>
    );
  }

  private parseAtom(): ReactNode | null {
    const token = this.peek();
    if (!token) return null;
    this.pos += 1;
    const key = this.nextKey();

    if (token.kind === "open") {
      const inner = this.parseRow();
      if (this.peek()?.kind === "close") this.pos += 1;
      return <mrow key={key}>{inner}</mrow>;
    }
    if (token.kind === "char") {
      const value = token.value;
      if (/[0-9]/.test(value)) {
        // Merge a run of digits/decimals into one number.
        let number = value;
        for (;;) {
          const next = this.peek();
          if (next?.kind === "char" && /[0-9.,]/.test(next.value)) {
            number += next.value;
            this.pos += 1;
          } else break;
        }
        return <mn key={key}>{number.replace(/,$/, "")}</mn>;
      }
      if (/[a-zA-Z]/.test(value)) return <mi key={key}>{value}</mi>;
      if (value === " ") return <mspace key={key} width="0.25em" />;
      if (value === "'") return <mo key={key}>′</mo>;
      if (value === "-") return <mo key={key}>−</mo>;
      if (value === "*") return <mo key={key}>∗</mo>;
      return <mo key={key}>{value}</mo>;
    }
    if (token.kind !== "cmd") return null;

    const name = token.name;
    if (name === "frac" || name === "dfrac" || name === "tfrac" || name === "cfrac") {
      const numerator = this.parseArg();
      const denominator = this.parseArg();
      return (
        <mfrac key={key}>
          <mrow>{numerator}</mrow>
          <mrow>{denominator}</mrow>
        </mfrac>
      );
    }
    if (name === "binom") {
      const top = this.parseArg();
      const bottom = this.parseArg();
      return (
        <mrow key={key}>
          <mo>(</mo>
          <mfrac linethickness="0">
            <mrow>{top}</mrow>
            <mrow>{bottom}</mrow>
          </mfrac>
          <mo>)</mo>
        </mrow>
      );
    }
    if (name === "sqrt") {
      let index: ReactNode[] | null = null;
      // \sqrt[3]{...}: the bracket arrives as char tokens.
      if (this.peek()?.kind === "char" && (this.peek() as { value: string }).value === "[") {
        this.pos += 1;
        index = [];
        while (this.pos < this.tokens.length) {
          const current = this.peek()!;
          if (current.kind === "char" && current.value === "]") {
            this.pos += 1;
            break;
          }
          const atom = this.parseAtom();
          if (atom !== null) index.push(this.withScripts(atom));
        }
      }
      const body = this.parseArg();
      return index ? (
        <mroot key={key}>
          <mrow>{body}</mrow>
          <mrow>{index}</mrow>
        </mroot>
      ) : (
        <msqrt key={key}>
          <mrow>{body}</mrow>
        </msqrt>
      );
    }
    if (name === "boxed" || name === "fbox") {
      return (
        <menclose key={key} notation="box" className="rally-math-box">
          <mrow>{this.parseArg()}</mrow>
        </menclose>
      );
    }
    if (name === "text" || name === "textbf" || name === "textit" || name === "operatorname") {
      const text = this.parseRawArg();
      const variant =
        name === "textbf" ? "bold" : name === "textit" ? "italic" : "normal";
      return (
        <mtext key={key} mathvariant={variant}>
          {text}
        </mtext>
      );
    }
    if (name in FONT_COMMANDS) {
      return (
        <mstyle key={key} mathvariant={FONT_COMMANDS[name]}>
          <mrow>{this.parseArg()}</mrow>
        </mstyle>
      );
    }
    if (name in ACCENTS) {
      return (
        <mover key={key} accent="true">
          <mrow>{this.parseArg()}</mrow>
          <mo>{ACCENTS[name]}</mo>
        </mover>
      );
    }
    if (name === "overline") {
      return (
        <mover key={key} accent="true">
          <mrow>{this.parseArg()}</mrow>
          <mo>‾</mo>
        </mover>
      );
    }
    if (name === "underline") {
      return (
        <munder key={key} accentunder="true">
          <mrow>{this.parseArg()}</mrow>
          <mo>_</mo>
        </munder>
      );
    }
    if (name === "overset" || name === "underset" || name === "stackrel") {
      const script = this.parseArg();
      const base = this.parseArg();
      const Tag = name === "underset" ? "munder" : "mover";
      return (
        <Tag key={key}>
          <mrow>{base}</mrow>
          <mrow>{script}</mrow>
        </Tag>
      );
    }
    if (name === "begin") return this.parseEnvironment(key);
    if (name === "end") {
      this.parseRawArg();
      return null;
    }
    if (name === "left" || name === "right") {
      const delimiter = this.peek();
      if (delimiter) this.pos += 1;
      const symbol =
        delimiter?.kind === "char" ? delimiter.value
        : delimiter?.kind === "cmd" ? (SYMBOLS[delimiter.name] ?? delimiter.name)
        : "";
      if (symbol === ".") return null;
      return <mo key={key}>{symbol === "{" ? "{" : symbol === "}" ? "}" : symbol}</mo>;
    }
    if (name === "displaystyle" || name === "textstyle" || name === "limits" || name === "nolimits" || name === "limits") {
      return null;
    }
    if (name === "color" || name === "textcolor") {
      this.parseRawArg();
      return name === "textcolor" ? <mrow key={key}>{this.parseArg()}</mrow> : null;
    }
    if (name in SPACING) return <mspace key={key} width={SPACING[name]} />;
    if (name === "!") return <mspace key={key} width="-0.167em" />;
    if (name in GREEK) return <mi key={key}>{GREEK[name]}</mi>;
    if (name in BIG_OPS) {
      const label = BIG_OPS[name]!;
      return label.length > 1 ? (
        <mi key={key} mathvariant="normal">
          {label}
        </mi>
      ) : (
        <mo key={key} largeop="true" movablelimits="true">
          {label}
        </mo>
      );
    }
    if (FUNCTIONS.has(name)) {
      return (
        <mi key={key} mathvariant="normal">
          {name}
        </mi>
      );
    }
    if (name in SYMBOLS) return <mo key={key}>{SYMBOLS[name]}</mo>;
    if (name.length === 1) return <mo key={key}>{name}</mo>;
    // Unknown command: show its name upright rather than dropping meaning.
    return (
      <mi key={key} mathvariant="normal">
        {name}
      </mi>
    );
  }

  private parseEnvironment(key: string): ReactNode {
    const env = this.parseRawArg();
    // \begin{array}[t]{cc} / alignedat{2} carry specs that are not content.
    if (env === "array" || env === "tabular" || env === "alignedat" || env === "alignat") {
      if (this.peek()?.kind === "char" && (this.peek() as { value: string }).value === "[") {
        while (this.pos < this.tokens.length) {
          const current = this.tokens[this.pos]!;
          this.pos += 1;
          if (current.kind === "char" && current.value === "]") break;
        }
      }
      this.parseRawArg();
    }
    const rows: ReactNode[][][] = [];
    let row: ReactNode[][] = [];
    for (;;) {
      row.push(this.parseRow());
      const token = this.peek();
      if (token?.kind === "amp") {
        this.pos += 1;
        continue;
      }
      rows.push(row);
      row = [];
      if (token?.kind === "rowBreak") {
        this.pos += 1;
        continue;
      }
      break;
    }
    // Consume \end{...} if present.
    const end = this.peek();
    if (end?.kind === "cmd" && end.name === "end") {
      this.pos += 1;
      this.parseRawArg();
    }
    const table = (
      <mtable
        key={`${key}-table`}
        columnalign={env === "cases" ? "left left" : undefined}
        rowspacing="0.4ex"
        columnspacing="0.8em"
      >
        {rows.map((cells, rowIndex) => (
          <mtr key={rowIndex}>
            {cells.map((cell, cellIndex) => (
              <mtd key={cellIndex}>
                <mrow>{cell}</mrow>
              </mtd>
            ))}
          </mtr>
        ))}
      </mtable>
    );
    const fences: Record<string, [string, string]> = {
      cases: ["{", ""],
      matrix: ["", ""],
      pmatrix: ["(", ")"],
      bmatrix: ["[", "]"],
      Bmatrix: ["{", "}"],
      vmatrix: ["|", "|"],
      Vmatrix: ["‖", "‖"],
      array: ["", ""],
      aligned: ["", ""],
      align: ["", ""],
      gathered: ["", ""],
    };
    const [open, close] = fences[env] ?? ["", ""];
    if (!open && !close) return table;
    return (
      <mrow key={key}>
        {open ? <mo fence="true" stretchy="true">{open}</mo> : null}
        {table}
        {close ? <mo fence="true" stretchy="true">{close}</mo> : null}
      </mrow>
    );
  }
}

/**
 * Render TeX source as MathML. `display` centres it as its own block
 * (the caller owns the block wrapper); inline math flows with the text.
 * Returns null when there is nothing renderable, so callers can fall
 * back to the source.
 */
export function texMathNode(source: string, display = false, key?: string): ReactNode | null {
  const trimmed = source.trim();
  if (!trimmed) return null;
  let nodes: ReactNode[];
  try {
    nodes = new Parser(tokenize(trimmed)).parseRow();
  } catch {
    return null;
  }
  if (nodes.length === 0) return null;
  return (
    <math
      key={key}
      dir="ltr"
      display={display ? "block" : "inline"}
      aria-label={trimmed}
      className="bidi-isolate [overflow-wrap:normal]"
    >
      <semantics>
        <mrow>{nodes}</mrow>
        <annotation encoding="application/x-tex">{trimmed}</annotation>
      </semantics>
    </math>
  );
}
