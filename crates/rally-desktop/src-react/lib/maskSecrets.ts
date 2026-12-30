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
  // Code references, not literals: `apiKey = process.env.X;`,
  // `token = getToken();` — member/call expressions ending a statement.
  if (/^[{\[]/.test(value)) return true; // `auth: { provider: … }`
  if (/^[A-Za-z_$][\w$.]*(\([^)]*\))?[;,]?$/.test(value) && /[.()]/.test(value)) return true;
  return false;
}

function maskValue(prefix: string, value: string): string {
  const quote = value[0];
  if (quote === '"' || quote === "'" || quote === "`") {
    return `${prefix}${quote}${MASKED}${quote}`;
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
 * Mask a run of display lines, tracking PEM private-key blocks: the
 * header alone is not the secret, the base64 body lines are — including
 * indented/quoted bodies embedded in source code.
 */
export function maskSecretLines(lines: readonly string[]): string[] {
  let inPrivateKey = false;
  return lines.map((line) => {
    if (/-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(line)) {
      inPrivateKey = true;
      return maskLine(line);
    }
    if (/-----END [A-Z ]*PRIVATE KEY-----/.test(line)) {
      inPrivateKey = false;
      return line.replace(/-----END [A-Z ]*PRIVATE KEY-----/, MASKED);
    }
    if (
      inPrivateKey &&
      /^[+\- ]*["'`]?[A-Za-z0-9+/=]{8,}(?:\\n)?["'`]?\s*[,+]?$/.test(line.trim())
    ) {
      const sign = /^[+\-]/.test(line) ? line[0] : "";
      return sign + MASKED;
    }
    return maskLine(line);
  });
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
