/**
 * Display-only secret masking for approval cards and diff lines.
 *
 * Principle (Hermes canary, 2026-12-26): an approval diff masks secrets
 * per line while staying approvable — the owner sees *that* a key is
 * being set and where, never its value, so a screenshot or screen-share
 * of a permission card cannot leak a credential. Masking happens only
 * at render time; the underlying command and patch keep their original
 * text. The one deliberate exception is the diff-comment composer
 * block (lib/diffComment.ts): the snippet inserted into the composer
 * is masked before truncation, so what the preview shows is exactly
 * what gets inserted — and a secret straddling a truncation cap
 * cannot leak its head.
 */

export const MASKED = "••••";

/** Final segments that make a key metadata about a secret, not the secret. */
const METADATA_SUFFIX = new Set([
  "path", "file", "name", "dir", "directory", "url", "endpoint", "count",
  "length", "limit", "size", "type", "enabled", "required", "provider",
  "hint", "label", "placeholder", "prompt", "policy", "rules",
]);

/**
 * Is this identifier a secret-bearing key? Judged by whole segments
 * (split on `_`/`-`/camelCase, last dotted segment wins) so
 * `tokenCount`, `MAX_TOKENS`, `keyboard`, `secretPath` and `monkey`
 * stay untouched, while `API_KEY`, `config.api_key`, `authToken`,
 * `PGPASSWORD` and `"password":` match. `token`/`auth` only count as
 * the final segment: a token *count* is configuration, a token is not.
 */
export function isSecretKey(rawKey: string): boolean {
  const bracket = /\[(?:["']([^"']+)["']|([A-Za-z_$][\w$-]*))]$/.exec(rawKey);
  const key = bracket ? (bracket[1] ?? bracket[2])! : (rawKey.split(".").pop() ?? rawKey);
  const segments = key
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .toLowerCase()
    .split(/[_-]+/)
    .filter(Boolean);
  if (segments.length === 0) return false;
  const last = segments[segments.length - 1]!;
  if (METADATA_SUFFIX.has(last)) return false;
  if (["password", "passwd", "pwd", "pass", "passphrase", "secret", "credential", "credentials", "apikey"].includes(last)) {
    return true;
  }
  // Single-segment env names: PGPASSWORD, MYSQL_PWD handled above,
  // DBPASSWORD / APPSECRET end with the secret word.
  if (segments.length === 1 && /(?:password|passwd|secret|sshpass)$/.test(last)) return true;
  if (segments.includes("secret") || segments.includes("password")) return true;
  if (last === "token" || last === "auth" || last === "authorization") return true;
  if (last === "key") {
    const before = segments[segments.length - 2];
    return ["api", "access", "private", "signing", "encryption", "master"].includes(before ?? "");
  }
  return false;
}

/** Strong keys whose numeric/unquoted-multiword values are still secrets. */
function isStrongKey(rawKey: string): boolean {
  const key = (rawKey.split(".").pop() ?? rawKey).toLowerCase();
  return /(?:password|passwd|passphrase|secret|credential)/.test(key);
}

const QUOTED = String.raw`"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\`(?:\\.|[^\`\\])*\``;

/**
 * `KEY=value`, `config.api_key: value`, `env["API_KEY"]=value`,
 * `?api_key=value&x=1`, `cmd&&API_KEY=value`, `"key": "value"`.
 */
const ASSIGNMENT = new RegExp(
  String.raw`((?:^|[\s,{[(+\-?&;|#])["']?([A-Za-z_$][A-Za-z0-9_$-]*(?:\.[A-Za-z_$][A-Za-z0-9_$-]*|\[[^\]]*\])*)["']?\s*[:=]\s*)(${QUOTED}|[^\s?&;|#]+)`,
  "g",
);

/** `--api-key value`, `--token=value`. */
const FLAG_VALUE = new RegExp(
  String.raw`(--([A-Za-z][A-Za-z0-9_-]*)(?:=|\s+))(${QUOTED}|\S+)`,
  "g",
);

/** `Authorization: Bearer/Basic/token/ApiKey <value>` (any scheme/case). */
const AUTH_HEADER = /\b(Authorization\s*:\s*[A-Za-z][A-Za-z0-9_-]*\s+)[^\s'"]+/gi;
const BEARER = /\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=:-]{4,}/gi;

/** `https://user:password@host` — greedy to the last `@` before the path. */
const URL_PASSWORD = /(\b[a-z][a-z0-9+.-]*:\/\/[^/\s:@]+:)(.+)@(?=[^/\s@]+(?:\/|\s|$))/gi;

/** `curl -u user:pass`, `sshpass -p pass`. */
const CURL_USER = /(\s(?:-u|--user)(?:\s+|=)?["']?[^:\s'"]+:)[^\s'"]+/g;
const SSHPASS = /(\bsshpass\s+-p\s*)("[^"]*"|'[^']*'|[^\s'"]+)/g;
const MYSQL_PASS = /(\bmysql\b[^|;]*?\s-p)("[^"]*"|'[^']*'|[^\s'"]+)/g;
/** `Authorization: <value>` with no scheme word. */
const AUTH_BARE = /\b(Authorization\s*:\s*)(?![A-Za-z][A-Za-z0-9_-]*\s)[^\s'"]{8,}/gi;

/** Well-known credential shapes, wherever they appear bare. */
const KNOWN_SHAPES: readonly RegExp[] = [
  /\bsk-(?:proj-|ant-|live-)?[A-Za-z0-9_-]{16,}/g, // OpenAI / Anthropic style
  /\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}/g, // Stripe secret keys
  /\bwhsec_[A-Za-z0-9]{16,}/g, // Stripe webhook secrets
  /\bgh[pousr]_[A-Za-z0-9]{20,}/g, // GitHub classic tokens
  /\bgithub_pat_[A-Za-z0-9_]{20,}/g, // GitHub fine-grained PATs
  /\bglpat-[A-Za-z0-9_-]{16,}/g, // GitLab PATs
  /\bnpm_[A-Za-z0-9]{20,}/g, // npm tokens
  /\bhf_[A-Za-z0-9]{20,}/g, // Hugging Face tokens
  /\bAKIA[0-9A-Z]{16}\b/g, // AWS access key id
  /\bxox[baprs]-[A-Za-z0-9-]{10,}/g, // Slack tokens
  /\bxapp-[A-Za-z0-9-]{10,}/g, // Slack app tokens
  /\bAIza[0-9A-Za-z_-]{20,}/g, // Google API keys
  /\bSG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}/g, // SendGrid
  /\bAGE-SECRET-KEY-[A-Z0-9]{20,}/g, // age secret keys
  /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, // JWTs
  /-----BEGIN [A-Z ]*PRIVATE KEY-----/g, // PEM private key header
];

/** Values that are configuration/type/reference, not a literal credential. */
function isBenignValue(key: string, value: string): boolean {
  const bare = value.replace(/^["'`]|["'`]$/g, "");
  if (bare === "") return true; // `password: ''` is honestly empty
  if (/^(?:true|false|null|undefined|string|number|boolean|object|any|unknown|bearer|basic|token|apikey)(\[\])?[;,)]?$/i.test(bare)) {
    return true; // TS type annotations: `token: string;`
  }
  if (!isStrongKey(key) && /^\d+[;,)]?$/.test(bare)) return true;
  // Structural value openers, not the secret itself: a YAML block
  // scalar header (`password: >-`), a lone opening paren or a line
  // continuation backslash. The value they introduce on the following
  // lines is masked by maskSecretLines' assignment state.
  if (/^[|>][+-]?\d*[+-]?$/.test(bare)) return true;
  if (/^[(\\]$/.test(bare)) return true;
  // Code references, not literals: `apiKey = process.env.X;`,
  // `token = getToken();` — member/call expressions ending a statement.
  if (/^[{\[]/.test(value)) return true; // `auth: { provider: … }`
  if (/^[A-Za-z_$][\w$.]*(\([^)]*\))?[;,]?$/.test(value) && /[.()]/.test(value)) return true;
  return false;
}

function maskValue(prefix: string, value: string): string {
  const quote = value[0];
  if (quote === '"' || quote === "'" || quote === "`") {
    // An unclosed quote (`API_KEY = \`first`) keeps only its opener;
    // the closing line masks through the assignment state instead.
    const closed = value.length > 1 && value.endsWith(quote);
    return closed ? `${prefix}${quote}${MASKED}${quote}` : `${prefix}${quote}${MASKED}`;
  }
  const trailing = /[,;]$/.test(value) ? value[value.length - 1] : "";
  return `${prefix}${MASKED}${trailing}`;
}

/** Mask secret values in one display line, keeping names and shape. */
function maskLine(text: string): string {
  if (!text) return text;
  // Escaped one-line PEM: "-----BEGIN PRIVATE KEY-----\n<body>\n-----END…"
  text = text.replace(
    /(-----BEGIN [A-Z ]*PRIVATE KEY-----)(?:\\n|\s)+[A-Za-z0-9+/=\\n\s]+?(-----END [A-Z ]*PRIVATE KEY-----)/g,
    `$1\\n${MASKED}\\n$2`,
  );
  // Prose comments (`// password: required in production`) are not
  // assignments; only credential shapes/bearer values hide there.
  const stripped = text.replace(/^[+\- ]+/, "");
  if (/^(?:\/\/|#|\*|--)/.test(stripped)) {
    let out = text.replace(BEARER, `$1 ${MASKED}`);
    for (const shape of KNOWN_SHAPES) out = out.replace(shape, MASKED);
    return out;
  }
  let out = text.replace(URL_PASSWORD, `$1${MASKED}@`);
  out = out.replace(AUTH_HEADER, `$1${MASKED}`);
  out = out.replace(BEARER, `$1 ${MASKED}`);
  out = out.replace(CURL_USER, `$1${MASKED}`);
  out = out.replace(SSHPASS, (_m, prefix: string, value: string) => maskValue(prefix, value));
  out = out.replace(MYSQL_PASS, (_m, prefix: string, value: string) => maskValue(prefix, value));
  out = out.replace(AUTH_BARE, `$1${MASKED}`);
  out = out.replace(
    /(\\["']([A-Za-z_$][\w$-]*)\\["']\s*:\s*\\["'])(?:\\.|[^"\\])*(\\["'])/g,
    (match, prefix: string, key: string, suffix: string) =>
      isSecretKey(key) ? `${prefix}${MASKED}${suffix}` : match,
  );
  // Multiword unquoted secret anywhere on the line (inline object,
  // YAML, `password = correct horse`): mask the plain-words run up to
  // a `#` comment / `,` next field / `}` / `;` delimiter, keeping the
  // delimiter tail visible. Shell env-prefix form (`KEY=value cmd …`,
  // no spaces around `=`) is a single-token value plus a command the
  // approver must see — never a passphrase.
  out = out.replace(
    /((?:^|[{,\s])[+\- ]?["']?([A-Za-z_$][\w$-]*(?:\.[\w$-]+)*)["']?(\s*:\s*|\s+=\s+))([A-Za-z0-9][\w.'-]*(?:\s+[A-Za-z0-9][\w.'-]*)+)(\s*(?:#.*|,.*|;.*|}\s*;?\s*)?)$/,
    (match, prefix: string, key: string, _sep: string, _value: string, closing: string) =>
      isSecretKey(key) ? `${prefix}${MASKED}${closing}` : match,
  );
  out = out.replace(
    ASSIGNMENT,
    (match, prefix: string, key: string, value: string, offset: number, whole: string) => {
      if (!isSecretKey(key) || isBenignValue(key, value)) return match;
      // Unquoted YAML multiword secret: `password: correct horse battery`
      // — mask to end of line, there is no safe word boundary.
      const unquoted = !/^["'`]/.test(value);
      if (unquoted && (/:\s*$/.test(prefix) || /\s+=\s+$/.test(prefix))) {
        const rest = whole.slice(offset + match.length);
        // Plain-words tail = passphrase continuation, dropped by
        // dropMaskedTail. A tail with `#`, `,`, `;` or `=` is same-line
        // content the owner is approving (comment, next field): keep it.
        if (/^\s+[A-Za-z0-9][\w .'-]*$/.test(rest)) {
          return `${prefix}${MASKED}`;
        }
      }
      return maskValue(prefix, value);
    },
  );
  // The multiword pass above may have left trailing words when the
  // assignment regex consumed only the first; handled by returning
  // prefix+mask for the match and dropping the rest below.
  out = dropMaskedTail(out, text);
  out = out.replace(
    FLAG_VALUE,
    (match, prefix: string, key: string, value: string) =>
      isSecretKey(key) && !isBenignValue(key, value) ? maskValue(prefix, value) : match,
  );
  for (const shape of KNOWN_SHAPES) out = out.replace(shape, MASKED);
  return out;
}

/**
 * If a strong-key colon assignment masked only its first word, the
 * remaining words of that line are part of the secret: drop them.
 * Only fires when the original line really was such an assignment.
 */
function dropMaskedTail(masked: string, original: string): string {
  const m = /(?:^|[{,]\s*)([+\- ]?\s*["']?[A-Za-z_$][\w$-]*(?:\.[\w$-]+)*["']?\s*[:=]\s*)(\S.*)$/.exec(original);
  if (!m) return masked;
  const key = m[1]!.replace(/["'\s:=+-]/g, "");
  if (!isSecretKey(key) || /^["'`]/.test(m[2]!)) return masked;
  if (!(/:\s*$/.test(m[1]!) || /\s+=\s+$/.test(m[1]!))) return masked;
  // Only drop a plain-words tail; `# comment`, `, other: 1` and
  // `; echo done` are approvable same-line content, not passphrase.
  const tail = m[2]!.replace(/^[^\s;,]+/, "");
  if (!/^\s+[A-Za-z0-9][\w .'-]*(?:\s*})?$/.test(tail)) return masked;
  const at = masked.indexOf(MASKED);
  if (at < 0) return masked;
  return masked.slice(0, at + MASKED.length) + (/}\s*$/.test(original) ? " }" : "");
}

/**
 * A secret assignment whose value is not on its own line: empty
 * (`api_key:` then an indented scalar), a YAML block scalar header
 * (`password: |`), an opening paren/bracket (`API_KEY = (` then a
 * quoted line), an unclosed quote, or a trailing backslash. The
 * following line(s) are the value, so they mask as a run until the
 * value ends: dedent to (or past) the assignment's indent, a blank
 * line, the closing bracket/quote, or the end of the run. Normal
 * following code at the assignment's level is never masked.
 */
interface PendingSecret {
  kind: "block" | "empty" | "open" | "quote" | "continuation";
  /** Indent of the assignment line, diff sign excluded. */
  baseIndent: number;
  /** The assignment line carried an explicit diff `+`/`-` sign. */
  diff: boolean;
  /** Closing bracket (`open`) or quote character (`quote`). */
  close: string;
  /** Open-bracket depth still to close (`open` only). */
  depth: number;
  /** A continuation line has been masked already. */
  seenValue: boolean;
  /** Quoted strings after the opening bracket on the assignment line mask too. */
  maskTailQuote: boolean;
  /** Value already closed on the assignment line; no state to carry. */
  complete: boolean;
}

/** Visual indent width, tabs to the next multiple of 8. */
function indentWidth(whitespace: string): number {
  let width = 0;
  for (const ch of whitespace) width += ch === "\t" ? 8 - (width % 8) : 1;
  return width;
}

interface LineParts {
  /** Diff sign plus indentation, exactly as written. */
  prefix: string;
  indent: number;
  /** Line content after sign and indentation. */
  content: string;
}

/**
 * Split a continuation line into diff sign, indent and content. In a
 * diff run (the assignment carried a sign) every line's first
 * character is its sign (`+`/`-`/context space); in plain text only a
 * `+`/`-` followed by whitespace counts, so a YAML list item
 * (`- hunter`) and a diff line (`+  hunter`) both parse, while plain
 * indentation is measured as written.
 */
function continuationParts(line: string, pending: PendingSecret): LineParts {
  let sign = "";
  let rest = line;
  if (pending.diff ? /^[+\- ]/.test(line) : /^[+-](?:\s|$)/.test(line)) {
    sign = line[0]!;
    rest = line.slice(1);
  }
  const leading = /^\s*/.exec(rest)![0];
  return {
    prefix: sign + leading,
    indent: indentWidth(leading),
    content: rest.slice(leading.length),
  };
}

/** Bracket depth change of a fragment, quoted spans ignored. */
function bracketDelta(text: string, open: string, close: string): number {
  const bare = text.replace(new RegExp(QUOTED, "g"), "");
  let delta = 0;
  for (const ch of bare) {
    if (ch === open) delta++;
    else if (ch === close) delta--;
  }
  return delta;
}

function hasClosingQuote(text: string, quote: string): boolean {
  for (let i = 1; i < text.length; i++) {
    if (text[i] === "\\") i++;
    else if (text[i] === quote) return true;
  }
  return false;
}

/**
 * Does this line start a secret assignment whose value continues on
 * the following lines? Only a leading assignment counts (after a diff
 * sign, indentation and declaration modifiers), and only when the
 * value is empty, a block scalar header, a lone opening bracket, an
 * unclosed quote or a continuation backslash — a value already on the
 * line is maskLine's job and carries no state, so the indented code
 * after `password: ""` stays visible.
 */
function pendingSecretAssignment(line: string): PendingSecret | null {
  const sign = /^[+-]/.test(line) ? line[0]! : "";
  const content = sign ? line.slice(1) : line;
  if (/^(?:\/\/|#|\*|--)/.test(content.trimStart())) return null; // prose comment
  const m =
    /^(\s*)(?:[{,]\s*)?(?:(?:export|const|let|var|static|readonly|public|private|protected|final)\s+)*["'`]?([A-Za-z_$][\w$-]*(?:\.[\w$-]+|\[[^\]]*\])*)["'`]?\s*(:=|[:=])(?![=>])(\s*)(.*)$/.exec(
      content,
    );
  if (!m) return null;
  const key = m[2]!;
  if (!isSecretKey(key)) return null;
  const sep = m[3]!;
  const rest = m[5]!.trim();
  const make = (kind: PendingSecret["kind"], close = ""): PendingSecret => ({
    kind,
    baseIndent: indentWidth(m[1]!),
    diff: sign !== "",
    close,
    depth: 1,
    seenValue: false,
    maskTailQuote: false,
    complete: false,
  });
  if (rest === "") return make("empty");
  if (/^(?:#|\/\/)/.test(rest)) {
    // Comment-only value. YAML needs a space before `#` for it to be
    // a comment at all; `password:#hunter` carries a value instead.
    if (sep === ":" && m[4] === "" && rest.startsWith("#")) return null;
    return make("empty");
  }
  if (sep === ":" && /^[|>][+-]?\d*[+-]?(?:\s+(?:#|\/\/).*)?$/.test(rest)) {
    return make("block");
  }
  const open = /^([(\[])(.*)$/.exec(rest);
  if (open) {
    const openChar = open[1]!;
    const close = openChar === "(" ? ")" : "]";
    const tail = open[2]!;
    if (/^\s*(?:(?:#|\/\/).*)?$/.test(tail)) return make("open", close);
    if (!/["'`]/.test(tail)) return null; // `(expression)` reference, stays visible
    const pending = make("open", close);
    pending.maskTailQuote = true;
    pending.depth = bracketDelta(rest, openChar, close);
    pending.complete = pending.depth <= 0;
    return pending;
  }
  if (rest === "\\" && sep !== ":") return make("continuation");
  const quote = /^["'`]/.exec(rest)?.[0];
  if (quote && !hasClosingQuote(rest, quote)) return make("quote", quote);
  return null;
}

/** Mask one continuation line whole, keeping sign, indent and shape. */
function maskContinuationLine(parts: LineParts): string {
  let { prefix, content } = parts;
  const listItem = /^-(\s+)/.exec(content);
  if (listItem) {
    prefix += `-${listItem[1]!}`;
    content = content.slice(listItem[0].length);
  }
  const trimmed = content.trim();
  const suffix = /[)\]};,]+$/.exec(trimmed)?.[0] ?? "";
  const core = suffix ? trimmed.slice(0, -suffix.length) : trimmed;
  const quote = /^["'`]/.exec(core)?.[0];
  if (quote && core.length > 1 && core.endsWith(quote)) {
    return `${prefix}${quote}${MASKED}${quote}${suffix}`;
  }
  if (quote) return `${prefix}${quote}${MASKED}${suffix}`;
  const tailQuote = /["'`]$/.exec(core)?.[0] ?? "";
  return `${prefix}${MASKED}${tailQuote}${suffix}`;
}

/** Mask quoted strings after the first opening bracket of a line. */
function maskQuotedTail(line: string): string {
  const at = line.search(/[(\[]/);
  if (at < 0) return line;
  const tail = line
    .slice(at)
    .replace(new RegExp(QUOTED, "g"), (quoted) => `${quoted[0]!}${MASKED}${quoted[0]!}`);
  return line.slice(0, at) + tail;
}

/**
 * Mask a run of display lines, tracking PEM private-key blocks (the
 * header alone is not the secret, the base64 body lines are —
 * including indented/quoted bodies embedded in source code) and
 * secret assignments whose value continues on the following lines
 * (see PendingSecret).
 */
export function maskSecretLines(lines: readonly string[]): string[] {
  let inPrivateKey = false;
  let pending: PendingSecret | null = null;
  const out: string[] = [];
  for (const line of lines) {
    if (pending) {
      const parts = continuationParts(line, pending);
      const trimmed = parts.content.trim();
      if (trimmed === "") {
        pending = null; // blank line ends the value
        out.push(line);
        continue;
      }
      if (pending.kind === "quote") {
        if (new RegExp(`^\\${pending.close}[;,)\\]]*$`).test(trimmed)) {
          pending = null; // closing quote on its own line: shape only
          out.push(line);
          continue;
        }
        out.push(maskContinuationLine(parts));
        if (hasClosingQuote(`x${trimmed}`, pending.close) || trimmed.startsWith(pending.close)) {
          pending = null;
        }
        continue;
      }
      if (pending.kind === "continuation") {
        out.push(maskContinuationLine(parts));
        if (!trimmed.endsWith("\\")) pending = null;
        continue;
      }
      if (pending.kind === "open") {
        const openChar = pending.close === ")" ? "(" : "[";
        const delta = bracketDelta(trimmed, openChar, pending.close);
        if (/^[)\]][;,)\]]*\s*$/.test(trimmed)) {
          // Closing bracket on its own line: shape, not secret.
          pending.depth += delta;
          if (pending.depth <= 0) pending = null;
          out.push(maskLine(line));
          continue;
        }
        if (/^(?:\/\/|#|\*|--)/.test(trimmed)) {
          out.push(maskLine(line)); // comment inside the expression
          continue;
        }
        if (
          parts.indent <= pending.baseIndent &&
          pending.seenValue &&
          !/^["'`]/.test(trimmed) &&
          !/^[^\s;,]+[;,]?$/.test(trimmed)
        ) {
          pending = null; // dedented statement: the value never closed here
        } else {
          out.push(maskContinuationLine(parts));
          pending.seenValue = true;
          pending.depth += delta;
          if (pending.depth <= 0) pending = null;
          continue;
        }
      } else {
        // block / empty: indented lines are the value. A comment
        // between an empty assignment and its value is not the value
        // (in a block scalar it would be literal text, and masks).
        if (
          pending.kind === "empty" &&
          parts.indent > pending.baseIndent &&
          /^(?:\/\/|#|\*|--)/.test(trimmed)
        ) {
          out.push(maskLine(line));
          continue;
        }
        const listScalar =
          pending.kind === "empty" &&
          parts.indent >= pending.baseIndent &&
          /^-\s+\S/.test(trimmed) &&
          !/^-\s+["'`]?[\w$-]+["'`]?\s*:\s/.test(trimmed);
        if (parts.indent > pending.baseIndent || listScalar) {
          out.push(maskContinuationLine(parts));
          pending.seenValue = true;
          continue;
        }
        if (
          pending.kind === "empty" &&
          !pending.seenValue &&
          new RegExp(`^${QUOTED}[,;]?$`).test(trimmed)
        ) {
          // Quoted scalar at the assignment's own level
          // (`"password":` then `"hunter",`): the value, once.
          out.push(maskContinuationLine(parts));
          pending = null;
          continue;
        }
        pending = null; // dedent: sibling / normal following code
      }
    }
    if (/-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(line)) {
      inPrivateKey = true;
      out.push(maskLine(line));
      continue;
    }
    if (/-----END [A-Z ]*PRIVATE KEY-----/.test(line)) {
      inPrivateKey = false;
      out.push(line.replace(/-----END [A-Z ]*PRIVATE KEY-----/, MASKED));
      continue;
    }
    if (
      inPrivateKey &&
      /^[+\- ]*["'`]?[A-Za-z0-9+/=]{8,}(?:\\n)?["'`]?\s*[,+]?$/.test(line.trim())
    ) {
      const sign = /^[+\-]/.test(line) ? line[0] : "";
      out.push(sign + MASKED);
      continue;
    }
    let masked = maskLine(line);
    const started = inPrivateKey ? null : pendingSecretAssignment(line);
    if (started?.maskTailQuote) masked = maskQuotedTail(masked);
    if (started && !started.complete) pending = started;
    out.push(masked);
  }
  return out;
}

/**
 * Mask secret values in a display string (single or multi-line),
 * keeping names and shape. Line-aware: PEM bodies and multiword
 * passphrases hide even inside a multi-line snippet.
 */
export function maskSecrets(text: string): string {
  if (!text) return text;
  return maskSecretLines(text.split("\n")).join("\n");
}
